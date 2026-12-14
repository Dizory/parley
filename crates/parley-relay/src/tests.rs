use std::sync::{Arc, Barrier, Mutex};

use tempfile::tempdir;

use super::*;

const ROOM: &str = "!room:example.org";
const SENDER: &str = "@trusted:example.org";
const EVENT: &str = "$event";

#[derive(Clone, Default)]
struct FakeQueue {
    calls: Arc<Mutex<Vec<(Uuid, String)>>>,
    fail: bool,
}

impl QueueSink for FakeQueue {
    fn queue(&self, thread_id: Uuid, message: &str) -> Result<(), QueueError> {
        self.calls
            .lock()
            .unwrap()
            .push((thread_id, message.to_owned()));
        if self.fail {
            Err(io::Error::other("simulated failure").into())
        } else {
            Ok(())
        }
    }
}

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
    let queue = FakeQueue::default();
    let route = binding("Агент", 1);
    let relay = Relay::open(dir.path(), vec![route.clone()], queue.clone()).unwrap();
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
        assert!(relay.handle(incoming(body)).unwrap().is_empty(), "{body}");
    }
    let event = incoming("Привет (@АГЕНТ)! Чувствительный текст.");
    assert!(
        relay
            .handle(IncomingEvent {
                room_id: "!wrong:example.org",
                ..event
            })
            .unwrap()
            .is_empty()
    );
    assert!(
        relay
            .handle(IncomingEvent {
                sender_id: "@other:example.org",
                ..event
            })
            .unwrap()
            .is_empty()
    );
    let deliveries = relay.handle(event).unwrap();
    let delivery = &deliveries[0];
    assert!(matches!(delivery.outcome, DeliveryOutcome::Queued));
    assert_eq!(
        queue.calls.lock().unwrap().as_slice(),
        &[(
            route.thread_id,
            format!(
                "You were mentioned in Matrix. Parley event reference: {}.",
                delivery.event_ref
            )
        )]
    );
    let records = fs::read_dir(dir.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(records.len(), 1);
    let record = fs::read_to_string(records[0].path()).unwrap();
    assert!(!record.contains("Чувствительный текст"));
    let metadata = relay
        .lookup(route.thread_id, &delivery.event_ref)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            metadata.room_id.as_str(),
            metadata.sender_id.as_str(),
            metadata.event_id.as_str()
        ),
        (ROOM, SENDER, EVENT)
    );
    assert!(
        relay
            .lookup(Uuid::from_u128(2), &delivery.event_ref)
            .unwrap()
            .is_none()
    );
    assert!(
        relay
            .lookup(route.thread_id, "../some-file")
            .unwrap()
            .is_none()
    );

    let revoked = Relay::open(dir.path(), vec![], queue).unwrap();
    assert!(
        revoked
            .lookup(route.thread_id, &delivery.event_ref)
            .unwrap()
            .is_none()
    );
}

#[test]
fn deduplicates_ambiguous_failures_after_reopening_and_delivers_to_each_target() {
    let dir = tempdir().unwrap();
    let failing = FakeQueue {
        fail: true,
        ..FakeQueue::default()
    };
    let routes = vec![
        binding("bot", 1),
        binding("other", 2),
        binding("alternate", 1),
    ];
    let relay = Relay::open_with_locale(
        dir.path(),
        routes.clone(),
        failing.clone(),
        NotificationLocale::Ru,
    )
    .unwrap();
    let event = incoming("@bot @other @alternate");
    let attempted = relay.handle(event).unwrap();
    assert_eq!(attempted.len(), 2);
    assert!(
        attempted
            .iter()
            .all(|delivery| matches!(delivery.outcome, DeliveryOutcome::Unconfirmed(_)))
    );
    assert!(
        failing.calls.lock().unwrap()[0]
            .1
            .starts_with("Вас упомянули в Matrix.")
    );
    drop(relay);

    let queue = FakeQueue::default();
    let reopened = Relay::open(dir.path(), routes, queue.clone()).unwrap();
    let duplicates = reopened.handle(event).unwrap();
    assert!(
        duplicates
            .iter()
            .all(|delivery| matches!(delivery.outcome, DeliveryOutcome::AlreadyClaimed))
    );
    assert_eq!(duplicates[0].event_ref, attempted[0].event_ref);
    assert!(queue.calls.lock().unwrap().is_empty());
}

#[test]
fn only_one_relay_instance_claims_a_concurrent_delivery() {
    let dir = tempdir().unwrap();
    let queue = FakeQueue::default();
    let barrier = Arc::new(Barrier::new(8));
    let outcomes: Vec<_> = (0..8)
        .map(|_| {
            let relay = Relay::open(dir.path(), vec![binding("bot", 1)], queue.clone()).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                relay
                    .handle(incoming("@bot"))
                    .unwrap()
                    .pop()
                    .unwrap()
                    .outcome
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect();
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, DeliveryOutcome::Queued))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| matches!(o, DeliveryOutcome::AlreadyClaimed))
            .count(),
        7
    );
    assert_eq!(queue.calls.lock().unwrap().len(), 1);
}

#[test]
fn validates_binding_wire_format_and_rejects_normalized_duplicates() {
    let dir = tempdir().unwrap();
    let route = binding("Йод", 1);
    let serialized = serde_json::to_value(&route).unwrap();
    assert_eq!(serialized["roomId"], ROOM);
    assert_eq!(serialized["senders"][0], SENDER);
    assert_eq!(
        serde_json::from_value::<Binding>(serialized).unwrap(),
        route
    );

    let duplicates = vec![route.clone(), binding("и\u{306}од", 2)];
    assert!(matches!(
        Relay::open(dir.path(), duplicates, FakeQueue::default()),
        Err(RelayError::Binding { index: 1, .. })
    ));
}
