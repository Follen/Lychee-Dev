//! Read-only diagnosis and targeted repair of managed disk state.

use crate::{
    delivery::{ConnectionLock, ManagedInstallation, VERSION},
    invalid,
    journal::owned_slots,
    memory::{MemoryReader, ScanEvidence, locate_mailbox},
    protocol::{AllowedKeyAction, Diagnostic, SCHEMA, SLOT_COUNT, WindowIdentity},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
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
    pub retired_slots: Vec<u16>,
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
    fn fixable(
        &mut self,
        check: &str,
        action: &str,
        detail: impl Into<String>,
        installation: &Path,
    ) {
        let path = installation.to_string_lossy().replace('\'', "''");
        self.add(check, Severity::Warn, Owner::AutoFixable, action, detail)
            .suggested_command = Some(format!("lycheedev doctor --fix --game-root '{path}'"));
    }
}

pub fn doctor(discovery: &dyn Discovery, request: &DoctorRequest) -> DoctorReport {
    let mut report = DoctorReport::default();
    let mut checks = Checks {
        out: &mut report.checks,
        window: None,
    };
    match discovery.inventory() {
        Ok(inventory) => report.inventory = inventory,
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
    let install = ManagedInstallation::new(&target.installation);
    if let Ok(install) = &install {
        inspect_disk(
            &mut checks,
            install,
            discovery,
            request,
            &target.installation,
        );
    } else if let Err(error) = &install {
        for name in ["addon", "slots", "connection_lock"] {
            checks.unavailable(name, error.to_string());
        }
    }
    let matching: Vec<_> = match &target.window {
        Some(window) => vec![window.clone()],
        None => report
            .inventory
            .windows
            .iter()
            .filter(|window| same_path(&window.installation, &target.installation))
            .cloned()
            .collect(),
    };
    if matching.is_empty() {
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
    for window in &matching {
        report.windows.push(inspect_window(
            &mut report.checks,
            discovery,
            window,
            &target.installation,
        ));
    }
    if request.fix
        && let Ok(install) = &install
    {
        repair(install, discovery, &mut report);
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

fn inspect_disk(
    checks: &mut Checks<'_>,
    install: &ManagedInstallation,
    discovery: &dyn Discovery,
    request: &DoctorRequest,
    target: &Path,
) {
    match install.unmanaged_addon() {
        Ok(Some(path)) => checks.user(
            "addon",
            "unmanaged_addon_conflict",
            format!("unmanaged addon at {}", path.display()),
            "Move the existing Lychee Dev directory out of AddOns, then run doctor --fix.",
        ),
        Ok(None) => match install.addon_current() {
            Ok(true) => checks.ok("addon", format!("embedded addon {VERSION} verified")),
            Ok(false) => checks.fixable(
                "addon",
                "addon_missing_or_outdated",
                "embedded addon absent or bytes differ",
                target,
            ),
            Err(error) => checks.unavailable("addon", error.to_string()),
        },
        Err(error) => checks.unavailable("addon", error.to_string()),
    }
    match install.slots() {
        Ok(slots) => {
            if slots.damaged.is_empty() {
                checks.ok("slots", format!("{} slot templates verified", slots.valid));
            } else {
                checks.fixable(
                    "slots",
                    "slot_pool_damaged",
                    format!("damaged or missing slots: {:?}", slots.damaged),
                    target,
                );
            }
            if !slots.excess_managed.is_empty() {
                checks.fixable(
                    "slot_capacity",
                    "excess_managed_slots",
                    format!(
                        "managed slots outside the v2 pool: {:?}",
                        slots.excess_managed
                    ),
                    target,
                );
            }
            if !slots.occupied.is_empty() {
                checks.add(
                    "slot_payloads",
                    Severity::Warn,
                    Owner::None,
                    "slot_payloads_present",
                    format!("published envelopes in slots {:?}", slots.occupied),
                );
            }
        }
        Err(error) => checks.unavailable("slots", error.to_string()),
    }
    match install.connection_lock() {
        Ok(None) => checks.ok("connection_lock", "no retained connection"),
        Ok(Some(lock)) => match live_lock(discovery, install, &lock) {
            Ok(false) => checks.fixable(
                "connection_lock",
                "zombie_lock",
                "original process is gone",
                target,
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
    let input = mailbox.input();
    match &input {
        Ok(Some(sample)) if sample.bindings.resolve(AllowedKeyAction::Wake).is_ok() => {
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
        Ok(Some(sample)) if sample.reason == "input_combat_lockdown" => checks.user(
            "input",
            "in_combat",
            "input blocked by combat",
            "Leave combat before sending input.",
        ),
        Ok(Some(sample)) if sample.slot_reload_required => checks.user(
            "input",
            "manual_reload_required",
            "client enabled managed slots",
            "Run /reload once to activate those slots.",
        ),
        Ok(Some(sample))
            if sample.fresh_at(discovery.now_millis())
                && !sample.input_blocked
                && sample.escape_limit == 0 =>
        {
            checks.ok("input", "fresh INPUT permits zero-Esc input")
        }
        Ok(Some(sample)) => {
            checks.add(
                "input",
                Severity::Warn,
                Owner::EnvBlocker,
                "input_not_ready",
                sample.reason,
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

fn repair(install: &ManagedInstallation, discovery: &dyn Discovery, report: &mut DoctorReport) {
    let mut checks = Checks {
        out: &mut report.checks,
        window: None,
    };
    let outcome = (|| {
        let lease = install.lease()?;
        if install.unmanaged_addon()?.is_some() {
            return Ok(());
        }
        if let Some(lock) = lease.lock()? {
            if live_lock(discovery, install, &lock)? {
                checks.add(
                    "repair",
                    Severity::Warn,
                    Owner::None,
                    "active_connection_preserved",
                    "active connection and its pending operations preserved",
                );
                return Ok(());
            }
            let journal_path = lychee_core::safe_output_path(
                &lock.project_connection,
                std::slice::from_ref(&lock.connection.window.installation),
            )
            .map_err(io::Error::other)?;
            for slot in owned_slots(&journal_path, &lock.connection)? {
                lease.retire(&slot)?;
            }
            lease.remove_lock(&lock)?;
            report.zombie_lock_cleared = true;
            checks.ok("repair_lock", "confirmed dead connection lock removed");
        }
        match lease.repair_addon() {
            Ok(repaired) => report.addon_repaired = repaired,
            Err(error) => checks.unavailable("repair_addon", error.to_string()),
        }
        match lease.repair_slots() {
            Ok(slots) => report.repaired_slots = slots,
            Err(error) => checks.unavailable("repair_slots", error.to_string()),
        }
        match lease.retire_excess_slots() {
            Ok(slots) => report.retired_slots = slots,
            Err(error) => checks.unavailable("retire_slots", error.to_string()),
        }
        if report.addon_repaired
            || !report.repaired_slots.is_empty()
            || !report.retired_slots.is_empty()
        {
            report.user_action = Some("manual_reload_required".into());
            checks.user(
                "activation",
                "manual_reload_required",
                "managed files repaired on disk",
                "In the selected client, run /reload once so it can load the new files.",
            );
        }
        Ok::<(), io::Error>(())
    })();
    if let Err(error) = outcome {
        checks.unavailable("repair", error.to_string());
    }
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
    use lychee_core::ProductCatalog;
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
                    ProductCatalog::ALL
                        .products
                        .iter()
                        .map(|product| root.join(product.folder)),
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
    }
}

#[cfg(windows)]
pub use windows::WindowsDiscovery;
