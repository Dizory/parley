use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufReader},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;

const ENTRY_EXTENSION: &str = ".record";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum DeliveryState {
    Pending,
    Sending,
    Queued,
    Uncertain,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub room_id: String,
    pub event_id: String,
    pub sender_id: String,
    pub alias: String,
    pub thread_id: Uuid,
    pub state: DeliveryState,
    pub created_at: u64,
}

impl Record {
    pub fn authorized(&self, bindings: &[Binding]) -> bool {
        bindings.iter().any(|binding| {
            binding.room_id == self.room_id
                && normalize(&binding.alias) == self.alias
                && binding.thread_id == self.thread_id
                && binding.trusted_senders.contains(&self.sender_id)
        })
    }

    pub fn matches_message(&self, event: IncomingEvent<'_>) -> bool {
        self.room_id == event.room_id
            && self.sender_id == event.sender_id
            && self.event_id == event.event_id
            && direct_mention(&normalize(event.body), &self.alias)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyClaim {
    room_id: String,
    event_id: String,
    sender_id: String,
    thread_id: Uuid,
}

#[derive(Clone, Debug)]
pub struct Journal {
    directory: PathBuf,
}

impl Journal {
    /// Open an account-specific directory and recover interrupted attempts.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, RelayError> {
        fs::create_dir_all(directory.as_ref())?;
        let journal = Self {
            directory: directory.as_ref().canonicalize()?,
        };
        for record in journal.list()? {
            if record.state != DeliveryState::Sending {
                continue;
            }
            if let Some(_lock) = journal.try_lock(&record.id)? {
                let mut current = journal.require(&record.id)?;
                if current.state == DeliveryState::Sending {
                    journal.transition(&mut current, DeliveryState::Uncertain)?;
                }
            }
        }
        Ok(journal)
    }

    /// The caller supplies plaintext from a verified Matrix timeline event.
    pub fn enqueue(
        &self,
        bindings: &[Binding],
        event: IncomingEvent<'_>,
    ) -> Result<Vec<Record>, RelayError> {
        validate_bindings(bindings)?;
        if !valid_id(event.event_id, '$') {
            return Ok(Vec::new());
        }

        let body = normalize(event.body);
        let routes: Vec<_> = bindings
            .iter()
            .filter_map(|binding| {
                if binding.room_id != event.room_id
                    || !binding
                        .trusted_senders
                        .iter()
                        .any(|id| id == event.sender_id)
                {
                    return None;
                }
                let alias = normalize(&binding.alias);
                direct_mention(&body, &alias).then_some((binding, alias))
            })
            .collect();
        if routes.is_empty() {
            return Ok(Vec::new());
        }

        // Two processes may see different alias ordering or binding snapshots.
        // Serialize enqueues for this event so they agree on per-thread deduplication.
        let event_key = record_id(event.room_id, event.event_id, "");
        let lock = self.lock_file(&event_key)?;
        lock.lock()?;
        let mut existing: Vec<_> = self
            .list()?
            .into_iter()
            .filter(|record| record.room_id == event.room_id && record.event_id == event.event_id)
            .collect();
        let mut records = Vec::new();
        let mut legacy_claims = None;
        for (binding, alias) in routes {
            let id = record_id(event.room_id, event.event_id, &alias);
            let current = existing.iter().find(|record| record.id == id).or_else(|| {
                existing
                    .iter()
                    .find(|record| record.thread_id == binding.thread_id)
            });
            if let Some(record) = current {
                if !records.iter().any(|entry: &Record| entry.id == record.id) {
                    records.push(record.clone());
                }
                continue;
            }

            if legacy_claims.is_none() {
                legacy_claims = Some(self.legacy_claims(event.room_id, event.event_id)?);
            }
            let legacy = legacy_claims.as_deref().unwrap_or_default();
            // The old format omitted aliases and may represent a successful send.
            // If there is no exact thread match, preserve an old target conservatively
            // and require manual resolution instead of risking another notification.
            let prior = legacy
                .iter()
                .find(|claim| claim.thread_id == binding.thread_id)
                .or_else(|| legacy.first());
            let thread_id = prior.map_or(binding.thread_id, |claim| claim.thread_id);
            if let Some(record) = existing.iter().find(|record| record.thread_id == thread_id) {
                if !records.iter().any(|entry| entry.id == record.id) {
                    records.push(record.clone());
                }
                continue;
            }
            let record = Record {
                id,
                room_id: event.room_id.to_owned(),
                event_id: event.event_id.to_owned(),
                sender_id: prior
                    .map_or(event.sender_id, |claim| &claim.sender_id)
                    .to_owned(),
                alias,
                thread_id,
                state: prior.map_or(DeliveryState::Pending, |_| DeliveryState::Uncertain),
                created_at: unix_millis()?,
            };
            let record = if self.publish(&record, false)? {
                record
            } else {
                self.require(&record.id)?
            };
            existing.push(record.clone());
            records.push(record);
        }
        Ok(records)
    }

    pub fn list(&self) -> Result<Vec<Record>, RelayError> {
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(record) = name
                .to_str()
                .and_then(|name| name.strip_suffix(ENTRY_EXTENSION))
                .filter(|id| valid_key(id))
                .map(|id| self.status(id))
                .transpose()?
                .flatten()
            {
                records.push(record);
            }
        }
        records
            .sort_by(|left, right| (left.created_at, &left.id).cmp(&(right.created_at, &right.id)));
        Ok(records)
    }

    /// Read a snapshot without attempting recovery or dispatch.
    pub fn status(&self, id: &str) -> Result<Option<Record>, RelayError> {
        if !valid_key(id) {
            return Ok(None);
        }
        let file = match File::open(self.entry_path(id)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let record: Record = serde_json::from_reader(BufReader::new(file))?;
        if record.id != id || record_id(&record.room_id, &record.event_id, &record.alias) != id {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "relay record ID mismatch").into(),
            );
        }
        Ok(Some(record))
    }

    /// The transport runs under the record lock after Sending is durable.
    pub fn dispatch(
        &self,
        id: &str,
        bindings: &[Binding],
        send: impl FnOnce(&Record) -> Result<(), QueueError>,
    ) -> Result<Record, RelayError> {
        validate_bindings(bindings)?;
        self.require(id)?;
        let Some(_lock) = self.try_lock(id)? else {
            return self.require(id);
        };
        let mut record = self.require(id)?;
        match record.state {
            DeliveryState::Sending => self.transition(&mut record, DeliveryState::Uncertain)?,
            DeliveryState::Pending => {
                if record.authorized(bindings) {
                    self.transition(&mut record, DeliveryState::Sending)?;
                    let outcome = if send(&record).is_ok() {
                        DeliveryState::Queued
                    } else {
                        DeliveryState::Uncertain
                    };
                    self.transition(&mut record, outcome)?;
                } else {
                    self.transition(&mut record, DeliveryState::Failed)?;
                }
            }
            _ => {}
        }
        Ok(record)
    }

    /// Confirm delivery or permit an explicit retry of an unresolved attempt.
    pub fn resolve(&self, id: &str, delivered: bool) -> Result<Record, RelayError> {
        self.require(id)?;
        let _lock = self.try_lock(id)?.ok_or(RelayError::Busy)?;
        let mut record = self.require(id)?;
        if matches!(
            record.state,
            DeliveryState::Uncertain | DeliveryState::Failed
        ) {
            let state = if delivered {
                DeliveryState::Queued
            } else {
                DeliveryState::Pending
            };
            self.transition(&mut record, state)?;
        }
        Ok(record)
    }

    /// Record a definitive pre-transport failure.
    pub fn fail(&self, id: &str) -> Result<Record, RelayError> {
        self.require(id)?;
        let _lock = self.try_lock(id)?.ok_or(RelayError::Busy)?;
        let mut record = self.require(id)?;
        if record.state == DeliveryState::Pending {
            self.transition(&mut record, DeliveryState::Failed)?;
        }
        Ok(record)
    }

    fn require(&self, id: &str) -> Result<Record, RelayError> {
        self.status(id)?.ok_or(RelayError::NotFound)
    }

    fn entry_path(&self, id: &str) -> PathBuf {
        self.directory.join(format!("{id}{ENTRY_EXTENSION}"))
    }

    fn lock_file(&self, id: &str) -> io::Result<File> {
        // Keep the sidecar inode in place so every process locks the same file.
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.directory.join(format!("{id}.lock")))
    }

    fn try_lock(&self, id: &str) -> Result<Option<File>, RelayError> {
        let lock = self.lock_file(id)?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(lock)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn transition(&self, record: &mut Record, state: DeliveryState) -> Result<(), RelayError> {
        record.state = state;
        self.publish(record, true)?;
        Ok(())
    }

    fn publish(&self, record: &Record, replace: bool) -> Result<bool, RelayError> {
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut file, record)?;
        file.as_file().sync_all()?;
        let path = self.entry_path(&record.id);
        let result = if replace {
            file.persist(path)
        } else {
            file.persist_noclobber(path)
        };
        match result {
            Ok(file) => {
                file.sync_all()?;
                #[cfg(unix)]
                File::open(&self.directory)?.sync_all()?;
                Ok(true)
            }
            Err(error) if !replace && error.error.kind() == io::ErrorKind::AlreadyExists => {
                Ok(false)
            }
            Err(error) => Err(error.error.into()),
        }
    }

    fn legacy_claims(&self, room_id: &str, event_id: &str) -> Result<Vec<LegacyClaim>, RelayError> {
        let mut claims = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if !name.to_str().is_some_and(valid_key) {
                continue;
            }
            let claim: LegacyClaim =
                serde_json::from_reader(BufReader::new(File::open(entry.path())?))?;
            if claim.room_id == room_id && claim.event_id == event_id {
                claims.push(claim);
            }
        }
        claims.sort_by_key(|claim| claim.thread_id);
        Ok(claims)
    }
}

fn record_id(room_id: &str, event_id: &str, alias: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"parley-relay/recipient/v1");
    for id in [room_id, event_id, alias] {
        digest.update((id.len() as u64).to_le_bytes());
        digest.update(id);
    }
    format!("{:x}", digest.finalize())
}

fn valid_key(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn unix_millis() -> Result<u64, RelayError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .ok_or_else(|| io::Error::other("invalid local system time").into())
}
