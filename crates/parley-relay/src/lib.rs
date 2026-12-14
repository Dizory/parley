use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub room_id: String,
    /// Alias without the mention's leading @.
    pub alias: String,
    #[serde(rename = "senders")]
    pub trusted_senders: Vec<String>,
    pub thread_id: Uuid,
}

#[derive(Clone, Copy, Debug)]
pub struct IncomingEvent<'a> {
    pub room_id: &'a str,
    pub sender_id: &'a str,
    pub event_id: &'a str,
    pub body: &'a str,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventMetadata {
    pub room_id: String,
    pub sender_id: String,
    pub event_id: String,
    pub thread_id: Uuid,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NotificationLocale {
    #[default]
    En,
    Ru,
}

#[derive(Debug)]
pub struct Delivery {
    pub thread_id: Uuid,
    pub event_ref: String,
    pub outcome: DeliveryOutcome,
}

#[derive(Debug)]
pub enum DeliveryOutcome {
    Queued,
    AlreadyClaimed,
    /// A claim was recorded before calling the sink. Future deliveries are suppressed.
    Unconfirmed(QueueError),
}

#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("invalid relay binding {index}: {reason}")]
    Binding { index: usize, reason: &'static str },
    #[error("relay journal I/O failed")]
    Journal(#[from] io::Error),
    #[error("relay journal metadata is invalid")]
    Metadata(#[from] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("could not run the Codex queue command")]
    Io(#[from] io::Error),
    #[error("the Codex queue command failed with {0}")]
    Exit(ExitStatus),
}

pub trait QueueSink: Send + Sync {
    fn queue(&self, thread_id: Uuid, message: &str) -> Result<(), QueueError>;
}

pub struct CodexQueue {
    executable: OsString,
}

impl CodexQueue {
    pub fn new(executable: impl AsRef<OsStr>) -> Self {
        Self {
            executable: executable.as_ref().to_owned(),
        }
    }
}

impl QueueSink for CodexQueue {
    fn queue(&self, thread_id: Uuid, message: &str) -> Result<(), QueueError> {
        // Windows command scripts may otherwise be interpreted via cmd.exe.
        #[cfg(windows)]
        if Path::new(&self.executable)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
        {
            return Err(
                io::Error::new(io::ErrorKind::InvalidInput, "expected a Codex executable").into(),
            );
        }

        let status = Command::new(&self.executable)
            .args([
                "queue",
                "--thread",
                &thread_id.to_string(),
                "--message",
                message,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(QueueError::Exit(status))
        }
    }
}

pub struct Relay<S> {
    journal_dir: PathBuf,
    bindings: Vec<Binding>,
    sink: S,
    locale: NotificationLocale,
}

impl<S: QueueSink> Relay<S> {
    pub fn open(
        journal_dir: impl AsRef<Path>,
        bindings: Vec<Binding>,
        sink: S,
    ) -> Result<Self, RelayError> {
        Self::open_with_locale(journal_dir, bindings, sink, NotificationLocale::En)
    }

    pub fn open_with_locale(
        journal_dir: impl AsRef<Path>,
        mut bindings: Vec<Binding>,
        sink: S,
        locale: NotificationLocale,
    ) -> Result<Self, RelayError> {
        let mut routes = HashSet::new();
        for (index, binding) in bindings.iter_mut().enumerate() {
            let invalid = |reason| RelayError::Binding { index, reason };
            binding.alias = normalize(&binding.alias);
            if binding.alias.is_empty() || !binding.alias.chars().all(valid_alias_character) {
                return Err(invalid(
                    "alias must contain only ASCII or Cyrillic letters, ASCII digits, hyphens, and underscores",
                ));
            }
            if !valid_id(&binding.room_id, '!') {
                return Err(invalid("expected a Matrix room ID"));
            }
            if binding.trusted_senders.is_empty()
                || !binding.trusted_senders.iter().all(|id| valid_user_id(id))
            {
                return Err(invalid("expected at least one Matrix user ID"));
            }
            if binding.thread_id.is_nil() {
                return Err(invalid("expected a non-nil Codex conversation UUID"));
            }
            if !routes.insert((binding.room_id.clone(), binding.alias.clone())) {
                return Err(invalid("duplicate alias in the same Matrix room"));
            }
        }
        let journal_dir = journal_dir.as_ref().to_path_buf();
        fs::create_dir_all(&journal_dir)?;
        Ok(Self {
            journal_dir,
            bindings,
            sink,
            locale,
        })
    }

    /// The caller supplies plaintext from a verified Matrix timeline event.
    pub fn handle(&self, event: IncomingEvent<'_>) -> Result<Vec<Delivery>, RelayError> {
        if !valid_id(event.event_id, '$') {
            return Ok(Vec::new());
        }

        let mut routes = self
            .bindings
            .iter()
            .filter(|binding| {
                binding.room_id == event.room_id
                    && binding
                        .trusted_senders
                        .iter()
                        .any(|id| id == event.sender_id)
            })
            .peekable();
        if routes.peek().is_none() {
            return Ok(Vec::new());
        }

        let body = normalize(event.body);
        let mut delivered_threads = HashSet::new();
        let mut deliveries = Vec::new();
        for binding in routes {
            if !direct_mention(&body, &binding.alias)
                || !delivered_threads.insert(binding.thread_id)
            {
                continue;
            }

            let metadata = EventMetadata {
                room_id: event.room_id.to_owned(),
                sender_id: event.sender_id.to_owned(),
                event_id: event.event_id.to_owned(),
                thread_id: binding.thread_id,
            };
            let event_ref = event_reference(&metadata);
            let outcome = if self.claim(&event_ref, &metadata)? {
                let message = match self.locale {
                    NotificationLocale::En => format!(
                        "You were mentioned in Matrix. Parley event reference: {event_ref}."
                    ),
                    NotificationLocale::Ru => format!(
                        "Вас упомянули в Matrix. Идентификатор события Parley: {event_ref}."
                    ),
                };
                match self.sink.queue(binding.thread_id, &message) {
                    Ok(()) => DeliveryOutcome::Queued,
                    Err(error) => DeliveryOutcome::Unconfirmed(error),
                }
            } else {
                DeliveryOutcome::AlreadyClaimed
            };
            deliveries.push(Delivery {
                thread_id: binding.thread_id,
                event_ref,
                outcome,
            });
        }
        Ok(deliveries)
    }

    /// Resolve only references authorized for this conversation and still covered by an owner binding.
    pub fn lookup(
        &self,
        thread_id: Uuid,
        event_ref: &str,
    ) -> Result<Option<EventMetadata>, RelayError> {
        if event_ref.len() != 64
            || !event_ref
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Ok(None);
        }
        let file = match File::open(self.journal_dir.join(event_ref)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let metadata: EventMetadata = serde_json::from_reader(BufReader::new(file))?;
        let authorized = metadata.thread_id == thread_id
            && event_reference(&metadata) == event_ref
            && self.bindings.iter().any(|binding| {
                binding.thread_id == thread_id
                    && binding.room_id == metadata.room_id
                    && binding.trusted_senders.contains(&metadata.sender_id)
            });
        Ok(authorized.then_some(metadata))
    }

    fn claim(&self, event_ref: &str, metadata: &EventMetadata) -> Result<bool, RelayError> {
        let mut claim = tempfile::NamedTempFile::new_in(&self.journal_dir)?;
        serde_json::to_writer(&mut claim, metadata)?;
        claim.as_file().sync_all()?;

        // Publishing without replacement makes the attempt exclusive across processes.
        // Leave the claim in place even if the command fails or the process exits.
        match claim.persist_noclobber(self.journal_dir.join(event_ref)) {
            Ok(file) => {
                file.sync_all()?;
                #[cfg(unix)]
                File::open(&self.journal_dir)?.sync_all()?;
                Ok(true)
            }
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.error.into()),
        }
    }
}

fn event_reference(metadata: &EventMetadata) -> String {
    let mut digest = Sha256::new();
    digest.update(b"parley-relay/v1");
    for id in [&metadata.room_id, &metadata.event_id] {
        digest.update((id.len() as u64).to_le_bytes());
        digest.update(id);
    }
    digest.update(metadata.thread_id.as_bytes());
    format!("{:x}", digest.finalize())
}

fn valid_id(id: &str, sigil: char) -> bool {
    id.starts_with(sigil)
        && id.len() > 1
        && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
}

fn valid_user_id(id: &str) -> bool {
    valid_id(id, '@')
        && id[1..]
            .split_once(':')
            .is_some_and(|(local, server)| !local.is_empty() && !server.is_empty())
}

fn normalize(value: &str) -> String {
    value.nfc().flat_map(char::to_lowercase).nfc().collect()
}

fn valid_alias_character(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(ch, '-' | '_')
        || (ch.is_alphabetic()
            && matches!(ch, '\u{0400}'..='\u{052f}' | '\u{1c80}'..='\u{1c8f}' | '\u{a640}'..='\u{a69f}'))
}

fn identifier_character(ch: char) -> bool {
    ch.is_alphanumeric() || is_combining_mark(ch) || matches!(ch, '-' | '_')
}

fn direct_mention(body: &str, alias: &str) -> bool {
    body.match_indices('@').any(|(index, _)| {
        if body[..index]
            .chars()
            .next_back()
            .is_some_and(|ch| identifier_character(ch) || matches!(ch, '@' | '/' | ':' | '.'))
        {
            return false;
        }
        let Some(suffix) = body[index + 1..].strip_prefix(alias) else {
            return false;
        };
        let mut suffix = suffix.chars();
        match suffix.next() {
            Some(ch) if identifier_character(ch) || ch == '@' => false,
            Some(':' | '.') => !suffix.next().is_some_and(identifier_character),
            _ => true,
        }
    })
}

#[cfg(test)]
mod tests;
