use std::{collections::HashSet, sync::Arc, time::Duration};

use matrix_sdk::{
    Client, EncryptionState, Room as SdkRoom, RoomState,
    config::SyncSettings,
    deserialized_responses::TimelineEvent,
    room::MessagesOptions,
    ruma::{
        EventId, OwnedRoomId, RoomId, UserId,
        api::client::room::{
            create_room::v3::{Request as CreateRoomRequest, RoomPreset},
            get_room_event::v3::Request as GetRoomEventRequest,
        },
        events::{
            AnyMessageLikeEvent, AnySyncMessageLikeEvent, AnySyncTimelineEvent, AnyTimelineEvent,
            InitialStateEvent, MessageLikeEvent, SyncMessageLikeEvent,
            room::{
                encrypted::OriginalSyncRoomEncryptedEvent,
                encryption::RoomEncryptionEventContent,
                message::{MessageType, Relation, RoomMessageEventContent},
            },
        },
        serde::Raw,
    },
};
use serde::Serialize;
use thiserror::Error;
use tokio::sync::Mutex;
use url::Url;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub id: String,
    pub name: String,
    pub encrypted: bool,
    pub invited: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub sender: String,
    pub body: String,
    pub timestamp: u64,
}

#[derive(Debug, Error)]
pub enum MatrixError {
    #[error(
        "Enter a valid HTTPS Matrix homeserver URL without credentials, a query, or a fragment."
    )]
    InvalidHomeserver,
    #[error("Enter a Matrix username and password.")]
    MissingCredentials,
    #[error("Enter a valid Matrix room ID.")]
    InvalidRoomId,
    #[error("Enter a valid Matrix event ID.")]
    InvalidEventId,
    #[error("Enter a valid Matrix user ID such as @name:example.org.")]
    InvalidUserId,
    #[error("This Matrix room is unavailable.")]
    UnknownRoom,
    #[error("Join this Matrix room first.")]
    RoomNotJoined,
    #[error("This room does not have a pending invitation.")]
    RoomNotInvited,
    #[error("This operation requires confirmed end-to-end encryption.")]
    RoomNotEncrypted,
    #[error("Enter a room name.")]
    MissingRoomName,
    #[error("Enter a message.")]
    MissingMessage,
    #[error("The original encrypted Matrix text message could not be verified and decrypted.")]
    MessageUnavailable,
    #[error("Could not initialize the HTTPS connection.")]
    ClientSetup,
    #[error("Matrix login failed. Check the homeserver, credentials, and password login support.")]
    Login,
    #[error("The Matrix homeserver did not complete {0}.")]
    Request(&'static str),
}

pub struct MatrixSession {
    client: Client,
    user_id: String,
    // This tracks rooms observed by /sync, so joining one via a separate request
    // does not turn its initial history into live notifications.
    sync: Mutex<SyncCursor>,
}

struct SyncCursor {
    next_batch: String,
    joined_rooms: HashSet<OwnedRoomId>,
}

impl MatrixSession {
    pub async fn login(
        homeserver: &str,
        username: &str,
        password: &str,
    ) -> Result<Self, MatrixError> {
        let homeserver = parse_homeserver(homeserver)?;
        let username = username.trim();
        if username.is_empty() || password.is_empty() {
            return Err(MatrixError::MissingCredentials);
        }

        let client = build_client(homeserver).await?;
        let logged_in = client
            .matrix_auth()
            .login_username(username, password)
            .initial_device_display_name("Parley")
            .send()
            .await
            .map_err(|_| MatrixError::Login)?;

        let initial_sync = match client
            .sync_once(SyncSettings::default().timeout(Duration::ZERO))
            .await
        {
            Ok(response) => response,
            Err(_) => {
                let _ = client.logout().await;
                return Err(MatrixError::Request("initial sync"));
            }
        };
        Ok(Self {
            client,
            user_id: logged_in.user_id.to_string(),
            sync: Mutex::new(SyncCursor {
                next_batch: initial_sync.next_batch,
                joined_rooms: initial_sync.rooms.joined.into_keys().collect(),
            }),
        })
    }

    pub fn user_id(&self) -> String {
        self.user_id.clone()
    }

    pub async fn logout(&self) -> Result<(), MatrixError> {
        self.client
            .logout()
            .await
            .map_err(|_| MatrixError::Request("logout"))
    }

    pub async fn sync_once(&self) -> Result<Vec<(String, Message)>, MatrixError> {
        let mut cursor = self.sync.lock().await;
        let response = self
            .client
            .sync_once(
                SyncSettings::default()
                    .token(cursor.next_batch.clone())
                    .timeout(Duration::ZERO),
            )
            .await
            .map_err(|_| MatrixError::Request("sync"))?;
        cursor.next_batch = response.next_batch;

        for room_id in response
            .rooms
            .left
            .keys()
            .chain(response.rooms.invited.keys())
            .chain(response.rooms.knocked.keys())
        {
            cursor.joined_rooms.remove(room_id);
        }
        let mut new_messages = Vec::new();
        for (room_id, update) in response.rooms.joined {
            if cursor.joined_rooms.insert(room_id.clone()) {
                continue;
            }
            if !self
                .client
                .get_room(&room_id)
                .is_some_and(|room| room.encryption_state().is_encrypted())
            {
                continue;
            }
            for event in update.timeline.events {
                if let Some(message) = read_encrypted_text(&event, &room_id) {
                    new_messages.push((room_id.to_string(), message));
                }
            }
        }
        Ok(new_messages)
    }

    pub async fn rooms(&self) -> Vec<Room> {
        let joined = self.client.joined_rooms();
        let invited = self.client.invited_rooms();
        let mut rooms = Vec::with_capacity(joined.len() + invited.len());
        for room in joined.into_iter().chain(invited) {
            rooms.push(room_summary(&room).await);
        }
        rooms.sort_by(|left, right| (&left.name, &left.id).cmp(&(&right.name, &right.id)));
        rooms
    }

    pub async fn messages(&self, room_id: &str, limit: u16) -> Result<Vec<Message>, MatrixError> {
        let room = self.joined_room(room_id)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let encryption = room
            .latest_encryption_state()
            .await
            .map_err(|_| MatrixError::Request("checking room encryption"))?;
        let encrypted_only = !matches!(encryption, EncryptionState::NotEncrypted);
        let limit = limit.min(100);
        let mut options = MessagesOptions::backward();
        options.limit = limit.into();
        options.filter.types = Some(if encrypted_only {
            vec!["m.room.encrypted".into()]
        } else {
            vec!["m.room.message".into()]
        });
        let page = room
            .messages(options)
            .await
            .map_err(|_| MatrixError::Request("message history"))?;
        Ok(page
            .chunk
            .iter()
            .rev()
            .filter_map(|event| {
                if encrypted_only
                    || !matches!(room.encryption_state(), EncryptionState::NotEncrypted)
                {
                    read_encrypted_text(event, room.room_id())
                } else {
                    read_text(event)
                }
            })
            .collect())
    }

    pub async fn message(&self, room_id: &str, event_id: &str) -> Result<Message, MatrixError> {
        let event_id = EventId::parse(event_id).map_err(|_| MatrixError::InvalidEventId)?;
        let _sync = self.sync.lock().await;
        let room = self.joined_room(room_id)?;
        let room_id = room.room_id();
        if !room
            .latest_encryption_state()
            .await
            .map_err(|_| MatrixError::Request("checking room encryption"))?
            .is_encrypted()
        {
            return Err(MatrixError::RoomNotEncrypted);
        }

        let request = GetRoomEventRequest::new(room_id.to_owned(), event_id.clone());
        let response = self
            .client
            .send(request)
            .await
            .map_err(|_| MatrixError::Request("fetching the Matrix message"))?;
        let encrypted = original_ciphertext(&response.event, room_id, &event_id)
            .ok_or(MatrixError::MessageUnavailable)?;
        let event = room
            .decrypt_event(encrypted, None)
            .await
            .map_err(|_| MatrixError::MessageUnavailable)?;

        read_encrypted_text(&event, room_id)
            .filter(|message| message.id == event_id.as_str())
            .ok_or(MatrixError::MessageUnavailable)
    }

    pub async fn create_encrypted_room(&self, name: &str) -> Result<Room, MatrixError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(MatrixError::MissingRoomName);
        }
        let mut request = CreateRoomRequest::new();
        request.name = Some(name.to_owned());
        request.preset = Some(RoomPreset::PrivateChat);
        request.initial_state.push(
            InitialStateEvent::with_empty_state_key(
                RoomEncryptionEventContent::with_recommended_defaults(),
            )
            .to_raw_any(),
        );
        let room = self
            .client
            .create_room(request)
            .await
            .map_err(|_| MatrixError::Request("creating an encrypted room"))?;

        Ok(Room {
            id: room.room_id().to_string(),
            name: name.to_owned(),
            encrypted: true,
            invited: false,
        })
    }

    pub async fn join(&self, room_id: &str) -> Result<(), MatrixError> {
        let room = self.room(room_id)?;
        if room.state() != RoomState::Invited {
            return Err(MatrixError::RoomNotInvited);
        }
        room.join()
            .await
            .map_err(|_| MatrixError::Request("joining the invited room"))
    }

    pub async fn invite(&self, room_id: &str, user_id: &str) -> Result<(), MatrixError> {
        let room = self.joined_room(room_id)?;
        let user_id = UserId::parse(user_id.trim()).map_err(|_| MatrixError::InvalidUserId)?;
        room.invite_user_by_id(&user_id)
            .await
            .map_err(|_| MatrixError::Request("inviting the Matrix user"))
    }

    pub async fn send_text(&self, room_id: &str, text: &str) -> Result<String, MatrixError> {
        let room = self.joined_room(room_id)?;
        if text.trim().is_empty() {
            return Err(MatrixError::MissingMessage);
        }
        // Keep /sync from changing the cached state between the check and the SDK send.
        let _sync = self.sync.lock().await;
        let encryption = room
            .latest_encryption_state()
            .await
            .map_err(|_| MatrixError::Request("checking room encryption"))?;
        if !encryption.is_encrypted() {
            return Err(MatrixError::RoomNotEncrypted);
        }
        let response = room
            .send(RoomMessageEventContent::text_plain(text))
            .await
            .map_err(|_| MatrixError::Request("sending the encrypted message"))?;
        Ok(response.response.event_id.to_string())
    }

    fn room(&self, room_id: &str) -> Result<SdkRoom, MatrixError> {
        let room_id = RoomId::parse(room_id).map_err(|_| MatrixError::InvalidRoomId)?;
        self.client
            .get_room(&room_id)
            .ok_or(MatrixError::UnknownRoom)
    }

    fn joined_room(&self, room_id: &str) -> Result<SdkRoom, MatrixError> {
        let room = self.room(room_id)?;
        if room.state() != RoomState::Joined {
            return Err(MatrixError::RoomNotJoined);
        }
        Ok(room)
    }
}

async fn build_client(homeserver: Url) -> Result<Client, MatrixError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // The ring provider uses standard TLS and builds with the Android NDK toolchain.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| MatrixError::ClientSetup)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let http = reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| MatrixError::ClientSetup)?;
    Client::builder()
        .homeserver_url(homeserver)
        .http_client(http)
        .build()
        .await
        .map_err(|_| MatrixError::ClientSetup)
}

fn parse_homeserver(homeserver: &str) -> Result<Url, MatrixError> {
    let url = Url::parse(homeserver.trim()).map_err(|_| MatrixError::InvalidHomeserver)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(MatrixError::InvalidHomeserver);
    }
    Ok(url)
}

async fn room_summary(room: &SdkRoom) -> Room {
    let id = room.room_id().to_string();
    let name = room
        .display_name()
        .await
        .map(|name| name.to_string())
        .unwrap_or_else(|_| id.clone());
    Room {
        id,
        name,
        encrypted: room.encryption_state().is_encrypted(),
        invited: room.state() == RoomState::Invited,
    }
}

fn original_ciphertext<'a>(
    event: &'a Raw<AnyTimelineEvent>,
    room_id: &RoomId,
    event_id: &EventId,
) -> Option<&'a Raw<OriginalSyncRoomEncryptedEvent>> {
    let AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomEncrypted(
        MessageLikeEvent::Original(ciphertext),
    )) = event.deserialize().ok()?
    else {
        return None;
    };
    (ciphertext.room_id == room_id && ciphertext.event_id == event_id)
        .then(|| event.cast_ref_unchecked())
}

fn read_encrypted_text(event: &TimelineEvent, room_id: &RoomId) -> Option<Message> {
    event.encryption_info()?;
    let payload_room_id = event.raw().get_field::<OwnedRoomId>("room_id").ok()??;
    if payload_room_id != room_id {
        return None;
    }
    read_text(event)
}

fn read_text(event: &TimelineEvent) -> Option<Message> {
    let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(event),
    )) = event.raw().deserialize().ok()?
    else {
        return None;
    };
    if matches!(event.content.relates_to, Some(Relation::Replacement(_))) {
        return None;
    }
    let MessageType::Text(text) = event.content.msgtype else {
        return None;
    };
    Some(Message {
        id: event.event_id.to_string(),
        sender: event.sender.to_string(),
        body: text.body,
        timestamp: event.origin_server_ts.0.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::{
        deserialized_responses::{
            AlgorithmInfo, DecryptedRoomEvent, EncryptionInfo, VerificationState,
        },
        ruma::{event_id, room_id, user_id},
    };

    #[test]
    fn rejects_cleartext_and_url_credentials() {
        for url in [
            "http://example.org",
            "https://alice:password@example.org",
            "https://example.org?token=secret",
            "https://example.org#fragment",
        ] {
            assert!(matches!(
                parse_homeserver(url),
                Err(MatrixError::InvalidHomeserver)
            ));
        }
        let url = parse_homeserver(" https://example.org:8448/matrix ").unwrap();
        assert_eq!(url.as_str(), "https://example.org:8448/matrix");
    }

    #[tokio::test]
    async fn matrix_client_uses_the_https_only_ring_backend() {
        let homeserver = parse_homeserver("https://example.org").unwrap();
        let client = build_client(homeserver.clone()).await.unwrap();
        assert_eq!(client.homeserver(), homeserver);
        let error = client
            .http_client()
            .raw()
            .get("http://127.0.0.1:9")
            .send()
            .await
            .unwrap_err();
        assert!(error.is_builder());
    }

    #[test]
    fn decodes_text_and_ignores_replacement_events() {
        let text = text_event(r#"{"msgtype":"m.text","body":"hello"}"#);
        let message = read_text(&text).unwrap();
        assert_eq!(message.id, "$message:example.org");
        assert_eq!(message.sender, "@alice:example.org");
        assert_eq!(message.body, "hello");
        assert_eq!(message.timestamp, 1_713_000_000_001);

        let replacement = text_event(
            r#"{"msgtype":"m.text","body":"* edited","m.new_content":{"msgtype":"m.text","body":"edited"},"m.relates_to":{"rel_type":"m.replace","event_id":"$original:example.org"}}"#,
        );
        assert!(read_text(&replacement).is_none());
    }

    #[test]
    fn only_accepts_the_requested_original_ciphertext_envelope() {
        let room = room_id!("!room:example.org");
        let event = event_id!("$message:example.org");
        let encrypted = r#"{"algorithm":"m.megolm.v1.aes-sha2","ciphertext":"ciphertext","session_id":"session"}"#;
        let ciphertext = room_event("m.room.encrypted", encrypted, "");
        assert!(original_ciphertext(&ciphertext, room, event).is_some());
        assert!(original_ciphertext(&ciphertext, room_id!("!other:example.org"), event).is_none());
        assert!(original_ciphertext(&ciphertext, room, event_id!("$other:example.org")).is_none());

        let plaintext = room_event(
            "m.room.message",
            r#"{"msgtype":"m.text","body":"hello"}"#,
            "",
        );
        assert!(original_ciphertext(&plaintext, room, event).is_none());

        let redacted = room_event(
            "m.room.encrypted",
            "{}",
            r#","unsigned":{"redacted_because":{"type":"m.room.redaction","event_id":"$redaction:example.org","origin_server_ts":1713000000002,"sender":"@alice:example.org","content":{"redacts":"$message:example.org"}}}"#,
        );
        assert!(original_ciphertext(&redacted, room, event).is_none());
    }

    #[test]
    fn encrypted_text_requires_decryption_and_the_payload_room() {
        let room = room_id!("!room:example.org");
        let raw = room_event(
            "m.room.message",
            r#"{"msgtype":"m.text","body":"hello"}"#,
            "",
        );
        assert!(
            read_encrypted_text(&TimelineEvent::from_plaintext(raw.clone().cast()), room).is_none()
        );
        let decrypted = TimelineEvent::from_decrypted(
            DecryptedRoomEvent {
                event: raw,
                encryption_info: Arc::new(EncryptionInfo {
                    sender: user_id!("@alice:example.org").to_owned(),
                    sender_device: None,
                    forwarder: None,
                    algorithm_info: AlgorithmInfo::MegolmV1AesSha2 {
                        curve25519_key: String::new(),
                        sender_claimed_keys: Default::default(),
                        session_id: None,
                    },
                    verification_state: VerificationState::Verified,
                }),
                unsigned_encryption_info: None,
            },
            None,
        );
        assert_eq!(read_encrypted_text(&decrypted, room).unwrap().body, "hello");
        assert!(read_encrypted_text(&decrypted, room_id!("!other:example.org")).is_none());
    }

    fn room_event(event_type: &str, content: &str, extra: &str) -> Raw<AnyTimelineEvent> {
        Raw::from_json_string(format!(
            r#"{{"type":"{event_type}","room_id":"!room:example.org","event_id":"$message:example.org","sender":"@alice:example.org","origin_server_ts":1713000000001,"content":{content}{extra}}}"#
        ))
        .unwrap()
    }

    fn text_event(content: &str) -> TimelineEvent {
        let json = format!(
            r#"{{"type":"m.room.message","event_id":"$message:example.org","sender":"@alice:example.org","origin_server_ts":1713000000001,"content":{content}}}"#
        );
        TimelineEvent::from_plaintext(Raw::from_json_string(json).unwrap())
    }
}
