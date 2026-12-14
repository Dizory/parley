use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    io,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use uuid::Uuid;

mod journal;
pub use journal::{DeliveryState, Journal, Record};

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

#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("invalid relay binding {index}: {reason}")]
    Binding { index: usize, reason: &'static str },
    #[error("relay journal I/O failed")]
    Journal(#[from] io::Error),
    #[error("relay journal metadata is invalid")]
    Metadata(#[from] serde_json::Error),
    #[error("relay record not found")]
    NotFound,
    #[error("relay record is being updated by another process")]
    Busy,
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

        let mut command = Command::new(&self.executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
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
            .spawn()?;
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            let error = match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Ok(None) => io::Error::new(io::ErrorKind::TimedOut, "Codex queue timed out"),
                Err(error) => error,
            };
            if child.kill().is_ok() {
                let _ = child.wait();
            }
            return Err(error.into());
        };
        if status.success() {
            Ok(())
        } else {
            Err(QueueError::Exit(status))
        }
    }
}

pub fn validate_bindings(bindings: &[Binding]) -> Result<(), RelayError> {
    let mut routes = HashSet::new();
    for (index, binding) in bindings.iter().enumerate() {
        let invalid = |reason| RelayError::Binding { index, reason };
        let alias = normalize(&binding.alias);
        if alias.is_empty() || !alias.chars().all(valid_alias_character) {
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
        if !routes.insert((&binding.room_id, alias)) {
            return Err(invalid("duplicate alias in the same Matrix room"));
        }
    }
    Ok(())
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
