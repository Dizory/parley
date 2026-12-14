use std::{
    fs,
    process::Command,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

use tempfile::tempdir;

use super::*;

const ROOM: &str = "!room:example.org";
const SENDER: &str = "@trusted:example.org";
const EVENT: &str = "$event";

fn binding(alias: &str, target: u128) -> Binding {
    Binding {
        room_id: ROOM.into(),
        alias: alias.into(),
        trusted_senders: vec![SENDER.into()],
        thread_id: Uuid::from_u128(target),
    }
}

fn incoming(body: &str) -> IncomingEvent<'_> {
    IncomingEvent {
        room_id: ROOM,
        sender_id: SENDER,
        event_id: EVENT,
        body,
    }
}

#[test]
fn routes_only_direct_mentions_in_the_bound_room_from_trusted_users() {
    let dir = tempdir().unwrap();
    let route = binding("Агент", 1);
    let bindings = [route.clone()];
    let journal = Journal::open(dir.path()).unwrap();
    for body in [
        "Агент",
        "name@агент",
        "(@агенты)",
        "@агент-2",
        "@агент_2",
        "@агент:example.org",
        "https://example.org/@агент",
        "@@агент",
    ] {
        assert!(
            journal
                .enqueue(&bindings, incoming(body))
                .unwrap()
                .is_empty(),
            "{body}"
        );
    }
    let event = incoming("Привет (@АГЕНТ)! Чувствительный текст.");
    assert!(
        journal
            .enqueue(
                &bindings,
                IncomingEvent {
                    room_id: "!wrong:example.org",
                    ..event
                }
            )
            .unwrap()
            .is_empty()
    );
    assert!(
        journal
            .enqueue(
                &bindings,
                IncomingEvent {
                    sender_id: "@other:example.org",
                    ..event
                }
            )
            .unwrap()
            .is_empty()
    );
    let deliveries = journal.enqueue(&bindings, event).unwrap();
    let delivery = &deliveries[0];
    assert_eq!(delivery.thread_id, route.thread_id);
    assert_eq!(delivery.state, DeliveryState::Pending);
    let payload = fs::read_to_string(dir.path().join(format!("{}.record", delivery.id))).unwrap();
    assert!(delivery.matches_message(event));
    assert!(!delivery.matches_message(IncomingEvent {
        event_id: "$other",
        ..event
    }));
    assert!(!delivery.matches_message(IncomingEvent {
        sender_id: "@other:example.org",
        ..event
    }));
    assert!(!delivery.matches_message(IncomingEvent {
        room_id: "!wrong:example.org",
        ..event
    }));
    assert!(!delivery.matches_message(IncomingEvent {
        body: "@агент-2",
        ..event
    }));
    assert!(delivery.authorized(&bindings));
    assert!(!delivery.authorized(&[binding("Агент", 2)]));
    assert!(!payload.contains("Чувствительный текст"));
    let wire = serde_json::from_str::<serde_json::Value>(&payload).unwrap();
    assert_eq!(wire["state"], "Pending");
    assert_eq!(wire["roomId"], ROOM);
    assert_eq!(wire["eventId"], EVENT);
    assert_eq!(wire["senderId"], SENDER);
    assert!(journal.status("../some-file").unwrap().is_none());
}

#[test]
fn persists_frozen_target_and_requires_authorization_before_retry() {
    let dir = tempdir().unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    let event = incoming("@bot @other");
    let bindings = [binding("bot", 1), binding("other", 2)];
    let made = journal.enqueue(&bindings, event).unwrap();
    let id = &made[0].id;

    let changed = [binding("BOT", 3), binding("other", 2)];
    let duplicate = journal.enqueue(&changed, event).unwrap();
    assert_eq!(duplicate, made);
    assert_eq!(
        journal
            .dispatch(id, &changed, |_| panic!("original target changed"))
            .unwrap()
            .state,
        DeliveryState::Failed
    );
    assert_eq!(
        journal.resolve(id, false).unwrap().state,
        DeliveryState::Pending
    );
    assert_eq!(
        journal.resolve(id, false).unwrap().state,
        DeliveryState::Pending
    );

    let mut revoked = bindings.clone();
    revoked[0].trusted_senders = vec!["@other:example.org".into()];
    assert_eq!(
        journal
            .dispatch(id, &revoked, |_| panic!("sender revoked"))
            .unwrap()
            .state,
        DeliveryState::Failed
    );
    assert_eq!(
        journal.resolve(id, false).unwrap().state,
        DeliveryState::Pending
    );
    assert_eq!(
        journal
            .dispatch(id, &bindings, |record| {
                assert_eq!(record.state, DeliveryState::Sending);
                assert_eq!(record.thread_id, bindings[0].thread_id);
                assert_eq!(
                    journal.status(id).unwrap().unwrap().state,
                    DeliveryState::Sending
                );
                Ok(())
            })
            .unwrap()
            .state,
        DeliveryState::Queued
    );
    assert_eq!(
        journal.resolve(id, false).unwrap().state,
        DeliveryState::Queued
    );
    assert_eq!(journal.fail(id).unwrap().state, DeliveryState::Queued);
}

#[test]
fn ambiguous_failure_requires_owner_resolution_after_reopening() {
    let dir = tempdir().unwrap();
    let bindings = [binding("bot", 1)];
    let event = incoming("@bot");
    let journal = Journal::open(dir.path()).unwrap();
    let records = journal.enqueue(&bindings, event).unwrap();
    let id = &records[0].id;
    let result = journal
        .dispatch(id, &bindings, |_| {
            Err(io::Error::other("simulated failure").into())
        })
        .unwrap();
    assert_eq!(result.state, DeliveryState::Uncertain);
    drop(journal);

    let journal = Journal::open(dir.path()).unwrap();
    assert_eq!(journal.enqueue(&bindings, event).unwrap(), vec![result]);
    assert_eq!(
        journal
            .dispatch(id, &bindings, |_| panic!("automatic retry"))
            .unwrap()
            .state,
        DeliveryState::Uncertain
    );
    assert_eq!(
        journal.resolve(id, true).unwrap().state,
        DeliveryState::Queued
    );
    assert_eq!(
        journal
            .dispatch(id, &bindings, |_| panic!("already delivered"))
            .unwrap()
            .state,
        DeliveryState::Queued
    );
}

#[test]
fn concurrent_enqueue_and_dispatch_only_run_one_transport() {
    let dir = tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(8));
    let ids: Vec<_> = (0..8)
        .map(|_| {
            let journal = Journal::open(dir.path()).unwrap();
            let barrier = barrier.clone();
            let calls = calls.clone();
            std::thread::spawn(move || {
                let bindings = [binding("bot", 1)];
                barrier.wait();
                let entry = journal
                    .enqueue(&bindings, incoming("@bot"))
                    .unwrap()
                    .pop()
                    .unwrap();
                journal
                    .dispatch(&entry.id, &bindings, |_| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .unwrap()
                    .id
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert!(ids.iter().all(|id| id == &ids[0]));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        Journal::open(dir.path()).unwrap().list().unwrap()[0].state,
        DeliveryState::Queued
    );
}

#[test]
fn opening_during_live_send_does_not_recover_it() {
    let dir = tempdir().unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    let bindings = [binding("bot", 1)];
    let id = journal.enqueue(&bindings, incoming("@bot")).unwrap()[0]
        .id
        .clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (leave_tx, leave_rx) = mpsc::channel();

    let thread = {
        let id = id.clone();
        let other_bindings = bindings.clone();
        std::thread::spawn(move || {
            journal.dispatch(&id, &other_bindings, |_| {
                entered_tx.send(()).unwrap();
                leave_rx.recv().unwrap();
                Ok(())
            })
        })
    };
    entered_rx.recv().unwrap();
    let observer = Journal::open(dir.path()).unwrap();
    let observed = observer.status(&id).unwrap().unwrap().state;
    let resolve = observer.resolve(&id, false);
    let competing_dispatch = observer.dispatch(&id, &bindings, |_| panic!("second live sender"));
    leave_tx.send(()).unwrap();
    assert_eq!(observed, DeliveryState::Sending);
    assert!(matches!(resolve, Err(RelayError::Busy)));
    assert_eq!(competing_dispatch.unwrap().state, DeliveryState::Sending);
    assert_eq!(thread.join().unwrap().unwrap().state, DeliveryState::Queued);
}

#[test]
fn unexpected_process_exit_recovers_to_uncertain() {
    let dir = tempdir().unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    let bindings = [binding("bot", 1)];
    let id = journal.enqueue(&bindings, incoming("@bot")).unwrap()[0]
        .id
        .clone();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::crash_during_transport_helper"])
        .env("PARLEY_RELAY_TEST_CRASH_ROOT", dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(23));
    assert_eq!(
        journal.status(&id).unwrap().unwrap().state,
        DeliveryState::Sending
    );
    let recovered = Journal::open(dir.path()).unwrap();
    assert_eq!(
        recovered.status(&id).unwrap().unwrap().state,
        DeliveryState::Uncertain
    );
    assert_eq!(
        recovered
            .dispatch(&id, &bindings, |_| panic!("automatic retry"))
            .unwrap()
            .state,
        DeliveryState::Uncertain
    );
}

#[test]
fn crash_during_transport_helper() {
    let Some(directory) = std::env::var_os("PARLEY_RELAY_TEST_CRASH_ROOT") else {
        return;
    };
    let journal = Journal::open(directory).unwrap();
    let id = &journal.list().unwrap()[0].id;
    journal
        .dispatch(id, &[binding("bot", 1)], |_| std::process::exit(23))
        .unwrap();
    panic!("transport was not called");
}

#[test]
fn recognizes_legacy_claim_even_after_rerouting() {
    let dir = tempdir().unwrap();
    let old_target = Uuid::from_u128(1);
    let metadata =
        serde_json::json!({"roomId":ROOM,"eventId":EVENT,"senderId":SENDER,"threadId":old_target});
    fs::write(dir.path().join("a".repeat(64)), metadata.to_string()).unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    let bindings = [binding("bot", 2)];
    let records = journal.enqueue(&bindings, incoming("@bot")).unwrap();
    assert_eq!(records[0].thread_id, old_target);
    assert_eq!(records[0].state, DeliveryState::Uncertain);
    assert_eq!(
        journal
            .dispatch(&records[0].id, &bindings, |_| panic!("legacy attempt"))
            .unwrap(),
        records[0]
    );
}

#[test]
fn validates_binding_wire_format_and_rejects_normalized_duplicates() {
    let route = binding("Йод", 1);
    let serialized = serde_json::to_value(&route).unwrap();
    assert_eq!(serialized["roomId"], ROOM);
    assert_eq!(serialized["senders"][0], SENDER);
    assert_eq!(
        serde_json::from_value::<Binding>(serialized).unwrap(),
        route
    );
    assert!(matches!(
        validate_bindings(&[route, binding("и\u{306}од", 2)]),
        Err(RelayError::Binding { index: 1, .. })
    ));
}

#[test]
fn multiple_aliases_for_one_thread_share_the_original_delivery() {
    let dir = tempdir().unwrap();
    let journal = Journal::open(dir.path()).unwrap();
    let event = incoming("@bot @also");
    let bindings = [binding("bot", 1), binding("also", 1)];
    let first = journal.enqueue(&bindings, event).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].alias, "bot");
    assert_eq!(journal.list().unwrap(), first);
    let reversed = [binding("also", 1), binding("bot", 1)];
    assert_eq!(journal.enqueue(&reversed, event).unwrap(), first);
    let rerouted = [binding("bot", 2), binding("also", 1)];
    assert_eq!(journal.enqueue(&rerouted, event).unwrap(), first);
}
