//! Read-only diagnosis and targeted repair of managed disk state.

use crate::{
    delivery::{ConnectionLock, ManagedInstallation, SlotIntegrity, VERSION},
    invalid,
    journal::{IntentState, Journal, JournalEntry, read_json},
    memory::{MemoryReader, ScanEvidence, locate_mailbox},
    protocol::{
        AllowedKeyAction, CLOCK_CALIBRATION_WINDOW_MILLIS, Connection, Diagnostic, InputClock,
        SCHEMA, SLOT_COUNT, Token, WindowIdentity, observe_fresh_input,
    },
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Inventory {
    pub installations: Vec<PathBuf>,
    pub windows: Vec<WindowIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DoctorTarget {
    pub installation: PathBuf,
    pub window: Option<WindowIdentity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DoctorRequest {
    pub target: Option<DoctorTarget>,
    pub project_connection: Option<PathBuf>,
    pub fix: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Ok,
    Warn,
    Blocker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    None,
    AutoFixable,
    UserAction,
    EnvBlocker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Check {
    pub check: String,
    pub severity: Severity,
    pub owner: Owner,
    pub action_code: String,
    pub detail: String,
    pub suggested_command: Option<String>,
    pub user_instruction: Option<String>,
    pub window: Option<WindowIdentity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DoctorReport {
    pub inventory: Inventory,
    pub checks: Vec<Check>,
    pub addon_repaired: bool,
    pub repaired_slots: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repaired_slots_summary: Option<String>,
    pub retired_slots: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_slots_summary: Option<String>,
    pub zombie_lock_cleared: bool,
    pub user_action: Option<String>,
    pub windows: Vec<WindowReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowReport {
    pub target: WindowIdentity,
    pub locator: Option<ScanEvidence>,
    pub errors: Vec<Diagnostic>,
    pub events: Vec<Diagnostic>,
}

/// A process reader and the bounds of its pinned main image.
pub struct ProcessImage {
    pub memory: Box<dyn MemoryReader>,
    pub base: u64,
    pub size: u64,
}

/// Target enumeration and process evidence are injectable. Failure to verify a
/// process is distinct from positive evidence of its death.
pub trait Discovery {
    fn inventory(&self) -> io::Result<Inventory>;
    fn verify(&self, target: &WindowIdentity) -> io::Result<()>;
    fn process_alive(&self, target: &WindowIdentity) -> io::Result<bool>;
    fn image(&self, target: &WindowIdentity) -> io::Result<ProcessImage>;
    fn now_millis(&self) -> u64;
    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    /// Whether this discovery can observe running clients at all. A disk-only
    /// discovery skips window and mailbox checks instead of reporting them as
    /// blockers. `verify` failing with [`io::ErrorKind::Unsupported`] declares
    /// a disk-only discovery; override this to state it directly.
    fn probes_processes(&self) -> bool {
        let probe = WindowIdentity {
            installation: PathBuf::new(),
            executable: PathBuf::new(),
            pid: 0,
            creation_time: 0,
            hwnd: 0,
        };
        !matches!(self.verify(&probe), Err(error) if error.kind() == io::ErrorKind::Unsupported)
    }
}

struct Checks<'a> {
    out: &'a mut Vec<Check>,
    window: Option<&'a WindowIdentity>,
}

impl Checks<'_> {
    fn add(
        &mut self,
        check: &str,
        severity: Severity,
        owner: Owner,
        action: &str,
        detail: impl Into<String>,
    ) -> &mut Check {
        self.out.push(Check {
            check: check.into(),
            severity,
            owner,
            action_code: action.into(),
            detail: detail.into(),
            suggested_command: None,
            user_instruction: None,
            window: self.window.cloned(),
        });
        self.out.last_mut().expect("just pushed")
    }
    fn ok(&mut self, check: &str, detail: impl Into<String>) {
        self.add(check, Severity::Ok, Owner::None, "none", detail);
    }
    fn unavailable(&mut self, check: &str, detail: impl Into<String>) {
        self.add(
            check,
            Severity::Blocker,
            Owner::EnvBlocker,
            "observation_unavailable",
            detail,
        );
    }
    fn user(&mut self, check: &str, action: &str, detail: impl Into<String>, instruction: &str) {
        self.add(check, Severity::Blocker, Owner::UserAction, action, detail)
            .user_instruction = Some(instruction.into());
    }
    fn fixable(&mut self, check: &str, action: &str, detail: impl Into<String>, command: &str) {
        self.add(check, Severity::Warn, Owner::AutoFixable, action, detail)
            .suggested_command = Some(command.into());
    }
    fn skipped(&mut self, check: &str, detail: &str) {
        self.add(
            check,
            Severity::Ok,
            Owner::None,
            "skipped_disk_only",
            detail,
        );
    }
}

/// Display form of a path: Windows verbatim prefixes (`\\?\C:\`, `\\?\UNC\`)
/// are dropped so the text can be pasted into a shell or Explorer.
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

/// Re-run command for the selected installation. Double quotes work in both
/// PowerShell and cmd.exe; Windows paths cannot contain `"`.
fn fix_command(installation: &Path, probing: bool) -> String {
    let probe = if probing { " --probe-processes" } else { "" };
    format!(
        "lycheedev live doctor --fix --installation \"{}\"{probe}",
        display_path(installation)
    )
}

/// Compact slot list: `1..=3, 7 (4 slots)`. Input is ascending.
fn slot_ranges(slots: &[u16]) -> String {
    let mut parts = Vec::new();
    let mut rest = slots;
    while let Some((&start, tail)) = rest.split_first() {
        let run = tail
            .iter()
            .zip(1..)
            .take_while(|&(&slot, step)| u32::from(slot) == u32::from(start) + step)
            .count();
        let end = rest[run];
        parts.push(if run == 0 {
            start.to_string()
        } else {
            format!("{start}..={end}")
        });
        rest = &rest[run + 1..];
    }
    let unit = if slots.len() == 1 { "slot" } else { "slots" };
    format!("{} ({} {unit})", parts.join(", "), slots.len())
}

const DISK_ONLY: &str = "disk-only mode; pass --probe-processes to inspect running clients";

pub fn doctor(discovery: &dyn Discovery, request: &DoctorRequest) -> DoctorReport {
    let probing = discovery.probes_processes();
    let mut report = DoctorReport::default();
    let mut checks = Checks {
        out: &mut report.checks,
        window: None,
    };
    match discovery.inventory() {
        Ok(mut inventory) => {
            for path in &mut inventory.installations {
                *path = PathBuf::from(display_path(path));
            }
            report.inventory = inventory;
        }
        Err(error) => checks.unavailable("discovery", error.to_string()),
    }
    let Some(target) = &request.target else {
        if request.fix {
            report.user_action = Some("select_target".into());
            checks.user(
                "target",
                "select_target",
                "repair requires a selected installation",
                "Select an installation before running doctor --fix.",
            );
        }
        return report;
    };
    let target_installation = PathBuf::from(display_path(&target.installation));
    if !report
        .inventory
        .installations
        .iter()
        .any(|existing| same_path(existing, &target_installation))
    {
        report.inventory.installations.push(target_installation);
    }
    let matching: Vec<_> = match (&target.window, probing) {
        (_, false) => Vec::new(),
        (Some(window), true) => vec![window.clone()],
        (None, true) => report
            .inventory
            .windows
            .iter()
            .filter(|window| same_path(&window.installation, &target.installation))
            .cloned()
            .collect(),
    };
    let install = ManagedInstallation::new(&target.installation);
    // Repair first so the disk checks below describe the state actually left on disk.
    let verified = match &install {
        Ok(install) if request.fix => repair(install, discovery, probing, &mut report),
        _ => VerifiedDisk::default(),
    };
    let mut checks = Checks {
        out: &mut report.checks,
        window: None,
    };
    match &install {
        Ok(install) => inspect_disk(
            &mut checks,
            install,
            discovery,
            request,
            &fix_command(&target.installation, probing),
            probing,
            verified,
        ),
        Err(error) => {
            for name in ["addon", "slots", "connection_lock"] {
                checks.unavailable(name, error.to_string());
            }
        }
    }
    if !probing {
        checks.skipped("window", DISK_ONLY);
        for name in DYNAMIC_CHECKS {
            checks.skipped(name, "disk-only mode; requires a probed client");
        }
    } else if matching.is_empty() {
        checks.user(
            "window",
            "start_client",
            "no running window discovered",
            "Start this client and log in to check its mailbox.",
        );
        for name in DYNAMIC_CHECKS {
            checks.unavailable(name, "no window selected");
        }
    }
    if report.addon_repaired
        || !report.repaired_slots.is_empty()
        || !report.retired_slots.is_empty()
    {
        if !probing {
            checks
                .add(
                    "activation",
                    Severity::Warn,
                    Owner::UserAction,
                    "reload_if_running",
                    "managed files repaired on disk; running clients were not probed",
                )
                .user_instruction = Some(
                "If a client for this installation is already running, run /reload once in it. \
                 Clients started later load the repaired files automatically."
                    .into(),
            );
        } else if matching.is_empty() {
            checks.ok(
                "activation",
                "managed files repaired on disk; no running client found, so the next client start loads them",
            );
        } else {
            report.user_action = Some("manual_reload_required".into());
            checks.user(
                "activation",
                "manual_reload_required",
                "managed files repaired on disk",
                "In the selected client, run /reload once so it can load the new files.",
            );
        }
    }
    for window in &matching {
        report.windows.push(inspect_window(
            &mut report.checks,
            discovery,
            window,
            &target.installation,
        ));
    }
    if report.user_action.is_none() {
        report.user_action = report
            .checks
            .iter()
            .find(|check| check.severity == Severity::Blocker && check.owner == Owner::UserAction)
            .map(|check| check.action_code.clone());
    }
    report
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

#[derive(Default)]
struct VerifiedDisk {
    addon_current: bool,
    slots: Option<io::Result<SlotIntegrity>>,
}

fn inspect_disk(
    checks: &mut Checks<'_>,
    install: &ManagedInstallation,
    discovery: &dyn Discovery,
    request: &DoctorRequest,
    fix: &str,
    probing: bool,
    verified: VerifiedDisk,
) {
    let mut inspect_addon = || match install.unmanaged_addon() {
        Ok(Some(path)) => checks.user(
            "addon",
            "unmanaged_addon_conflict",
            format!("unmanaged addon at {}", display_path(&path)),
            "Move the existing Lychee Dev directory out of AddOns, then run doctor --fix.",
        ),
        Ok(None) => match if verified.addon_current {
            Ok(true)
        } else {
            install.addon_current()
        } {
            Ok(true) => checks.ok("addon", format!("embedded addon {VERSION} verified")),
            Ok(false) => checks.fixable(
                "addon",
                "addon_missing_or_outdated",
                "embedded addon absent or bytes differ",
                fix,
            ),
            Err(error) => checks.unavailable("addon", error.to_string()),
        },
        Err(error) => checks.unavailable("addon", error.to_string()),
    };
    let slots = match verified.slots {
        Some(slots) => {
            inspect_addon();
            slots
        }
        None => std::thread::scope(|scope| {
            let pool = scope.spawn(|| install.slots());
            inspect_addon();
            pool.join().expect("slot inspection worker stopped")
        }),
    };
    match slots {
        Ok(slots) => {
            if slots.damaged.is_empty() {
                checks.ok("slots", format!("{} slot templates verified", slots.valid));
            } else {
                checks.fixable(
                    "slots",
                    "slot_pool_damaged",
                    format!("damaged or missing slots: {}", slot_ranges(&slots.damaged)),
                    fix,
                );
            }
            if !slots.excess_managed.is_empty() {
                checks.fixable(
                    "slot_capacity",
                    "excess_managed_slots",
                    format!(
                        "managed slots outside the v2 pool: {}",
                        slot_ranges(&slots.excess_managed)
                    ),
                    fix,
                );
            }
            if !slots.occupied.is_empty() {
                checks.add(
                    "slot_payloads",
                    Severity::Warn,
                    Owner::None,
                    "slot_payloads_present",
                    format!(
                        "published envelopes in slots {}",
                        slot_ranges(&slots.occupied)
                    ),
                );
            }
        }
        Err(error) => checks.unavailable("slots", error.to_string()),
    }
    match install.connection_lock() {
        Ok(None) => checks.ok("connection_lock", "no retained connection"),
        Ok(Some(_)) if !probing => {
            checks.add(
                "connection_lock",
                Severity::Warn,
                Owner::None,
                "skipped_disk_only",
                "a connection is retained; disk-only mode cannot tell whether its client is \
                 running; pass --probe-processes to check it",
            );
        }
        Ok(Some(lock)) => match live_lock(discovery, install, &lock) {
            Ok(false) => checks.fixable(
                "connection_lock",
                "zombie_lock",
                "original process is gone",
                fix,
            ),
            Ok(true) => {
                if request
                    .project_connection
                    .as_ref()
                    .is_some_and(|path| same_path(path, &lock.project_connection))
                {
                    checks.ok("connection_lock", "original connection is active");
                } else {
                    checks
                        .add(
                            "connection_lock",
                            Severity::Blocker,
                            Owner::UserAction,
                            "active_foreign_owner",
                            "another project owns the active connection",
                        )
                        .user_instruction =
                        Some("Use the owning project to recover its connection.".into());
                }
            }
            Err(error) => checks.unavailable("connection_lock", error.to_string()),
        },
        Err(error) => checks.unavailable("connection_lock", error.to_string()),
    }
}

fn live_lock(
    discovery: &dyn Discovery,
    install: &ManagedInstallation,
    lock: &ConnectionLock,
) -> io::Result<bool> {
    let window = &lock.connection.window;
    if window.pid == 0
        || window.creation_time == 0
        || !same_path(
            install
                .addons()
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| invalid("installation path missing"))?,
            &window.installation,
        )
    {
        return Err(invalid("connection lock has unknown process identity"));
    }
    discovery.process_alive(window)
}

/// Release only the exact lock of a confirmed dead client with a settled journal.
pub fn release_dead_connection(
    discovery: &dyn Discovery,
    install: &ManagedInstallation,
    expected: &ConnectionLock,
) -> io::Result<()> {
    #[derive(Deserialize)]
    struct SavedJournal {
        connection: Connection,
        entries: std::collections::BTreeMap<Token, JournalEntry>,
    }
    let lease = install.lease()?;
    if lease.lock()?.as_ref() != Some(expected) {
        return Err(crate::pending("original connection lock changed"));
    }
    if live_lock(discovery, install, expected)? {
        return Err(crate::pending("original client process is still active"));
    }
    let directory = lychee_core::safe_output_path(
        &expected.project_connection,
        std::slice::from_ref(&expected.connection.window.installation),
    )
    .map_err(io::Error::other)?;
    let journal: SavedJournal = read_json(&directory.join("journal.json"), 128 * 1024 * 1024)?
        .ok_or_else(|| invalid("original connection journal is missing"))?;
    if journal.connection != expected.connection {
        return Err(invalid("journal connection identity mismatch"));
    }
    if journal.entries.values().any(|entry| {
        !matches!(
            entry.state,
            IntentState::NotSent | IntentState::Done | IntentState::Expired
        ) || entry.needs_cleanup()
            || entry.cleanup_error.is_some()
    }) {
        return Err(crate::pending(
            "original journal requires recovery or slot cleanup",
        ));
    }
    lease.remove_lock(expected)
}

const DYNAMIC_CHECKS: &[&str] = &[
    "memory_locator",
    "bootstrap",
    "protocol",
    "bindings",
    "input",
    "callback_errors",
    "callback_events",
];

fn inspect_window(
    out: &mut Vec<Check>,
    discovery: &dyn Discovery,
    window: &WindowIdentity,
    installation: &Path,
) -> WindowReport {
    use crate::protocol::Mailbox;
    let mut checks = Checks {
        out,
        window: Some(window),
    };
    let mut report = WindowReport {
        target: window.clone(),
        locator: None,
        errors: Vec::new(),
        events: Vec::new(),
    };
    let same_install = same_path(&window.installation, installation);
    match discovery.verify(window).and_then(|()| {
        if same_install {
            Ok(())
        } else {
            Err(invalid("window is from another installation"))
        }
    }) {
        Ok(()) => checks.ok("window", "PID, creation time and HWND verified"),
        Err(error) => checks.unavailable("window", error.to_string()),
    }
    let image = if same_install {
        discovery.image(window)
    } else {
        Err(invalid("window is from another installation"))
    };
    let found = match &image {
        Ok(image) => locate_mailbox(image.memory.as_ref(), image.base, image.size),
        Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
    };
    let mailbox = match found {
        Ok(found) => {
            if found.mailbox.is_some() {
                checks.ok("memory_locator", "unique validated mailbox root")
            } else {
                let code = if found.evidence.ambiguous() {
                    "ambiguous_mailbox_root"
                } else if !found.evidence.scan_complete {
                    "incomplete_memory_scan"
                } else {
                    "mailbox_root_unavailable"
                };
                checks.add(
                    "memory_locator",
                    Severity::Blocker,
                    Owner::EnvBlocker,
                    code,
                    "no unique complete mailbox proof",
                );
            }
            report.locator = Some(found.evidence);
            found.mailbox
        }
        Err(error) => {
            checks.unavailable("memory_locator", error.to_string());
            None
        }
    };
    let Some(mailbox) = mailbox else {
        for name in &DYNAMIC_CHECKS[1..] {
            checks.unavailable(name, "verified mailbox root unavailable");
        }
        return report;
    };
    match mailbox.bootstrap() {
        Ok(Some(boot)) if boot.phase == "ready" && boot.release == VERSION => {
            checks.ok("bootstrap", "addon startup ready")
        }
        Ok(Some(boot)) => checks.user(
            "bootstrap",
            "manual_reload_required",
            format!("{}: {}", boot.phase, boot.reason),
            "Run /reload once in this client after installing or repairing the addon.",
        ),
        Ok(None) => checks.user(
            "bootstrap",
            "manual_reload_required",
            "bootstrap unavailable",
            "Run /reload once to activate the addon.",
        ),
        Err(error) => checks.unavailable("bootstrap", error.to_string()),
    }
    match mailbox.state() {
        Ok(Some(state))
            if state.schema == SCHEMA && state.release == VERSION && state.slots == SLOT_COUNT =>
        {
            checks.ok(
                "protocol",
                format!("{} active at slot {}", state.schema, state.next_slot),
            );
            if state.reload_required {
                checks.user(
                    "runtime_cleanup",
                    "reload_required",
                    "previous probe failed in-game resource cleanup",
                    "Run live reload or /reload once before running another command.",
                );
            }
            if state.next_slot == SLOT_COUNT {
                checks.user(
                    "slot_pool_low",
                    "reload_required",
                    format!("last slot {SLOT_COUNT} is reserved for live reload"),
                    "Run live reload to reset the slot pool to slot 1.",
                );
            }
            if state.inventory != SLOT_COUNT || state.next_slot > SLOT_COUNT {
                checks.user(
                    "runtime_slots",
                    "restart_client_required",
                    format!(
                        "{} slots known to the client; next slot {}",
                        state.inventory, state.next_slot
                    ),
                    "Restart the selected client after repairing its slot pool.",
                );
            }
        }
        Ok(_) => checks.user(
            "protocol",
            "manual_reload_required",
            "runtime is missing or incompatible",
            "Run /reload once to load the installed v2 addon.",
        ),
        Err(error) => checks.unavailable("protocol", error.to_string()),
    }
    let mut clock = InputClock::new();
    let input = observe_fresh_input(
        &mailbox,
        &mut clock,
        || discovery.now_millis(),
        |duration| discovery.wait(duration),
        CLOCK_CALIBRATION_WINDOW_MILLIS,
    );
    match &input {
        Ok(Some((sample, _))) if sample.bindings.resolve(AllowedKeyAction::Wake).is_ok() => {
            checks.ok("bindings", "effective wake and reload bindings valid")
        }
        Ok(_) => checks.user(
            "bindings",
            "bindings_unavailable",
            "effective bindings unavailable",
            "Assign distinct Ctrl+Alt+function-key bindings to both Lychee Dev actions.",
        ),
        Err(error) => checks.unavailable("bindings", error.to_string()),
    }
    match input {
        Ok(Some((sample, _))) if sample.reason == "input_combat_lockdown" => checks.user(
            "input",
            "in_combat",
            "input blocked by combat",
            "Leave combat before sending input.",
        ),
        Ok(Some((sample, _))) if sample.slot_reload_required => checks.user(
            "input",
            "manual_reload_required",
            "client enabled managed slots",
            "Run /reload once to activate those slots.",
        ),
        Ok(Some((sample, true))) if !sample.input_blocked && sample.escape_limit == 0 => {
            if let Some(offset) = clock.calibrated_offset_millis() {
                checks.ok(
                    "input",
                    format!(
                        "fresh INPUT permits zero-Esc input (clock offset {offset:+}ms calibrated)"
                    ),
                )
            } else {
                checks.ok("input", "fresh INPUT permits zero-Esc input")
            }
        }
        Ok(Some((sample, fresh))) => {
            let detail = if !sample.reason.is_empty() {
                sample.reason
            } else if sample.escape_limit != 0 {
                format!("INPUT escapeLimit={} (expected 0)", sample.escape_limit)
            } else if sample.input_blocked {
                "INPUT blocked without a specific reason".to_owned()
            } else if !fresh {
                let host = discovery.now_millis();
                let delta = i128::from(host) - i128::from(sample.sample_millis);
                format!(
                    "INPUT stale (sampleMillis={}, hostMillis={}, delta={delta:+}ms; did not advance within {}ms)",
                    sample.sample_millis, host, CLOCK_CALIBRATION_WINDOW_MILLIS
                )
            } else {
                "INPUT not ready".to_owned()
            };
            checks.add(
                "input",
                Severity::Warn,
                Owner::EnvBlocker,
                "input_not_ready",
                detail,
            );
        }
        Ok(None) => checks.unavailable("input", "INPUT unavailable"),
        Err(error) => checks.unavailable("input", error.to_string()),
    }
    match mailbox.errors() {
        Ok(errors) => {
            if let Some(last) = errors.last() {
                checks.add(
                    "callback_errors",
                    Severity::Warn,
                    Owner::None,
                    "recent_callback_error",
                    last.reason.clone(),
                );
            } else {
                checks.ok("callback_errors", "no recorded callback errors");
            }
            report.errors = errors;
        }
        Err(error) => checks.unavailable("callback_errors", error.to_string()),
    }
    match mailbox.events() {
        Ok(events) => {
            checks.ok(
                "callback_events",
                format!("{} recent callbacks", events.len()),
            );
            report.events = events;
        }
        Err(error) => checks.unavailable("callback_events", error.to_string()),
    }
    report
}

/// Repair managed files; returns whether anything on disk changed.
fn repair(
    install: &ManagedInstallation,
    discovery: &dyn Discovery,
    probing: bool,
    report: &mut DoctorReport,
) -> VerifiedDisk {
    let mut verified = VerifiedDisk::default();
    let mut checks = Checks {
        out: &mut report.checks,
        window: None,
    };
    let outcome = (|| {
        if install.unmanaged_addon()?.is_some() {
            return Ok(());
        }
        report.addon_repaired = install.install_if_missing()?;
        let lease = install.lease()?;
        let mut preserve_slots = false;
        if let Some(lock) = lease.lock()? {
            if !probing {
                checks.add(
                    "repair",
                    Severity::Warn,
                    Owner::UserAction,
                    "lock_owner_unverified",
                    "a retained connection and its pending operations were preserved; \
                     disk-only mode cannot verify that its client is gone",
                )
                .user_instruction = Some(
                    "Rerun doctor --fix with --probe-processes so a dead connection can be cleared."
                        .into(),
                );
                preserve_slots = true;
            } else if live_lock(discovery, install, &lock)? {
                checks.add(
                    "repair",
                    Severity::Warn,
                    Owner::None,
                    "active_connection_preserved",
                    "active connection and its pending operations preserved",
                );
                preserve_slots = true;
            } else {
                let journal_path = lychee_core::safe_output_path(
                    &lock.project_connection,
                    std::slice::from_ref(&lock.connection.window.installation),
                )
                .map_err(io::Error::other)?;
                if journal_path.join("journal.json").try_exists()? {
                    Journal::open(&journal_path, &lock.connection, true)?
                        .settle_dead_runtime(|slot| lease.retire(slot))?;
                } else {
                    lease.retire_orphans(&lock.connection)?;
                }
                lease.remove_lock(&lock)?;
                report.zombie_lock_cleared = true;
                checks.ok("repair_lock", "confirmed dead connection lock removed");
            }
        }
        match lease.repair_addon() {
            Ok(repaired) => {
                report.addon_repaired |= repaired;
                verified.addon_current = !repaired;
            }
            Err(error) => checks.unavailable("repair_addon", error.to_string()),
        }
        if !preserve_slots {
            let before = match lease.repair_slots() {
                Ok(mut slots) => {
                    report.repaired_slots = std::mem::take(&mut slots.damaged);
                    Some(slots)
                }
                Err(error) => {
                    checks.unavailable("repair_slots", error.to_string());
                    None
                }
            };
            match lease.retire_excess_slots() {
                Ok(slots) => report.retired_slots = slots,
                Err(error) => checks.unavailable("retire_slots", error.to_string()),
            }
            verified.slots =
                before.map(|slots| install.verify_slots(slots, &report.repaired_slots));
        }
        let mut done = Vec::new();
        if report.addon_repaired {
            done.push(format!("reinstalled embedded addon {VERSION}"));
        }
        if !report.repaired_slots.is_empty() {
            let summary = slot_ranges(&report.repaired_slots);
            done.push(format!("rebuilt slots {summary}"));
            report.repaired_slots_summary = Some(summary);
        }
        if !report.retired_slots.is_empty() {
            let summary = slot_ranges(&report.retired_slots);
            done.push(format!("retired slots {summary}"));
            report.retired_slots_summary = Some(summary);
        }
        if !done.is_empty() {
            checks.ok("repair", done.join("; "));
        }
        Ok::<(), io::Error>(())
    })();
    if let Err(error) = outcome {
        checks.unavailable("repair", error.to_string());
    }
    verified
}

#[cfg(windows)]
mod windows {
    use super::{Discovery, Inventory, ProcessImage};
    use crate::{
        desktop::{
            InputDriver, WOW_EXECUTABLES, WindowsInputDriver, discover_windows, process_liveness,
            windows_uptime,
        },
        memory::WindowsProcessMemory,
        protocol::WindowIdentity,
    };
    use lychee_core::ChannelCatalog;
    use std::{collections::BTreeSet, io, path::PathBuf};

    /// Finds windows plus supported client directories under the supplied WoW roots.
    #[derive(Default)]
    pub struct WindowsDiscovery {
        pub roots: Vec<PathBuf>,
    }

    impl Discovery for WindowsDiscovery {
        fn inventory(&self) -> io::Result<Inventory> {
            let windows = discover_windows()?;
            let mut installations: BTreeSet<_> = windows
                .iter()
                .map(|window| window.installation.clone())
                .collect();
            let usual_roots = ["ProgramFiles(x86)", "ProgramFiles"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(|path| PathBuf::from(path).join("World of Warcraft"));
            for root in self.roots.iter().cloned().chain(usual_roots) {
                let candidates = std::iter::once(root.clone()).chain(
                    ChannelCatalog::ALL
                        .channels
                        .iter()
                        .map(|channel| root.join(channel.folder)),
                );
                for path in candidates {
                    if WOW_EXECUTABLES.iter().any(|name| path.join(name).is_file())
                        && let Ok(path) = path.canonicalize()
                    {
                        installations.insert(path);
                    }
                }
            }
            Ok(Inventory {
                installations: installations.into_iter().collect(),
                windows,
            })
        }
        fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
            WindowsInputDriver.verify(target)
        }
        fn process_alive(&self, target: &WindowIdentity) -> io::Result<bool> {
            process_liveness(target)
        }
        fn image(&self, target: &WindowIdentity) -> io::Result<ProcessImage> {
            let memory = WindowsProcessMemory::open(target)?;
            let (base, size) = memory.main_image()?;
            Ok(ProcessImage {
                memory: Box::new(memory),
                base,
                size,
            })
        }
        fn now_millis(&self) -> u64 {
            windows_uptime()
        }
        fn probes_processes(&self) -> bool {
            true
        }
    }
}

#[cfg(windows)]
pub use windows::WindowsDiscovery;

#[cfg(test)]
mod tests {
    use super::{display_path, fix_command, slot_ranges};
    use std::path::Path;

    #[test]
    fn slot_ranges_compress_runs_and_singletons() {
        assert_eq!(slot_ranges(&[7]), "7 (1 slot)");
        assert_eq!(
            slot_ranges(&(1..=128).collect::<Vec<_>>()),
            "1..=128 (128 slots)"
        );
        assert_eq!(
            slot_ranges(&[1, 2, 3, 7, 9, 10]),
            "1..=3, 7, 9..=10 (6 slots)"
        );
        assert_eq!(
            slot_ranges(&[u16::MAX - 1, u16::MAX]),
            "65534..=65535 (2 slots)"
        );
    }

    #[test]
    fn display_path_drops_only_verbatim_prefixes() {
        assert_eq!(
            display_path(Path::new(r"\\?\E:\Games\WoW")),
            r"E:\Games\WoW"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\server\share\WoW")),
            r"\\server\share\WoW"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\Volume{1}\WoW")),
            r"\\?\Volume{1}\WoW"
        );
        assert_eq!(display_path(Path::new(r"E:\WoW")), r"E:\WoW");
    }

    #[test]
    fn fix_command_targets_live_doctor() {
        assert_eq!(
            fix_command(Path::new(r"\\?\E:\World of Warcraft\_retail_"), false),
            r#"lycheedev live doctor --fix --installation "E:\World of Warcraft\_retail_""#
        );
    }
}
