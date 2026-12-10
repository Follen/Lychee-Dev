//! Embedded managed addon installation and atomic slot publication.

use crate::{
    invalid,
    journal::{PublishedSlot, atomic_write, exclusive, read_json},
    pending,
    protocol::{Connection, SCHEMA, SLOT_COUNT, SlotEnvelope, Token},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const ADDON: &str = "Lychee Dev";
const MARKER: &str = ".lycheedev-install.json";
const LOCK: &str = ".lychee-live.connection.json";
const GUARD: &str = ".lychee-live.guard";
const INERT: &[u8] = b"LycheeDevSlotEnvelope = nil\n";
const TOC: &[u8] = include_bytes!("slot.toc.in");
const LOADER: &[u8] = include_bytes!("slot.lua.in");
const READ_WORKERS: usize = 16;
const STAGING_WORKERS: usize = 48;
pub const EMBEDDED_DIGEST: &str = include_str!("addon.blake3");
include!(concat!(env!("OUT_DIR"), "/addon.rs"));

/// Filesystem ownership information retained independently of the project journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConnectionLock {
    pub connection: Connection,
    pub project_connection: PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SlotIntegrity {
    pub valid: u16,
    pub damaged: Vec<u16>,
    pub occupied: Vec<u16>,
    pub excess_managed: Vec<u16>,
}

impl SlotIntegrity {
    fn record(&mut self, index: u16, state: SlotState) {
        match state {
            SlotState::Inert => self.valid += 1,
            SlotState::Occupied => {
                self.valid += 1;
                self.occupied.push(index);
            }
            SlotState::Damaged => self.damaged.push(index),
        }
    }
}

/// Feed results to the caller in input order while later files are still being prepared.
fn ordered_io<T: Sync, R: Send, O>(
    items: &[T],
    limit: usize,
    prepare: impl Fn(&T) -> R + Sync,
    consume: impl FnOnce(&mut dyn Iterator<Item = R>) -> O,
) -> O {
    if items.len() < 2 {
        return consume(&mut items.iter().map(prepare));
    }
    std::thread::scope(|scope| {
        let prepare = &prepare;
        let workers = items.len().min(limit);
        let mut receivers = Vec::with_capacity(workers);
        for lane in 0..workers {
            let (sender, receiver) = std::sync::mpsc::channel();
            scope.spawn(move || {
                for item in items[lane..].iter().step_by(workers) {
                    if sender.send(prepare(item)).is_err() {
                        break;
                    }
                }
            });
            receivers.push(receiver);
        }
        consume(
            &mut receivers
                .iter()
                .cycle()
                .take(items.len())
                .map(|rx| rx.recv().expect("managed I/O worker stopped")),
        )
    })
}

#[derive(Debug)]
pub struct ManagedInstallation {
    addons: PathBuf,
}

impl ManagedInstallation {
    /// Resolve a selected client directory without crossing an Interface/AddOns link.
    pub fn new(installation: &Path) -> io::Result<Self> {
        let installation = installation.canonicalize()?;
        let interface = installation.join("Interface");
        check_directory(&interface)?;
        let addons = interface.join("AddOns");
        check_directory(&addons)?;
        Ok(Self { addons })
    }

    pub fn addons(&self) -> &Path {
        &self.addons
    }

    pub fn embedded_digest() -> String {
        let mut digest = blake3::Hasher::new();
        for &(name, bytes) in ADDON_FILES.iter().chain(
            [
                ("slot.toc.in", TOC),
                ("slot.lua.in", LOADER),
                ("Payload.lua", INERT),
            ]
            .iter(),
        ) {
            digest.update(&(name.len() as u64).to_le_bytes());
            digest.update(name.as_bytes());
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        digest.finalize().to_hex().to_string()
    }

    pub fn addon_current(&self) -> io::Result<bool> {
        let addon = self.addons.join(ADDON);
        if !check_directory(&addon)?
            || !same_file(&addon.join(MARKER), EMBEDDED_DIGEST.trim().as_bytes())?
        {
            return Ok(false);
        }
        let mut files = Vec::with_capacity(ADDON_FILES.len());
        let mut seen = 0;
        let tree = collect_addon_files(&addon, &addon, &mut files, &mut seen);
        ordered_io(
            &files,
            READ_WORKERS,
            |(path, bytes)| same_file(path, bytes),
            |results| {
                for matches in results {
                    if !matches? {
                        return Ok(false);
                    }
                }
                Ok(tree? && seen == ADDON_FILES.len() + 1)
            },
        )
    }

    pub(crate) fn unmanaged_addon(&self) -> io::Result<Option<PathBuf>> {
        let addon = self.addons.join(ADDON);
        Ok((check_directory(&addon)? && !is_managed(&addon, ADDON)?).then_some(addon))
    }

    pub fn slots(&self) -> io::Result<SlotIntegrity> {
        self.verify_slots(
            SlotIntegrity::default(),
            &(1..=SLOT_COUNT).collect::<Vec<_>>(),
        )
    }

    pub(crate) fn verify_slots(
        &self,
        mut result: SlotIntegrity,
        indices: &[u16],
    ) -> io::Result<SlotIntegrity> {
        result.excess_managed = self.excess_slots()?;
        ordered_io(
            indices,
            READ_WORKERS,
            |&index| self.slot_state(index),
            |states| {
                for (&index, state) in indices.iter().zip(states) {
                    result.record(index, state?);
                }
                Ok::<_, io::Error>(())
            },
        )?;
        result.occupied.sort_unstable();
        Ok(result)
    }

    pub fn connection_lock(&self) -> io::Result<Option<ConnectionLock>> {
        let addon = self.addons.join(ADDON);
        check_directory(&addon)?;
        let path = addon.join(LOCK);
        check_file(&path)?;
        read_json(&path, 32 * 1024)
    }

    pub(crate) fn install_if_missing(&self) -> io::Result<bool> {
        let addon = self.addons.join(ADDON);
        if addon.try_exists()? {
            return Ok(false);
        }
        fs::create_dir_all(&self.addons)?;
        check_directory(&self.addons)?;
        stage_first_install(&self.addons, &addon, |stage| {
            let digest = EMBEDDED_DIGEST.trim();
            if ManagedInstallation::embedded_digest() != digest {
                return Err(invalid("embedded addon digest mismatch"));
            }
            ordered_io(
                ADDON_FILES,
                STAGING_WORKERS,
                |&(name, bytes)| {
                    let target = stage.join(name);
                    fs::create_dir_all(target.parent().expect("embedded file parent"))?;
                    write_synced(&target, bytes)
                },
                |writes| writes.collect::<io::Result<()>>(),
            )?;
            write_synced(&stage.join(MARKER), digest.as_bytes())
        })
    }

    pub(crate) fn lease(&self) -> io::Result<InstallationLease<'_>> {
        let addon = self.addons.join(ADDON);
        check_directory(&addon)?;
        if !is_managed(&addon, ADDON)? {
            return Err(unmanaged_directory(&addon));
        }
        let guard_path = addon.join(GUARD);
        check_file(&guard_path)?;
        let guard = exclusive(&guard_path)?;
        Ok(InstallationLease {
            install: self,
            _guard: guard,
        })
    }

    fn excess_slots(&self) -> io::Result<Vec<u16>> {
        let entries = match fs::read_dir(&self.addons) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut excess = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(index) = name
                .to_str()
                .and_then(|name| name.strip_prefix("Lychee Dev Slot "))
                .and_then(|digits| digits.parse::<u16>().ok())
                .filter(|&index| index > SLOT_COUNT)
            else {
                continue;
            };
            let canonical_name = slot_name(index);
            if name != canonical_name.as_str() || !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            check_directory(&path)?;
            let toc = read_bounded(&path.join(format!("{canonical_name}.toc")), 4096)?;
            let loader = read_bounded(&path.join("Loader.lua"), 4096)?;
            if toc.is_some_and(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .any(|line| line == format!("## X-Lychee-Slot: {index}"))
            }) && loader.as_deref() == Some(slot_loader(index)?.as_bytes())
            {
                excess.push(index);
            }
        }
        excess.sort_unstable();
        Ok(excess)
    }

    fn slot_root(&self, index: u16) -> PathBuf {
        self.addons.join(slot_name(index))
    }

    fn slot_state(&self, index: u16) -> io::Result<SlotState> {
        let root = self.slot_root(index);
        if !check_directory(&root)? {
            return Ok(SlotState::Damaged);
        }
        let toc = slot_toc(index)?;
        if !same_file(
            &root.join(format!("{}.toc", slot_name(index))),
            toc.as_bytes(),
        )? || !same_file(&root.join("Loader.lua"), slot_loader(index)?.as_bytes())?
        {
            return Ok(SlotState::Damaged);
        }
        let mut n = 0;
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|s| s.starts_with(".live-") && s.ends_with(".tmp"))
            {
                continue;
            }
            n += 1;
        }
        if n != 3 {
            return Ok(SlotState::Damaged);
        }
        let Some(bytes) = read_bounded(
            &root.join("Payload.lua"),
            4 * crate::protocol::MAX_CODE + 4096,
        )?
        else {
            return Ok(SlotState::Damaged);
        };
        if bytes == INERT {
            Ok(SlotState::Inert)
        } else if bytes
            .starts_with(b"LycheeDevSlotEnvelope = {schema=\"Lycheedev mailbox protocol v2\",")
        {
            Ok(SlotState::Occupied)
        } else {
            Ok(SlotState::Damaged)
        }
    }
}

#[derive(PartialEq, Eq)]
enum SlotState {
    Inert,
    Occupied,
    Damaged,
}

pub(crate) struct InstallationLease<'a> {
    install: &'a ManagedInstallation,
    _guard: File,
}

impl InstallationLease<'_> {
    pub(crate) fn lock(&self) -> io::Result<Option<ConnectionLock>> {
        self.install.connection_lock()
    }

    pub(crate) fn claim(&self, requested: &ConnectionLock) -> io::Result<bool> {
        if let Some(lock) = self.lock()? {
            return if &lock == requested {
                Ok(false)
            } else {
                Err(pending("installation already owns a connection"))
            };
        }
        atomic_write(
            &self.install.addons.join(ADDON).join(LOCK),
            &serde_json::to_vec(requested)?,
        )?;
        Ok(true)
    }

    pub(crate) fn remove_lock(&self, expected: &ConnectionLock) -> io::Result<()> {
        if self.lock()?.as_ref() != Some(expected) {
            return Err(pending("connection lock changed"));
        }
        fs::remove_file(self.install.addons.join(ADDON).join(LOCK))
    }

    pub(crate) fn repair_addon(&self) -> io::Result<bool> {
        if self.install.addon_current()? {
            return Ok(false);
        }
        let digest = EMBEDDED_DIGEST.trim();
        if ManagedInstallation::embedded_digest() != digest {
            return Err(invalid("embedded addon digest mismatch"));
        }
        // The leased guard must keep the same filesystem identity throughout repair.
        let addon = self.install.addons.join(ADDON);
        prune_addon(&addon, &addon)?;
        ordered_io(
            ADDON_FILES,
            READ_WORKERS,
            |&(name, bytes)| {
                let path = addon.join(name);
                let matches = same_file(&path, bytes)?;
                Ok::<_, io::Error>((path, bytes, matches))
            },
            |files| {
                for file in files {
                    let (target, bytes, matches) = file?;
                    if !matches {
                        fs::create_dir_all(target.parent().expect("embedded file parent"))?;
                        atomic_write(&target, bytes)?;
                    }
                }
                Ok::<_, io::Error>(())
            },
        )?;
        atomic_write(&addon.join(MARKER), digest.as_bytes())?;
        Ok(true)
    }

    pub(crate) fn repair_slots(&self) -> io::Result<SlotIntegrity> {
        let indices: Vec<_> = (1..=SLOT_COUNT).collect();
        let stage_root = std::sync::OnceLock::new();
        let outcome = ordered_io(
            &indices,
            STAGING_WORKERS,
            |&index| {
                let state = self.install.slot_state(index)?;
                let stage = if state == SlotState::Damaged {
                    let root = stage_root
                        .get_or_init(|| SlotStageRoot::open(&self.install.addons))
                        .as_ref()
                        .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
                    Some(StagedSlot::new(&root.path, &self.install.addons, index))
                } else {
                    None
                };
                Ok::<_, io::Error>((state, stage))
            },
            |prepared| {
                // Publish in order: a conflict at slot N must leave all later slots untouched.
                let mut result = SlotIntegrity::default();
                for (&index, ready) in indices.iter().zip(prepared) {
                    let (state, stage) = ready?;
                    if let Some(stage) = stage {
                        self.replace_directory(&slot_name(index), stage)?;
                    } else {
                        // A crash after publication leaves a healthy slot and its old backup.
                        let name = slot_name(index);
                        let backup = self.install.addons.join(format!(".lychee-live-old-{name}"));
                        if check_directory(&backup)? {
                            if !is_managed(&backup, &name)? {
                                return Err(unmanaged_directory(&backup));
                            }
                            fs::remove_dir_all(backup)?;
                        }
                    }
                    result.record(index, state);
                }
                Ok(result)
            },
        );
        drop(stage_root);
        outcome
    }

    pub(crate) fn retire_excess_slots(&self) -> io::Result<Vec<u16>> {
        let excess = self.install.excess_slots()?;
        for &index in &excess {
            let path = self.install.slot_root(index);
            check_directory(&path)?;
            fs::remove_dir_all(path)?;
        }
        Ok(excess)
    }

    pub(crate) fn require_inert_slot(&self, index: u16) -> io::Result<()> {
        if self.install.slot_state(index)? != SlotState::Inert {
            return Err(pending("selected slot is occupied or damaged"));
        }
        Ok(())
    }

    pub(crate) fn retire_orphans(&self, connection: &Connection) -> io::Result<()> {
        for index in self.install.slots()?.occupied {
            let path = self.install.slot_root(index).join("Payload.lua");
            let prefix = crate::protocol::slot_owner_prefix(connection, index);
            if let Some(bytes) = read_bounded(&path, 4 * crate::protocol::MAX_CODE + 4096)?
                && bytes.starts_with(prefix.as_bytes())
            {
                atomic_write(&path, INERT)?;
            }
        }
        Ok(())
    }

    pub(crate) fn publish(&self, envelope: &SlotEnvelope, bytes: &[u8]) -> io::Result<()> {
        atomic_write(
            &self.install.slot_root(envelope.index).join("Payload.lua"),
            bytes,
        )
    }

    pub(crate) fn retire(&self, slot: &PublishedSlot) -> io::Result<()> {
        if !(1..=SLOT_COUNT).contains(&slot.index) {
            return Err(invalid("invalid journal slot"));
        }
        let root = self.install.slot_root(slot.index);
        check_directory(&root)?;
        let path = root.join("Payload.lua");
        if let Some(bytes) = read_bounded(&path, 4 * crate::protocol::MAX_CODE + 4096)?
            && blake3::hash(&bytes).to_hex().as_str() == slot.digest
        {
            atomic_write(&path, INERT)?;
        }
        Ok(())
    }

    fn replace_directory(&self, name: &str, mut stage: io::Result<StagedSlot>) -> io::Result<()> {
        let root = &self.install.addons;
        let destination = root.join(name);
        let backup = root.join(format!(".lychee-live-old-{name}"));
        // No backup was present under the lease. A no-replace rename can publish a
        // fresh slot without opening the destination. Existing slots take the guarded path.
        if let Ok(stage) = &mut stage
            && stage.no_backup
            && rename_new_directory(&stage.path, &destination).is_ok()
        {
            stage.published = true;
            return Ok(());
        }
        let mut backed_up = check_directory(&destination)?;
        let backup_exists = check_directory(&backup)?;
        if backed_up && !is_managed(&destination, name)? {
            return Err(unmanaged_directory(&destination));
        }
        // Restore a complete old directory if the process stopped between renames.
        if backup_exists {
            if !is_managed(&backup, name)? {
                return Err(unmanaged_directory(&backup));
            }
            if backed_up {
                fs::remove_dir_all(&backup)?;
            } else {
                rename_new_directory(&backup, &destination)?;
                backed_up = true;
            }
        }
        let mut stage = stage?;
        if backed_up {
            rename_new_directory(&destination, &backup)?;
        }
        if let Err(error) = rename_new_directory(&stage.path, &destination) {
            if backed_up {
                rename_new_directory(&backup, &destination)?;
            }
            return Err(error);
        }
        stage.published = true;
        if backed_up {
            fs::remove_dir_all(&backup)?;
        }
        Ok(())
    }
}

const STAGE_CONTAINER: &str = ".lychee-live-stage";
const STAGE_MARKER: &str = ".lychee-live-stage-marker";
const STAGE_MARKER_VALUE: &[u8] = b"lychee-live-stage-v1\n";

struct SlotStageRoot {
    path: PathBuf,
}

impl SlotStageRoot {
    fn open(addons: &Path) -> io::Result<Self> {
        let preferred = addons.join(STAGE_CONTAINER);
        let path = match check_directory(&preferred) {
            Ok(true) => {
                if read_bounded(&preferred.join(STAGE_MARKER), 64)?.as_deref()
                    == Some(STAGE_MARKER_VALUE)
                {
                    fs::remove_dir_all(&preferred)?;
                    fs::create_dir(&preferred)?;
                    preferred
                } else {
                    // Never touch an unrelated directory at the preferred staging name.
                    let fallback =
                        addons.join(format!("{STAGE_CONTAINER}-{}", Token::random()?.as_str()));
                    fs::create_dir(&fallback)?;
                    fallback
                }
            }
            Ok(false) => {
                fs::create_dir(&preferred)?;
                preferred
            }
            Err(_) => {
                let fallback =
                    addons.join(format!("{STAGE_CONTAINER}-{}", Token::random()?.as_str()));
                fs::create_dir(&fallback)?;
                fallback
            }
        };
        write_synced(&path.join(STAGE_MARKER), STAGE_MARKER_VALUE)?;
        Ok(Self { path })
    }
}

impl Drop for SlotStageRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct StagedSlot {
    path: PathBuf,
    no_backup: bool,
    published: bool,
}

impl StagedSlot {
    fn new(stage_root: &Path, addons: &Path, index: u16) -> io::Result<Self> {
        let path = stage_root.join(format!("slot-{index}-{}", Token::random()?.as_str()));
        fs::create_dir(&path)?;
        let stage = Self {
            path,
            no_backup: matches!(
                fs::symlink_metadata(addons.join(format!(".lychee-live-old-{}", slot_name(index)))),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            ),
            published: false,
        };
        write_synced(
            &stage.path.join(format!("{}.toc", slot_name(index))),
            slot_toc(index)?.as_bytes(),
        )?;
        write_synced(
            &stage.path.join("Loader.lua"),
            slot_loader(index)?.as_bytes(),
        )?;
        write_synced(&stage.path.join("Payload.lua"), INERT)?;
        Ok(stage)
    }
}

impl Drop for StagedSlot {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn stage_first_install(
    parent: &Path,
    target: &Path,
    populate: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<bool> {
    let stage = parent.join(format!(".lychee-live-next-{}", Token::random()?.as_str()));
    fs::create_dir(&stage)?;
    let result = populate(&stage).and_then(|()| match rename_new_directory(&stage, target) {
        Ok(()) => Ok(true),
        Err(_) if target.try_exists()? => Ok(false), // Another installer won. Lease validates ownership.
        Err(error) => Err(error),
    });
    if !matches!(result, Ok(true)) {
        fs::remove_dir_all(&stage)?;
    }
    result
}

#[cfg(windows)]
fn rename_new_directory(stage: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let from = wide(stage);
    let to = wide(target);
    // SAFETY: both paths are NUL-terminated and live through the call.
    // MoveFileW fails even if a concurrently created destination is empty.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
fn rename_new_directory(stage: &Path, target: &Path) -> io::Result<()> {
    use std::{
        ffi::{CString, c_char, c_int},
        os::unix::ffi::OsStrExt,
    };
    let from = CString::new(stage.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        fn renameat2(
            dir1: c_int,
            from: *const c_char,
            dir2: c_int,
            to: *const c_char,
            flags: u32,
        ) -> c_int;
    }
    #[cfg(target_vendor = "apple")]
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: u32) -> c_int;
    }
    // SAFETY: both C strings live through the call. Use RENAME_NOREPLACE (Linux)
    // or RENAME_EXCL (Darwin) so even an empty foreign directory is preserved.
    let result = unsafe {
        #[cfg(target_os = "linux")]
        {
            renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1)
        }
        #[cfg(target_vendor = "apple")]
        {
            renamex_np(from.as_ptr(), to.as_ptr(), 4)
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_vendor = "apple")))]
fn rename_new_directory(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn metadata_name(name: &str, expected: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case(expected)
    } else {
        name == expected
    }
}

fn unmanaged_directory(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("unmanaged addon directory {}", path.display()),
    )
}

fn slot_name(index: u16) -> String {
    format!("Lychee Dev Slot {index:02}")
}

fn slot_toc(index: u16) -> io::Result<String> {
    Ok(std::str::from_utf8(TOC)
        .map_err(io::Error::other)?
        .replace("@INDEX@", &index.to_string())
        .replace("@VERSION@", VERSION)
        .replace("@SCHEMA@", SCHEMA))
}
fn slot_loader(index: u16) -> io::Result<String> {
    Ok(std::str::from_utf8(LOADER)
        .map_err(io::Error::other)?
        .replace("@INDEX@", &index.to_string()))
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn check_kind_meta(path: &Path, directory: bool) -> io::Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("managed path crosses a reparse point"));
        }
    }
    if (directory && meta.is_dir()) || (!directory && meta.is_file()) {
        Ok(Some(meta))
    } else {
        Err(invalid("unexpected managed filesystem object"))
    }
}

fn check_directory(path: &Path) -> io::Result<bool> {
    Ok(check_kind_meta(path, true)?.is_some())
}
fn check_file(path: &Path) -> io::Result<bool> {
    Ok(check_kind_meta(path, false)?.is_some())
}

fn read_bounded(path: &Path, max: usize) -> io::Result<Option<Vec<u8>>> {
    let Some(meta) = check_kind_meta(path, false)? else {
        return Ok(None);
    };
    if meta.len() > max as u64 {
        return Ok(None);
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(max));
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= max).then_some(bytes))
}

fn same_file(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let Some(meta) = check_kind_meta(path, false)? else {
        return Ok(false);
    };
    if meta.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let mut actual = Vec::with_capacity(bytes.len());
    file.take(bytes.len() as u64 + 1).read_to_end(&mut actual)?;
    Ok(actual.as_slice() == bytes)
}

fn addon_directory(name: &str) -> bool {
    ADDON_FILES.iter().any(|(file, _)| {
        file.strip_prefix(name)
            .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

/// Remove obsolete payload entries while leaving the lease and connection record in place.
fn prune_addon(root: &Path, directory: &Path) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(root).expect("entry inside addon root");
        let name = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if entry.file_type()?.is_dir() {
            check_directory(&path)?;
            if addon_directory(&name) {
                prune_addon(root, &path)?;
            } else {
                fs::remove_dir_all(path)?;
            }
        } else if ![LOCK, GUARD, MARKER]
            .iter()
            .any(|expected| metadata_name(&name, expected))
            && ADDON_FILES
                .binary_search_by_key(&name.as_str(), |(file, _)| file)
                .is_err()
        {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn collect_addon_files(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(PathBuf, &'static [u8])>,
    seen: &mut usize,
) -> io::Result<bool> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = path
            .strip_prefix(root)
            .expect("addon entry must be inside its root")
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        if entry.file_type()?.is_dir() {
            check_directory(&path)?;
            if !addon_directory(&name) || !collect_addon_files(root, &path, files, seen)? {
                return Ok(false);
            }
        } else {
            if metadata_name(&name, LOCK) || metadata_name(&name, GUARD) {
                check_file(&path)?;
                continue;
            }
            *seen += 1;
            if !metadata_name(&name, MARKER) {
                let Ok(index) = ADDON_FILES.binary_search_by_key(&name.as_str(), |(file, _)| file)
                else {
                    return Ok(false);
                };
                files.push((path, ADDON_FILES[index].1));
            }
        }
    }
    Ok(true)
}

fn is_managed(directory: &Path, name: &str) -> io::Result<bool> {
    if name == ADDON {
        return Ok(read_bounded(&directory.join(MARKER), 64)?
            .is_some_and(|bytes| bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit)));
    }
    let Some(index) = name
        .strip_prefix("Lychee Dev Slot ")
        .and_then(|s| s.parse::<u16>().ok())
    else {
        return Ok(false);
    };
    let toc = read_bounded(&directory.join(format!("{name}.toc")), 4096)?;
    let marker = format!("## X-Lychee-Slot: {index}");
    Ok(toc.is_some_and(|bytes| {
        String::from_utf8_lossy(&bytes)
            .lines()
            .any(|line| line == marker)
    }) || same_file(
        &directory.join("Loader.lua"),
        slot_loader(index)?.as_bytes(),
    )?)
}

#[cfg(test)]
mod tests {
    use super::{EMBEDDED_DIGEST, ManagedInstallation};

    #[test]
    fn marker_must_identify_a_managed_installation() {
        use super::*;
        let tmp = tempfile::tempdir().unwrap();
        let install = ManagedInstallation::new(tmp.path()).unwrap();
        let addon = install.addons().join(ADDON);
        fs::create_dir_all(&addon).unwrap();
        for marker in [b"".as_slice(), b"manual", &[b'z'; 64], &[b'0'; 65]] {
            fs::write(addon.join(MARKER), marker).unwrap();
            assert_eq!(install.unmanaged_addon().unwrap(), Some(addon.clone()));
            assert!(install.lease().is_err());
            assert!(!addon.join(GUARD).exists());
        }
        fs::write(
            addon.join(MARKER),
            blake3::hash(b"previous release").to_hex().as_bytes(),
        )
        .unwrap();
        assert!(install.lease().is_ok());
    }

    #[test]
    fn repair_collects_a_backup_left_after_publication() {
        use super::*;
        let tmp = tempfile::tempdir().unwrap();
        let install = ManagedInstallation::new(tmp.path()).unwrap();
        install.install_if_missing().unwrap();
        let lease = install.lease().unwrap();
        lease.repair_slots().unwrap();
        let backup = install
            .addons()
            .join(format!(".lychee-live-old-{}", slot_name(1)));
        fs::create_dir(&backup).unwrap();
        fs::copy(
            install.slot_root(1).join("Loader.lua"),
            backup.join("Loader.lua"),
        )
        .unwrap();
        lease.repair_slots().unwrap();
        assert!(!backup.exists());
    }

    #[test]
    fn repair_requires_evidence_for_the_specific_slot() {
        use super::*;
        let tmp = tempfile::tempdir().unwrap();
        let install = ManagedInstallation::new(tmp.path()).unwrap();
        install.install_if_missing().unwrap();
        let foreign = install.slot_root(1);
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("Loader.lua"), slot_loader(2).unwrap()).unwrap();
        fs::write(foreign.join("notes"), b"manual").unwrap();
        let result = install.lease().unwrap().repair_slots();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(foreign.join("notes")).unwrap(), b"manual");
    }

    #[test]
    fn compiled_in_payload_digest_matches_addon_and_templates() {
        assert_eq!(
            ManagedInstallation::embedded_digest(),
            EMBEDDED_DIGEST.trim()
        );
    }

    #[test]
    fn interrupted_first_install_and_concurrent_destination_are_safe() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(ADDON);
        stage_first_install(dir.path(), &target, |stage| {
            write_synced(&stage.join("partial.lua"), b"partial")?;
            assert!(!target.exists());
            Err(io::Error::other("injected interruption"))
        })
        .unwrap_err();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(
            !stage_first_install(dir.path(), &target, |stage| {
                write_synced(&stage.join(MARKER), b"ready")?;
                fs::create_dir(&target)
            })
            .unwrap()
        );
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn slot_conflict_publishes_only_the_earlier_slots() {
        use super::*;
        let tmp = tempfile::tempdir().unwrap();
        let install = ManagedInstallation::new(tmp.path()).unwrap();
        install.install_if_missing().unwrap();
        let conflict = install.slot_root(3);
        fs::create_dir(&conflict).unwrap();
        fs::write(conflict.join("user.lua"), b"owned by user").unwrap();
        let error = install.lease().unwrap().repair_slots().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        let slots = install.slots().unwrap();
        assert_eq!(slots.valid, 2);
        assert_eq!(slots.damaged, (3..=SLOT_COUNT).collect::<Vec<_>>());
        assert_eq!(
            fs::read(conflict.join("user.lua")).unwrap(),
            b"owned by user"
        );
        assert_eq!(fs::read_dir(install.addons()).unwrap().count(), 4);
    }

    #[test]
    fn repair_preserves_connection_and_exclusive_guard_in_addon() {
        use super::*;
        use crate::protocol::WindowIdentity;

        let tmp = tempfile::tempdir().unwrap();
        let install = ManagedInstallation::new(tmp.path()).unwrap();
        let addon = install.addons().join(ADDON);
        assert_eq!(install.connection_lock().unwrap(), None);
        assert!(!addon.exists());
        assert!(install.install_if_missing().unwrap());
        assert!(install.addon_current().unwrap());
        let lease = install.lease().unwrap();
        let lock = ConnectionLock {
            connection: Connection {
                window: WindowIdentity {
                    installation: tmp.path().to_owned(),
                    executable: tmp.path().join("Wow.exe"),
                    pid: 42,
                    creation_time: 123,
                    hwnd: 1234,
                },
                runtime: Token::random().unwrap(),
                owner: Token::random().unwrap(),
                fence: 1,
                guid: "Player-1".into(),
                build: "12345".into(),
            },
            project_connection: tmp.path().join("project"),
        };
        assert!(lease.claim(&lock).unwrap());
        assert!(addon.join(LOCK).is_file() && addon.join(GUARD).is_file());
        assert!(install.addon_current().unwrap());
        #[cfg(windows)]
        for file in [LOCK, GUARD, MARKER] {
            fs::rename(addon.join(file), addon.join(file.to_ascii_uppercase())).unwrap();
        }
        assert!(install.addon_current().unwrap());
        for extra in ["unexpected.lua", "Core/.lychee-live.guard"] {
            fs::write(addon.join(extra), b"unexpected").unwrap();
            assert!(!install.addon_current().unwrap());
            assert!(lease.repair_addon().unwrap());
            assert!(!addon.join(extra).exists());
            assert_eq!(install.connection_lock().unwrap().as_ref(), Some(&lock));
            assert!(install.lease().is_err(), "guard changed during repair");
        }
        assert!(install.addon_current().unwrap());
        assert!(fs::read_dir(install.addons()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".lychee-live.")
        }));
        drop(lease);
        install.lease().unwrap().remove_lock(&lock).unwrap();
        assert_eq!(install.connection_lock().unwrap(), None);
    }
}
