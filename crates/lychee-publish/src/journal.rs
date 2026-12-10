use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::platform::{BackupComponentDigest, ProblemDetail, ReceiptConflict, valid_id};
use crate::{Operation, PublishError, Readback, Receipt, State};

const MAX_RECORD: u64 = 2 * 1024 * 1024;
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum SubmissionClaim {
    Marker(bool),
    WithEvidence(SubmissionEvidence),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SubmissionEvidence {
    Baseline(Vec<String>),
    #[serde(alias = "dd_share")]
    Resolved {
        baseline: Option<Vec<String>>,
        evidence: String,
    },
    BackupComponents(BTreeMap<String, BackupComponentDigest>),
}

#[derive(Debug)]
pub(crate) struct Journal {
    root: PathBuf,
}

impl Journal {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub(crate) fn try_lease(&self, id: &str) -> Result<Option<File>, PublishError> {
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.directory(id)?.join("active.lock"))
            .map_err(journal_io)?;
        match lease.try_lock() {
            Ok(()) => Ok(Some(lease)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(journal_io(error)),
        }
    }

    pub(crate) fn operation(&self, id: &str) -> Result<Option<Operation>, PublishError> {
        let record: Option<Operation> = self.read(id, "persisted")?;
        if let Some(record) = &record
            && (record.op_id != id || record.state != State::Persisted)
        {
            return Err(invalid_record());
        }
        Ok(record)
    }

    pub(crate) fn persist(&self, operation: &Operation) -> Result<bool, PublishError> {
        self.write(&operation.op_id, "persisted", operation)
    }

    pub(crate) fn claim_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<(), PublishError> {
        // Serialize only the local scan and marker installation. Older journals already
        // have these per-operation markers, including after an interrupted remote call.
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("delete.lock"))
            .map_err(journal_io)?;
        lease.lock().map_err(journal_io)?;
        for entry in fs::read_dir(&self.root).map_err(journal_io)? {
            let entry = entry.map_err(journal_io)?;
            if !entry.file_type().map_err(journal_io)?.is_dir() {
                continue;
            }
            let path = entry.path();
            if !path
                .join("delete-submitted.json")
                .try_exists()
                .map_err(journal_io)?
            {
                continue;
            }
            let other: Operation =
                Self::read_path(&path.join("persisted.json"))?.ok_or_else(invalid_record)?;
            if self.directory(&other.op_id)? != path || other.state != State::Persisted {
                return Err(invalid_record());
            }
            if other.platform == operation.platform
                && other.binding == operation.binding
                && other.target.resource == operation.target.resource
                && self.receipt(&other.op_id)?.ok_or_else(invalid_record)? == *receipt
                && self.read::<Readback>(&other.op_id, "delete-outcome")?
                    != Some(Readback::Rejected)
            {
                return Err(PublishError::Pending(format!(
                    "resource deletion is recorded by operation {}",
                    other.op_id
                )));
            }
        }
        if !self.mark(&operation.op_id, "delete-submitted")? {
            return Err(invalid_record());
        }
        Ok(())
    }

    pub(crate) fn mark(&self, id: &str, stage: &str) -> Result<bool, PublishError> {
        self.write(id, stage, &true)
    }

    pub(crate) fn marked(&self, id: &str, stage: &str) -> Result<bool, PublishError> {
        match self.read(id, stage)? {
            Some(true) => Ok(true),
            None => Ok(false),
            Some(false) => Err(invalid_record()),
        }
    }

    pub(crate) fn claim(
        &self,
        id: &str,
        evidence: Option<SubmissionEvidence>,
    ) -> Result<(), PublishError> {
        if let Some(
            SubmissionEvidence::Baseline(ids)
            | SubmissionEvidence::Resolved {
                baseline: Some(ids),
                ..
            },
        ) = &evidence
            && !ids.iter().all(|id| valid_id(id))
        {
            return Err(invalid_record());
        }
        let claim = evidence.map_or(SubmissionClaim::Marker(true), SubmissionClaim::WithEvidence);
        if !self.write(id, "submitted", &claim)? {
            return Err(invalid_record());
        }
        Ok(())
    }

    pub(crate) fn submission(&self, id: &str) -> Result<Option<SubmissionClaim>, PublishError> {
        match self.read(id, "submitted")? {
            Some(SubmissionClaim::Marker(false)) => Err(invalid_record()),
            claim => Ok(claim),
        }
    }

    pub(crate) fn remember_backup_rename_failure(
        &self,
        id: &str,
        groups_hash: &str,
    ) -> Result<(), PublishError> {
        if !self.write(id, "backup-rename-unconfirmed", &groups_hash)? {
            return Err(invalid_record());
        }
        Ok(())
    }

    pub(crate) fn remember_conflict(
        &self,
        id: &str,
        conflict: &ReceiptConflict,
    ) -> Result<(), PublishError> {
        if !self.write(id, "receipt-conflict", conflict)? {
            return Err(invalid_record());
        }
        Ok(())
    }

    pub(crate) fn remember_blackbox_logo(&self, id: &str, url: &str) -> Result<(), PublishError> {
        if self.write(id, "blackbox-logo", &url)?
            || self.read::<String>(id, "blackbox-logo")?.as_deref() == Some(url)
        {
            return Ok(());
        }
        Err(invalid_record())
    }

    pub(crate) fn remember_newbee_file(
        &self,
        id: &str,
        file: &crate::platforms::newbee::PluginFileEvidence,
    ) -> Result<(), PublishError> {
        if !self.write(id, "newbee-file", file)? {
            return Err(invalid_record());
        }
        Ok(())
    }

    pub(crate) fn remember(&self, id: &str, receipt: &Receipt) -> Result<(), PublishError> {
        if !valid_id(&receipt.remote_id) {
            return Err(PublishError::Protocol(
                "invalid remote receipt identity".into(),
            ));
        }
        if self.write(id, "receipt", receipt)? || self.receipt(id)?.as_ref() == Some(receipt) {
            return Ok(());
        }
        Err(invalid_record())
    }

    pub(crate) fn receipt(&self, id: &str) -> Result<Option<Receipt>, PublishError> {
        let receipt: Option<Receipt> = self.read(id, "receipt")?;
        if receipt
            .as_ref()
            .is_some_and(|receipt| !valid_id(&receipt.remote_id))
        {
            return Err(invalid_record());
        }
        Ok(receipt)
    }

    pub(crate) fn record_diagnostic(
        &self,
        id: &str,
        diagnostic: &ProblemDetail,
    ) -> Result<(), PublishError> {
        self.replace(id, "diagnostic", diagnostic)
    }

    pub(crate) fn clear_diagnostic(&self, id: &str) -> Result<(), PublishError> {
        let path = self.directory(id)?.join("diagnostic.json");
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(journal_io(error)),
        }
    }

    pub(crate) fn diagnostic(&self, id: &str) -> Result<Option<ProblemDetail>, PublishError> {
        self.read(id, "diagnostic")
    }

    pub(crate) fn settle(
        &self,
        id: &str,
        stage: &str,
        readback: &Readback,
    ) -> Result<(), PublishError> {
        if !matches!(readback, Readback::Pending) {
            if let Readback::Verified(receipt) = readback {
                self.remember(id, receipt)?;
            }
            self.write(id, stage, readback)?;
        }
        Ok(())
    }

    pub(crate) fn read<T: DeserializeOwned>(
        &self,
        id: &str,
        stage: &str,
    ) -> Result<Option<T>, PublishError> {
        let directory = self.directory(id)?;
        let path = directory.join(format!("{stage}.json"));
        Self::read_path(&path)
    }

    fn read_path<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, PublishError> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(journal_io(error)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1)
            .read_to_end(&mut bytes)
            .map_err(journal_io)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid_record());
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| invalid_record())
    }

    fn directory(&self, id: &str) -> Result<PathBuf, PublishError> {
        if !valid_id(id) {
            return Err(PublishError::Selection("invalid operation ID".into()));
        }
        // Hashing preserves case-sensitive operation identities on Windows.
        Ok(self
            .root
            .join(blake3::hash(id.as_bytes()).to_hex().as_str()))
    }

    fn replace<T: Serialize>(&self, id: &str, stage: &str, data: &T) -> Result<(), PublishError> {
        let directory = self.directory(id)?;
        let bytes = serde_json::to_vec(data).map_err(|_| invalid_record())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid_record());
        }
        fs::create_dir_all(&directory).map_err(journal_io)?;
        let (path, mut file) = stage_file(&directory).map_err(journal_io)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            replace_file(&path, &directory.join(format!("{stage}.json")))?;
            #[cfg(unix)]
            for parent in directory.ancestors().take(3) {
                File::open(parent)?.sync_all()?;
            }
            Ok(())
        })();
        let _ = fs::remove_file(path);
        result.map_err(journal_io)
    }

    fn write<T: Serialize>(&self, id: &str, stage: &str, data: &T) -> Result<bool, PublishError> {
        let directory = self.directory(id)?;
        let bytes = serde_json::to_vec(data).map_err(|_| invalid_record())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid_record());
        }
        fs::create_dir_all(&directory).map_err(journal_io)?;
        let (path, mut file) = stage_file(&directory).map_err(journal_io)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            // Atomic install makes the flushed record the winner across concurrent processes.
            match install(&path, &directory.join(format!("{stage}.json"))) {
                Ok(()) => {
                    #[cfg(unix)]
                    for parent in directory.ancestors().take(3) {
                        File::open(parent)?.sync_all()?;
                    }
                    Ok(true)
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
                Err(error) => Err(error),
            }
        })();
        let _ = fs::remove_file(path);
        result.map_err(journal_io)
    }
}

#[cfg(not(windows))]
fn install(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
fn install(from: &Path, to: &Path) -> io::Result<()> {
    move_file(
        from,
        to,
        windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
    )
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    move_file(from, to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
}

#[cfg(windows)]
pub(super) fn move_file(from: &Path, to: &Path, flags: u32) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(from);
    let to = wide(to);
    // SAFETY: Both buffers are NUL-terminated and live throughout the Win32 call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn stage_file(directory: &Path) -> io::Result<(PathBuf, File)> {
    loop {
        let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".stage-{}-{sequence}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn invalid_record() -> PublishError {
    PublishError::Protocol("invalid original publishing journal".into())
}

fn journal_io(error: io::Error) -> PublishError {
    PublishError::Journal(format!("publishing journal I/O failed ({})", error.kind()))
}
