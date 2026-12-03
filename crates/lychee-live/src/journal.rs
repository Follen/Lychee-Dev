//! Durable request admission and conservative crash recovery.

use crate::{
    invalid, pending,
    protocol::{Connection, Operation, Receipt, Request, Token},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntentState {
    Waiting,
    NotSent,
    Sending,
    Submitted,
    Uncertain,
    Done,
    Expired,
}

impl IntentState {
    fn in_flight(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Sending | Self::Submitted | Self::Uncertain
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JournalEntry {
    pub ticket: Token,
    pub deadline_millis: u64,
    pub state: IntentState,
    pub receipt: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_evidence: Option<RecoveryEvidence>,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_sent_code: Option<NotSentCode>,
    pub cleanup_error: Option<String>,
    /// False when desktop key release failed after all cleanup attempts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources_released: Option<bool>,
    request_digest: String,
    pub(crate) slot: Option<PublishedSlot>,
    #[serde(default)]
    pub(crate) reload: bool,
}

impl JournalEntry {
    /// A terminal result is durable but its published payload still needs retirement.
    pub fn needs_cleanup(&self) -> bool {
        matches!(self.state, IntentState::Done | IntentState::Expired) && self.slot.is_some()
    }

    /// Whether the original operation requested a runtime reload.
    pub fn is_reload(&self) -> bool {
        self.reload
    }
}

/// The class of a failure before any input was submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotSentCode {
    InvalidArgs,
    InvalidData,
    CapabilityOrEnv,
    Pending,
    Cancelled,
}

impl From<io::ErrorKind> for NotSentCode {
    fn from(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::InvalidInput => Self::InvalidArgs,
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => Self::InvalidData,
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Pending,
            io::ErrorKind::Interrupted => Self::Cancelled,
            _ => Self::CapabilityOrEnv,
        }
    }
}

/// An observation that can settle a reload when its old mailbox has retired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecoveryEvidence {
    RuntimeReplaced { runtime: Token },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct PublishedSlot {
    pub index: u16,
    pub digest: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    connection: Connection,
    entries: BTreeMap<Token, JournalEntry>,
    ack_ticket: Option<Token>,
}

pub(crate) struct Journal {
    path: PathBuf,
    data: Snapshot,
    _lock: File,
}

impl Journal {
    pub(crate) fn open(
        project_connection: &Path,
        connection: &Connection,
        require_existing: bool,
    ) -> io::Result<Self> {
        fs::create_dir_all(project_connection)?;
        let lock = exclusive(&project_connection.join("journal.lock"))?;
        let path = project_connection.join("journal.json");
        let recovery_error = |detail: &dyn std::fmt::Display| {
            invalid(&format!(
                "journal recovery required for {}: {detail}",
                path.display()
            ))
        };
        let mut data: Snapshot =
            match read_json(&path, 128 * 1024 * 1024).map_err(|error| recovery_error(&error))? {
                Some(snapshot) => snapshot,
                None if require_existing => return Err(recovery_error(&"journal.json is missing")),
                None => Snapshot {
                    connection: connection.clone(),
                    entries: BTreeMap::new(),
                    ack_ticket: None,
                },
            };
        if &data.connection != connection {
            return Err(recovery_error(&"journal connection identity mismatch"));
        }
        let mut changed = false;
        for entry in data.entries.values_mut() {
            let state = match entry.state {
                IntentState::Waiting => IntentState::NotSent,
                IntentState::Sending => IntentState::Uncertain,
                _ => continue,
            };
            entry.state = state;
            entry.reason = Some("interrupted before journal completion".into());
            changed = true;
        }
        let journal = Self {
            path,
            data,
            _lock: lock,
        };
        if changed {
            journal.save()?;
        }
        Ok(journal)
    }

    pub(crate) fn has_in_flight(&self) -> bool {
        self.data
            .entries
            .values()
            .any(|entry| entry.state.in_flight())
    }

    pub(crate) fn has_pending_cleanup(&self) -> bool {
        self.data.entries.values().any(JournalEntry::needs_cleanup)
    }

    pub(crate) fn requires_reload(&self) -> bool {
        self.data
            .entries
            .values()
            .any(|entry| entry.receipt.as_ref().is_some_and(Receipt::cleanup_failed))
    }

    pub(crate) fn begin(&mut self, request: &Request) -> io::Result<()> {
        if self.has_pending_cleanup() {
            return Err(pending("original ticket still needs slot cleanup"));
        }
        if self.has_in_flight() {
            return Err(pending("connection already has an in-flight operation"));
        }
        if self.requires_reload() && request.operation != Operation::Reload {
            return Err(pending(
                "previous probe failed resource cleanup; reload the UI before running another command",
            ));
        }
        let digest = blake3::hash(&serde_json::to_vec(request)?)
            .to_hex()
            .to_string();
        if let Some(prior) = self.data.entries.get(&request.ticket)
            && (prior.state != IntentState::NotSent || prior.request_digest != digest)
        {
            return Err(invalid("ticket already used or original request changed"));
        }
        self.data.entries.insert(
            request.ticket.clone(),
            JournalEntry {
                ticket: request.ticket.clone(),
                deadline_millis: request.deadline_millis,
                state: IntentState::Waiting,
                receipt: None,
                recovery_evidence: None,
                reason: None,
                not_sent_code: None,
                cleanup_error: None,
                resources_released: None,
                request_digest: digest,
                slot: None,
                reload: request.operation == Operation::Reload,
            },
        );
        self.save()
    }

    pub(crate) fn entry(&self, ticket: &Token) -> io::Result<&JournalEntry> {
        self.data
            .entries
            .get(ticket)
            .ok_or_else(|| invalid("unknown journal ticket"))
    }

    pub(crate) fn ack_ticket(&self) -> Option<Token> {
        self.data.ack_ticket.clone()
    }

    pub(crate) fn prepare(&mut self, ticket: &Token, slot: PublishedSlot) -> io::Result<()> {
        self.entry_mut(ticket)?.slot = Some(slot);
        self.transition(ticket, IntentState::Sending, None)
    }

    pub(crate) fn not_sent(&mut self, ticket: &Token, error: &io::Error) -> io::Result<()> {
        self.entry_mut(ticket)?.not_sent_code = Some(error.kind().into());
        self.transition(ticket, IntentState::NotSent, Some(error.to_string()))
    }

    pub(crate) fn transition(
        &mut self,
        ticket: &Token,
        state: IntentState,
        reason: Option<String>,
    ) -> io::Result<()> {
        let entry = self.entry_mut(ticket)?;
        let valid = matches!(
            (entry.state, state),
            (
                IntentState::Waiting,
                IntentState::Sending | IntentState::NotSent
            ) | (
                IntentState::Sending,
                IntentState::NotSent | IntentState::Submitted | IntentState::Uncertain
            ) | (
                IntentState::Submitted | IntentState::Uncertain,
                IntentState::Done | IntentState::Expired
            )
        );
        if !valid {
            return Err(invalid("invalid intent transition"));
        }
        entry.state = state;
        entry.reason = reason;
        if state == IntentState::NotSent {
            entry.slot = None;
        }
        self.save()
    }

    pub(crate) fn record_acceptance(&mut self, ticket: &Token, receipt: Receipt) -> io::Result<()> {
        let entry = self.entry_mut(ticket)?;
        if entry.receipt.as_ref() == Some(&receipt) {
            return Ok(());
        }
        entry.receipt = Some(receipt);
        self.save()
    }

    pub(crate) fn record_send(&mut self, ticket: &Token, result: io::Result<()>) -> io::Result<()> {
        match result {
            Ok(()) => self.transition(ticket, IntentState::Submitted, None),
            Err(error) => {
                if crate::desktop::key_release_failed(&error) {
                    self.entry_mut(ticket)?.resources_released = Some(false);
                }
                self.transition(ticket, IntentState::Uncertain, Some(error.to_string()))
            }
        }
    }

    pub(crate) fn settle_dead_runtime(
        &mut self,
        retire: impl Fn(&PublishedSlot) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut changed = false;
        for entry in self.data.entries.values_mut() {
            if entry.state.in_flight() {
                entry.state = IntentState::Expired;
                entry.reason = Some("original client exited; execution outcome unknown".into());
                changed = true;
            }
            if let Some(slot) = &entry.slot {
                retire(slot)?;
                entry.slot = None;
                entry.cleanup_error = None;
                changed = true;
            }
        }
        if changed {
            self.save()?;
        }
        Ok(())
    }

    pub(crate) fn finish_reload(&mut self, ticket: &Token, runtime: Token) -> io::Result<()> {
        let entry = self.entry_mut(ticket)?;
        entry.receipt = None;
        entry.recovery_evidence = Some(RecoveryEvidence::RuntimeReplaced { runtime });
        self.transition(ticket, IntentState::Done, None)
    }

    pub(crate) fn finish(&mut self, ticket: &Token, receipt: Receipt) -> io::Result<()> {
        if receipt.report.is_some() {
            self.data.ack_ticket = Some(ticket.clone());
        }
        self.entry_mut(ticket)?.receipt = Some(receipt);
        self.transition(ticket, IntentState::Done, None)
    }

    pub(crate) fn record_cleanup(
        &mut self,
        ticket: &Token,
        error: Option<String>,
    ) -> io::Result<()> {
        let entry = self.entry_mut(ticket)?;
        if error.is_none() {
            entry.slot = None;
        }
        entry.cleanup_error = error;
        self.save()
    }

    fn entry_mut(&mut self, ticket: &Token) -> io::Result<&mut JournalEntry> {
        self.data
            .entries
            .get_mut(ticket)
            .ok_or_else(|| invalid("unknown journal ticket"))
    }

    fn save(&self) -> io::Result<()> {
        write_replacement(&self.path, |file| {
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, &self.data)?;
            writer.flush()
        })
    }
}

pub(crate) fn exclusive(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    cap: u64,
) -> io::Result<Option<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(invalid("metadata size limit"));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

/// A closed, synced sibling file is renamed over the old file in one operation.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_replacement(path, |file| file.write_all(bytes))
}

fn write_replacement(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("missing output parent"))?;
    let tmp = parent.join(format!(".live-{}.tmp", Token::random()?.as_str()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| replace_file(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(not(windows))]
use std::fs::rename as replace_file;

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let from = wide(from);
    let to = wide(to);
    // SAFETY: Both buffers are NUL-terminated paths valid for the duration of the call.
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
