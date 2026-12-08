use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use clap::Args;
use lychee_core::{ExitCode, safe_output_path};
use lychee_live::{
    channel::Readback,
    doctor::{self, Discovery, DoctorReport, DoctorRequest, DoctorTarget, Inventory, ProcessImage},
    journal::{IntentState, JournalEntry, NotSentCode, RecoveryEvidence},
    protocol::{Connection, Observation, Receipt, ReceiptState, Token, WindowIdentity},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    cache::clean_path,
    error::{CliError, Result, path_io_error, read_json_detailed},
};

commands! {
    "live", "doctor --installation \"D:/Game/World of Warcraft/_retail_\"", LiveCommand, LiveAction;
    /// Diagnose the managed addon. Use --fix to repair it and clean verified stale locks.
    "doctor" Doctor(DoctorInput) -> DoctorReport, true, doctor,
        "--installation WoW/_retail_",
        "--installation WoW/_retail_ --fix";
    /// Read the bound process's mailbox state, errors and events.
    "status" Status(WindowInput) -> Observation, false, status,
        "--installation WoW/_retail_",
        "--installation WoW/_retail_ --pid 1234";
    /// Request one managed Live v2 reload and read its outcome.
    "reload" Reload(TransactionInput) -> Transaction, true, reload => transaction_status,
        "--installation WoW/_retail_",
        "--installation WoW/_retail_ --pid 1234 --timeout-ms 15000";
    /// Run a Lua file through the Live v2 workbench.
    "exec" Exec(ExecInput) -> Transaction, true, exec => transaction_status,
        "--installation WoW/_retail_ --file probe.lua",
        "--installation WoW/_retail_ --file probe.lua --budget 60";
    /// Inspect the original journal and read a matching receipt, without sending input.
    "recover" Recover(RecoverInput) -> Recovery, false, recover => recovery_status,
        "--installation WoW/_retail_ --ticket 0123456789abcdef0123456789abcdef",
        "--installation WoW/_retail_ --ticket 0123456789abcdef0123456789abcdef --journal-only";
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = doctor_arguments)]
struct DoctorInput {
    /// Inspect an explicit installation. Defaults to disk-only for an explicit path.
    #[arg(long)]
    installation: Option<PathBuf>,
    /// Override the installation-specific Live state directory used to match the connection lock.
    #[arg(long)]
    project_connection: Option<PathBuf>,
    /// Include Windows process discovery and mailbox diagnostics.
    #[arg(long)]
    #[serde(default)]
    probe_processes: bool,
    /// Repair the selected installation.
    #[arg(long, requires = "installation")]
    #[serde(default)]
    fix: bool,
}

fn doctor_arguments(schema: &mut schemars::Schema) {
    schema.insert(
        "if".into(),
        serde_json::json!({
            "required": ["fix"], "properties": {"fix": {"const": true}}
        }),
    );
    schema.insert("then".into(), crate::describe::argument("installation"));
}

struct DiskDiscovery(Option<PathBuf>);

impl Discovery for DiskDiscovery {
    fn inventory(&self) -> io::Result<Inventory> {
        Ok(Inventory {
            installations: self.0.iter().cloned().collect(),
            windows: Vec::new(),
        })
    }

    fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process probing is disabled",
        ))
    }

    fn process_alive(&self, target: &WindowIdentity) -> io::Result<bool> {
        self.verify(target).map(|()| true)
    }

    fn image(&self, target: &WindowIdentity) -> io::Result<ProcessImage> {
        self.verify(target)?;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process memory is unavailable",
        ))
    }

    fn now_millis(&self) -> u64 {
        0
    }

    fn probes_processes(&self) -> bool {
        false
    }
}

fn sanitize_window(window: &mut WindowIdentity) {
    window.installation = clean_path(&window.installation);
    window.executable = clean_path(&window.executable);
}

fn sanitize_doctor_report(mut report: DoctorReport) -> DoctorReport {
    for path in &mut report.inventory.installations {
        *path = clean_path(path);
    }
    for window in &mut report.inventory.windows {
        sanitize_window(window);
    }
    for check in &mut report.checks {
        check.detail = check
            .detail
            .replace(r"\\?\UNC\", r"\\")
            .replace(r"\\?\", "");
        if let Some(cmd) = &mut check.suggested_command {
            *cmd = cmd.replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "");
        }
        if let Some(window) = &mut check.window {
            sanitize_window(window);
        }
    }
    for window_report in &mut report.windows {
        sanitize_window(&mut window_report.target);
    }
    report
}

fn default_state_root(installation: &Path) -> Result<PathBuf> {
    lychee_core::default_live_state_dir(installation).map_err(|error| {
        let code = if error.kind() == io::ErrorKind::InvalidInput {
            ExitCode::InvalidArgs
        } else {
            ExitCode::CapabilityOrEnv
        };
        CliError::new(code, error.to_string())
    })
}

fn validate_installation(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Err(CliError::args("--installation path is empty"));
    }
    Ok(())
}

fn match_installation(installation: &Path, connection: &Connection) -> Result<()> {
    if lychee_core::canonical_install_hash(installation)?
        != lychee_core::canonical_install_hash(&connection.window.installation)?
    {
        return Err(CliError::args(
            "--project-connection belongs to a different --installation",
        ));
    }
    Ok(())
}

fn explicit_project(project: &Path, installation: Option<&Path>) -> Result<PathBuf> {
    let project = crate::cache::state_outside_cache(project)?;
    if let Some(installation) = installation
        && project.join("journal.json").try_exists()?
    {
        match_installation(installation, &read_journal(&project)?.connection)?;
    }
    Ok(project)
}

// Both layout generations can own the installation lock.
fn default_project(root: &Path, project: &Path) -> bool {
    project == root || project.parent() == Some(root.join("connections").as_path())
}

fn doctor(input: DoctorInput) -> Result<DoctorReport> {
    let installation = input
        .installation
        .map(|path| {
            validate_installation(&path)?;
            path.canonicalize()
                .map(|resolved| clean_path(&resolved))
                .map_err(|error| {
                    path_io_error(
                        "--installation",
                        &path,
                        error,
                        "Pass an existing WoW flavor directory such as WoW/_retail_.",
                    )
                })
        })
        .transpose()?;
    let project_connection = match (input.project_connection, installation.as_deref()) {
        (None, Some(path)) => {
            let root = default_state_root(path)?;
            // Let doctor report a missing or unreadable managed lock in its checks.
            let active = lychee_live::delivery::ManagedInstallation::new(path)
                .and_then(|install| install.connection_lock())
                .ok()
                .flatten();
            let resolved = safe_output_path(&root, &[])?;
            Some(
                active
                    .filter(|lock| default_project(&resolved, &lock.project_connection))
                    .map_or(root, |lock| lock.project_connection),
            )
        }
        (Some(project), installation) => Some(explicit_project(&project, installation)?),
        (None, None) => None,
    };
    let request = DoctorRequest {
        target: installation.as_ref().map(|path| DoctorTarget {
            installation: path.clone(),
            window: None,
        }),
        project_connection,
        fix: input.fix,
    };
    #[cfg(windows)]
    if input.probe_processes || installation.is_none() {
        let discovery = doctor::WindowsDiscovery {
            roots: crate::cache::discover_wow_root().into_iter().collect(),
        };
        return Ok(sanitize_doctor_report(doctor::doctor(&discovery, &request)));
    }
    #[cfg(not(windows))]
    if input.probe_processes {
        return Err(windows_required());
    }
    Ok(sanitize_doctor_report(doctor::doctor(
        &DiskDiscovery(installation),
        &request,
    )))
}

#[derive(Args, Deserialize, JsonSchema)]
struct WindowInput {
    /// WoW flavor installation directory (for example WoW/_retail_).
    #[arg(long)]
    installation: PathBuf,
    /// Process ID of the target client. Required when multiple clients share the installation.
    #[arg(long)]
    pid: Option<u32>,
}

#[derive(Args, Deserialize, JsonSchema)]
struct TransactionInput {
    #[command(flatten)]
    #[serde(flatten)]
    window: WindowInput,
    /// Override the installation-specific Live state directory for this transaction.
    #[arg(long)]
    project_connection: Option<PathBuf>,
    /// Transaction deadline in milliseconds (1..=120000).
    #[arg(long, default_value_t = timeout_ms(), value_parser = clap::value_parser!(u64).range(1..=120_000))]
    #[serde(default = "timeout_ms")]
    #[schemars(range(min = 1, max = 120000))]
    timeout_ms: u64,
}

impl TransactionInput {
    fn validate_project(&self) -> Result<()> {
        if let Some(project) = &self.project_connection {
            explicit_project(project, Some(&self.window.installation))?;
        }
        Ok(())
    }
}

#[derive(Args, Deserialize, JsonSchema)]
struct ExecInput {
    #[command(flatten)]
    #[serde(flatten)]
    transaction: TransactionInput,
    /// Path to the Lua script file to run inside the Live v2 workbench.
    #[arg(long)]
    file: PathBuf,
    /// In-game Lua execution budget in seconds (1..=120).
    #[arg(long, default_value_t = budget(), value_parser = clap::value_parser!(u8).range(1..=120))]
    #[serde(default = "budget")]
    #[schemars(range(min = 1, max = 120))]
    budget: u8,
}

fn timeout_ms() -> u64 {
    10_000
}
fn budget() -> u8 {
    30
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = recover_arguments)]
struct RecoverInput {
    /// WoW installation whose Live state contains the original transaction.
    #[arg(long)]
    installation: Option<PathBuf>,
    /// Override the installation-specific directory containing the original journal.json.
    #[arg(long)]
    project_connection: Option<PathBuf>,
    /// Original 32-character hexadecimal transaction ticket to inspect.
    #[arg(long)]
    ticket: String,
    /// Read only the recorded evidence on disk without querying a live process.
    #[arg(long)]
    #[serde(default)]
    journal_only: bool,
}

fn recover_arguments(schema: &mut schemars::Schema) {
    schema.insert(
        "anyOf".into(),
        serde_json::json!([
            crate::describe::argument("installation"),
            crate::describe::argument("project_connection")
        ]),
    );
}

// Read just the identity and entries from the domain's atomic journal snapshot.
#[derive(Deserialize)]
struct JournalSnapshot {
    connection: Connection,
    entries: BTreeMap<Token, JournalEntry>,
}

#[derive(Serialize, JsonSchema)]
struct Recovery {
    entry: JournalEntry,
    observed: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_recovery_evidence: Option<RecoveryEvidence>,
    readback_error: Option<String>,
}

fn read_journal(project: &Path) -> Result<JournalSnapshot> {
    read_json_detailed(
        &project.join("journal.json"),
        "--project-connection",
        false,
        Some("Select the original installation or its journal directory."),
    )
}

fn journal_directories(root: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    if root.join("journal.json").try_exists()? {
        dirs.push(root.to_owned());
    }
    match std::fs::read_dir(root.join("connections")) {
        Ok(children) => {
            for child in children {
                let child = child?;
                if child.file_type()?.is_dir() && child.path().join("journal.json").try_exists()? {
                    dirs.push(child.path());
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(dirs)
}

fn find_ticket(root: &Path, ticket: &Token) -> Result<(PathBuf, Connection, JournalEntry)> {
    let mut unreadable = None;
    for project in journal_directories(root)? {
        match read_journal(&project) {
            Ok(mut journal) => {
                if let Some(entry) = journal.entries.remove(ticket) {
                    return Ok((project, journal.connection, entry));
                }
            }
            Err(error) => unreadable = Some(error),
        }
    }
    Err(unreadable.unwrap_or_else(|| CliError::args("unknown journal ticket")))
}

fn recover(input: RecoverInput) -> Result<Recovery> {
    #[cfg(windows)]
    let observe = native::observe;
    #[cfg(not(windows))]
    let observe = |_: &Connection, _: &JournalEntry| Err(windows_required());
    recover_with(input, observe)
}

fn recover_with(
    input: RecoverInput,
    observe: impl FnOnce(&Connection, &JournalEntry) -> Result<Option<Readback>>,
) -> Result<Recovery> {
    let ticket =
        Token::try_from(input.ticket).map_err(|error| CliError::args(error.to_string()))?;
    let (project, connection, entry) =
        match (input.project_connection, input.installation.as_deref()) {
            (Some(project), _) => {
                let project = crate::cache::state_outside_cache(&project)?;
                let mut journal = read_journal(&project)?;
                (project, journal.connection, journal.entries.remove(&ticket))
            }
            (None, Some(installation)) => {
                let (project, connection, entry) =
                    find_ticket(&default_state_root(installation)?, &ticket)?;
                (project, connection, Some(entry))
            }
            (None, None) => {
                return Err(CliError::args(
                    "provide --installation <PATH> or --project-connection <PATH>",
                ));
            }
        };
    if let Some(installation) = input.installation.as_deref() {
        match_installation(installation, &connection)?;
    }
    safe_output_path(
        &project,
        std::slice::from_ref(&connection.window.installation),
    )?;
    let entry = entry.ok_or_else(|| CliError::args("unknown journal ticket"))?;
    if entry.ticket != ticket {
        return Err(CliError::protocol(
            "journal ticket does not match its entry",
        ));
    }
    if let Some(receipt) = &entry.receipt {
        receipt.validate_for(&connection, &ticket)?;
    }
    if let Some(RecoveryEvidence::RuntimeReplaced { runtime }) = &entry.recovery_evidence
        && runtime == &connection.runtime
    {
        return Err(CliError::protocol(
            "reload evidence refers to the original runtime",
        ));
    }
    let mut output = Recovery {
        entry,
        observed: None,
        observed_recovery_evidence: None,
        readback_error: None,
    };
    if !input.journal_only
        && matches!(
            output.entry.state,
            IntentState::Sending | IntentState::Submitted | IntentState::Uncertain
        )
    {
        match observe(&connection, &output.entry) {
            Ok(Some(Readback::Receipt(receipt))) => output.observed = Some(receipt),
            Ok(Some(Readback::RuntimeReplaced(runtime))) => {
                output.observed_recovery_evidence =
                    Some(RecoveryEvidence::RuntimeReplaced { runtime });
            }
            Ok(None) => {}
            Err(error) if matches!(error.code, ExitCode::Pending | ExitCode::CapabilityOrEnv) => {
                output.readback_error = Some(error.message);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(output)
}

fn recovery_status(output: &Recovery) -> Option<CliError> {
    if let Some(receipt) = &output.observed
        && receipt.head.state != ReceiptState::Running
    {
        return receipt_status(receipt).or_else(|| desktop_release_status(&output.entry));
    }
    if output.observed_recovery_evidence.is_some() {
        return desktop_release_status(&output.entry);
    }
    journal_status(&output.entry)
}

fn rejected(reason: Option<&str>) -> CliError {
    CliError::new(
        ExitCode::ExternalOrBusinessFailure,
        reason.unwrap_or("the workbench rejected the operation"),
    )
}

fn receipt_status(receipt: &Receipt) -> Option<CliError> {
    match receipt.head.state {
        ReceiptState::Rejected => Some(rejected(receipt.head.reason.as_deref())),
        ReceiptState::Reported => {
            let flag = |key: &str| receipt.report.as_ref()?.get(key)?.as_bool();
            match (flag("ok"), flag("resourcesReleased")) {
                (Some(true), Some(false)) => Some(rejected(Some(
                    "probe completed but resource cleanup failed",
                ))),
                (Some(false), Some(false)) => Some(rejected(Some(
                    "probe execution and resource cleanup failed",
                ))),
                (Some(false), _) => Some(rejected(Some(
                    "the workbench reported a failed Lua execution",
                ))),
                (Some(true), _) => None,
                (None, _) => Some(CliError::protocol(
                    "the workbench report must include a boolean ok field",
                )),
            }
        }
        ReceiptState::Running => Some(CliError::protocol(
            "a running receipt cannot prove completion",
        )),
        ReceiptState::ReloadAccepted => Some(CliError::new(
            ExitCode::Pending,
            "reload accepted; awaiting replacement runtime",
        )),
        ReceiptState::Bound => None,
    }
}

fn desktop_release_status(entry: &JournalEntry) -> Option<CliError> {
    (entry.resources_released == Some(false)).then(|| {
        CliError::new(
            ExitCode::Pending,
            "desktop key release failed; check modifier keys",
        )
    })
}

fn journal_status(entry: &JournalEntry) -> Option<CliError> {
    if entry.state == IntentState::Done {
        let failure = match (&entry.receipt, &entry.recovery_evidence) {
            (Some(receipt), None) => receipt_status(receipt),
            (None, Some(RecoveryEvidence::RuntimeReplaced { .. })) if entry.is_reload() => None,
            _ => Some(CliError::protocol(
                "completed operation requires a receipt or verified reload evidence",
            )),
        };
        return failure
            .or_else(|| desktop_release_status(entry))
            .or_else(|| {
                (entry.needs_cleanup() || entry.cleanup_error.is_some()).then(|| {
                    CliError::new(
                        ExitCode::Pending,
                        entry
                            .cleanup_error
                            .as_deref()
                            .unwrap_or("completion verified, slot cleanup pending"),
                    )
                })
            });
    }
    let code = match (entry.state, entry.not_sent_code) {
        (IntentState::NotSent, Some(NotSentCode::InvalidArgs)) => ExitCode::InvalidArgs,
        (IntentState::NotSent, Some(NotSentCode::InvalidData)) => ExitCode::InvalidInputOrProtocol,
        (IntentState::NotSent, Some(NotSentCode::CapabilityOrEnv)) => ExitCode::CapabilityOrEnv,
        (IntentState::NotSent, Some(NotSentCode::Cancelled)) => ExitCode::Cancelled,
        _ => ExitCode::Pending,
    };
    Some(CliError::new(
        code,
        entry
            .reason
            .as_deref()
            .unwrap_or("original operation awaits readback"),
    ))
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
enum Transaction {
    #[cfg_attr(not(any(windows, test)), expect(dead_code))]
    Recovered {
        outcome: NotSubmitted,
        recovered: JournalEntry,
    },
    #[cfg_attr(not(windows), expect(dead_code))]
    Current(JournalEntry),
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum NotSubmitted {
    #[cfg_attr(not(any(windows, test)), expect(dead_code))]
    NewCommandNotSubmitted,
}

fn transaction_status(transaction: &Transaction) -> Option<CliError> {
    match transaction {
        Transaction::Current(entry) => journal_status(entry),
        Transaction::Recovered { .. } => {
            let mut error = CliError::new(
                ExitCode::Pending,
                "new_command_not_submitted: recovery only handled the original ticket",
            );
            error.hints.push(
                "Inspect the recovered outcome before submitting another Live command.".into(),
            );
            Some(error)
        }
    }
}

#[cfg(any(windows, test))]
fn recover_before_submit(
    entries: &BTreeMap<Token, JournalEntry>,
    resume: impl FnOnce(&Token) -> io::Result<JournalEntry>,
) -> Result<Option<Transaction>> {
    let entry = entries.values().find(|entry| requires_recovery(entry));
    let Some(entry) = entry else { return Ok(None) };
    Ok(Some(Transaction::Recovered {
        outcome: NotSubmitted::NewCommandNotSubmitted,
        recovered: resume(&entry.ticket)?,
    }))
}

#[cfg(any(windows, test))]
fn requires_recovery(entry: &JournalEntry) -> bool {
    matches!(
        entry.state,
        IntentState::Sending | IntentState::Submitted | IntentState::Uncertain
    ) || entry.cleanup_error.is_some()
        || entry.needs_cleanup()
}

#[cfg(any(windows, test))]
fn next_default_project(root: &Path, runtime: &Token) -> Result<PathBuf> {
    let target = root.join("connections").join(runtime.as_str());
    for project in journal_directories(root)? {
        let journal = read_journal(&project)?;
        // A pre-send crash can reuse the same journal. Journal::open records Waiting as NotSent.
        let reuse = project == target && journal.connection.runtime == *runtime;
        if let Some(entry) = journal.entries.values().find(|entry| {
            requires_recovery(entry) || (entry.state == IntentState::Waiting && !reuse)
        }) {
            return Err(CliError::new(
                ExitCode::Pending,
                format!(
                    "original ticket {} requires recovery or slot cleanup in {}",
                    entry.ticket.as_str(),
                    lychee_core::display_path(&project)
                ),
            ));
        }
    }
    Ok(target)
}

#[cfg(not(windows))]
fn windows_required() -> CliError {
    CliError::new(
        ExitCode::CapabilityOrEnv,
        "the native Live adapter requires Windows",
    )
}

#[cfg(not(windows))]
fn status(_: WindowInput) -> Result<Observation> {
    Err(windows_required())
}
#[cfg(not(windows))]
fn reload(input: TransactionInput) -> Result<Transaction> {
    input.validate_project()?;
    Err(windows_required())
}
#[cfg(not(windows))]
fn exec(input: ExecInput) -> Result<Transaction> {
    input.transaction.validate_project()?;
    Err(windows_required())
}

#[cfg(windows)]
use native::{exec, reload, status};

#[cfg(windows)]
mod native {
    use std::{
        fs::File,
        io::Read,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    use lychee_live::{
        channel::{LiveChannel, Readback, readback_with_clock},
        delivery::ManagedInstallation,
        desktop::{InputDriver, WindowsInputDriver},
        doctor::WindowsDiscovery,
        memory::{MemoryMailbox, locate_mailbox},
        protocol::{
            CLOCK_CALIBRATION_WINDOW_MILLIS, InputClock, MAX_CODE, Mailbox, Operation, Request,
            SCHEMA, observe_fresh_input,
        },
    };

    use super::{
        CliError, Connection, Discovery, ExecInput, ExitCode, IntentState, JournalEntry,
        Observation, Path, Result, Token, Transaction, TransactionInput, WindowIdentity,
        WindowInput, journal_status, path_io_error, safe_output_path,
    };

    fn pending(message: &str) -> CliError {
        CliError::new(ExitCode::Pending, message)
    }

    fn select(input: &WindowInput) -> Result<WindowIdentity> {
        super::validate_installation(&input.installation)?;
        let installation = input.installation.canonicalize().map_err(|error| {
            path_io_error(
                "--installation",
                &input.installation,
                error,
                "Pass an existing WoW flavor directory such as WoW/_retail_.",
            )
        })?;
        let discovery = WindowsDiscovery {
            roots: vec![installation.clone()],
        };
        let mut matches = discovery
            .inventory()?
            .windows
            .into_iter()
            .filter(|window| input.pid.is_none_or(|pid| window.pid == pid))
            .filter(|window| {
                window
                    .installation
                    .canonicalize()
                    .is_ok_and(|path| path == installation)
            });
        let target = matches.next().ok_or_else(|| {
            CliError::new(
                ExitCode::CapabilityOrEnv,
                "no client window matches this installation and PID",
            )
        })?;
        if matches.next().is_some() {
            return Err(CliError::args(
                "multiple clients match this installation; select one with --pid",
            ));
        }
        Ok(target)
    }

    fn mailbox<T>(
        window: &WindowIdentity,
        read: impl FnOnce(&MemoryMailbox<'_>) -> Result<T>,
    ) -> Result<T> {
        let discovery = WindowsDiscovery::default();
        discovery.verify(window)?;
        let image = discovery.image(window)?;
        let located = locate_mailbox(image.memory.as_ref(), image.base, image.size)?;
        let mailbox = located
            .mailbox
            .ok_or_else(|| pending("no unique Live v2 mailbox; check live doctor"))?;
        read(&mailbox)
    }

    pub(super) fn status(input: WindowInput) -> Result<Observation> {
        mailbox(&select(&input)?, |mailbox| {
            let state = mailbox
                .state()?
                .ok_or_else(|| pending("mailbox state unavailable"))?;
            Ok(Observation {
                state,
                errors: mailbox.errors()?,
                events: mailbox.events()?,
            })
        })
    }

    pub(super) fn observe(
        connection: &Connection,
        entry: &JournalEntry,
    ) -> Result<Option<Readback>> {
        mailbox(&connection.window, |mailbox| {
            let mut clock = InputClock::new();
            Ok(readback_with_clock(
                connection,
                entry,
                mailbox,
                &WindowsInputDriver,
                &mut clock,
                CLOCK_CALIBRATION_WINDOW_MILLIS,
            )?)
        })
    }

    pub(super) fn reload(input: TransactionInput) -> Result<Transaction> {
        transaction(input, Operation::Reload)
    }

    pub(super) fn exec(input: ExecInput) -> Result<Transaction> {
        let mut code = String::new();
        File::open(&input.file)
            .map_err(|error| {
                path_io_error(
                    "--file",
                    &input.file,
                    error,
                    "Verify the Lua script file passed to --file exists and is readable.",
                )
            })?
            .take(MAX_CODE as u64 + 1)
            .read_to_string(&mut code)?;
        if code.is_empty() || code.len() > MAX_CODE || code.starts_with('\x1b') {
            return Err(CliError::args(
                "expected a nonempty Lua text file of at most 256 KiB",
            ));
        }
        transaction(
            input.transaction,
            Operation::Run {
                code,
                budget: input.budget,
            },
        )
    }

    fn transaction(input: TransactionInput, operation: Operation) -> Result<Transaction> {
        crate::run(async move {
            let mut interrupt = tokio::signal::windows::ctrl_c()?;
            let cancelled = Arc::new(AtomicBool::new(false));
            let worker_cancelled = Arc::clone(&cancelled);
            let mut work = tokio::task::spawn_blocking(move || {
                perform(input, operation, &|| {
                    worker_cancelled.load(Ordering::Relaxed)
                })
            });
            let result = tokio::select! {
                result = &mut work => result,
                _ = interrupt.recv() => {
                    cancelled.store(true, Ordering::Relaxed);
                    work.await
                }
            };
            result.map_err(|error| CliError::new(ExitCode::Internal, error.to_string()))?
        })
    }

    fn perform(
        input: TransactionInput,
        operation: Operation,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Transaction> {
        input.validate_project()?;
        let window = select(&input.window)?;
        mailbox(&window, |mailbox| {
            perform_connected(
                input,
                &window,
                mailbox,
                &WindowsDiscovery::default(),
                &WindowsInputDriver,
                operation,
                cancelled,
            )
        })
    }

    pub(super) fn perform_connected<D: InputDriver>(
        input: TransactionInput,
        window: &WindowIdentity,
        mailbox: &dyn Mailbox,
        discovery: &dyn Discovery,
        driver: &D,
        operation: Operation,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Transaction> {
        let explicit = input.project_connection.is_some();
        let directory = match input.project_connection {
            Some(path) => path,
            None => super::default_state_root(&window.installation)?,
        };
        let root = crate::cache::state_outside_cache(&safe_output_path(
            &directory,
            std::slice::from_ref(&window.installation),
        )?)?;
        let install = ManagedInstallation::new(&window.installation)?;
        let mut active = None;
        let mut needs_bind = false;
        let mut clock = InputClock::new();
        if let Some(lock) = install.connection_lock()? {
            let project = &lock.project_connection;
            if (explicit && project != &root)
                || (!explicit && !super::default_project(&root, project))
            {
                return Err(CliError::args(
                    "use the installation's original project connection",
                ));
            }
            if &lock.connection.window != window {
                if explicit {
                    return Err(CliError::args(
                        "use the installation's original process and project connection",
                    ));
                }
                lychee_live::doctor::release_dead_connection(discovery, &install, &lock)?;
            } else {
                let snapshot = super::read_journal(project)?;
                if snapshot.connection != lock.connection {
                    return Err(CliError::protocol(
                        "journal connection identity does not match the managed lock",
                    ));
                }
                let channel = LiveChannel::new(&lock.connection, project, mailbox, driver);
                if let Some(recovered) =
                    super::recover_before_submit(&snapshot.entries, |ticket| {
                        channel.resume(ticket)
                    })?
                {
                    return Ok(recovered);
                }
                let current = mailbox
                    .state()?
                    .ok_or_else(|| pending("mailbox state unavailable"))?;
                if current.runtime == lock.connection.runtime {
                    if let Some((sample, fresh)) = observe_fresh_input(
                        mailbox,
                        &mut clock,
                        || driver.now_millis(),
                        |duration| driver.wait(duration),
                        CLOCK_CALIBRATION_WINDOW_MILLIS,
                    )? && sample.schema == SCHEMA
                        && fresh
                        && sample.runtime == lock.connection.runtime
                        && sample.guid == lock.connection.guid
                        && sample.build == lock.connection.build
                        && sample.owner.is_empty()
                        && sample.fence == 0
                    {
                        needs_bind = true;
                    }
                    active = Some((lock.connection, lock.project_connection));
                } else {
                    channel.release_replaced_runtime()?;
                    if explicit {
                        return Err(CliError::args(
                            "runtime replaced; select a new --project-connection directory",
                        ));
                    }
                }
            }
        }
        let binding = active.is_none() || needs_bind;
        let (connection, project) = match active {
            Some(active) => active,
            None => {
                let (sample, fresh) = observe_fresh_input(
                    mailbox,
                    &mut clock,
                    || driver.now_millis(),
                    |duration| driver.wait(duration),
                    CLOCK_CALIBRATION_WINDOW_MILLIS,
                )?
                .ok_or_else(|| pending("fresh INPUT unavailable; check live doctor"))?;
                let project = if explicit {
                    root.clone()
                } else {
                    super::next_default_project(&root, &sample.runtime)?
                };
                let connection = new_connection(window, &project, sample, fresh)?;
                (connection, project)
            }
        };
        let channel = LiveChannel::with_clock(&connection, &project, mailbox, driver, clock);
        let deadline = driver.now_millis() + input.timeout_ms;
        if binding {
            let entry = submit(&channel, driver, Operation::Bind, deadline, cancelled)?;
            if journal_status(&entry).is_some() {
                return Ok(Transaction::Current(entry));
            }
        }
        submit(&channel, driver, operation, deadline, cancelled).map(Transaction::Current)
    }

    fn new_connection(
        window: &WindowIdentity,
        project: &Path,
        sample: lychee_live::protocol::InputSample,
        fresh: bool,
    ) -> Result<Connection> {
        if sample.schema != SCHEMA || !fresh || sample.input_blocked {
            return Err(pending(
                "fresh compatible INPUT required; check live doctor",
            ));
        }
        if !sample.owner.is_empty() || sample.fence != 0 {
            return Err(CliError::args(
                "runtime already bound; restore the original project connection",
            ));
        }
        let journal_path = project.join("journal.json");
        if journal_path.try_exists()? {
            let saved = super::read_journal(project)?;
            let conn = saved.connection;
            if conn.window != *window
                || conn.runtime != sample.runtime
                || conn.guid != sample.guid
                || conn.build != sample.build
                || saved.entries.values().any(|entry| {
                    !matches!(entry.state, IntentState::Waiting | IntentState::NotSent)
                })
            {
                return Err(CliError::args(
                    "project connection belongs to an earlier operation; select a new directory",
                ));
            }
            return Ok(conn);
        }
        Ok(Connection {
            window: window.clone(),
            runtime: sample.runtime,
            owner: Token::random()?,
            fence: 1,
            guid: sample.guid,
            build: sample.build,
        })
    }

    fn submit<D: InputDriver>(
        channel: &LiveChannel<'_, D>,
        driver: &D,
        operation: Operation,
        deadline_millis: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<JournalEntry> {
        if cancelled() {
            return Err(CliError::new(ExitCode::Cancelled, "operation cancelled"));
        }
        if driver.now_millis() >= deadline_millis {
            return Err(pending("original deadline elapsed before input"));
        }
        let ticket = Token::random()?;
        let request = Request {
            ticket: ticket.clone(),
            deadline_millis,
            operation,
        };
        let mut entry = channel.submit(&request, cancelled)?;
        while matches!(entry.state, IntentState::Submitted | IntentState::Uncertain) && !cancelled()
        {
            match channel.resume(&ticket) {
                Ok(next) => entry = next,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::NotFound
                    ) =>
                {
                    entry.reason = Some(error.to_string());
                    if driver.now_millis() >= deadline_millis {
                        break;
                    }
                }
                Err(error) => return Err(error.into()),
            }
            if matches!(entry.state, IntentState::Submitted | IntentState::Uncertain) {
                thread::sleep(Duration::from_millis(25));
            }
        }
        Ok(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lychee_live::{
        channel::readback,
        delivery::VERSION,
        desktop::MockInputDriver,
        protocol::{Bootstrap, Diagnostic, InputSample, Mailbox, MailboxState, SCHEMA, SLOT_COUNT},
    };
    use serde_json::json;

    #[test]
    fn default_live_state_and_read_only_doctor_leave_disk_untouched() {
        let fixture = tempfile::tempdir().unwrap();
        let installation = fixture.path().join("_retail_");
        std::fs::create_dir(&installation).unwrap();
        let expected = lychee_core::lycheedev_home()
            .unwrap()
            .join("state/live")
            .join(lychee_core::canonical_install_hash(&installation).unwrap());
        let resolve = |path: &Path| default_state_root(path).unwrap();
        assert_eq!(resolve(&installation), expected);
        #[cfg(windows)]
        {
            let variant = lychee_core::display_path(&installation)
                .to_uppercase()
                .replace('\\', "/");
            assert_eq!(resolve(Path::new(&variant)), expected);
            assert_eq!(resolve(&installation.canonicalize().unwrap()), expected);
        }
        doctor(DoctorInput {
            installation: Some(installation.clone()),
            project_connection: None,
            fix: false,
            probe_processes: false,
        })
        .unwrap();
        assert!(!expected.exists());
        assert_eq!(installation.read_dir().unwrap().count(), 0);
        assert_eq!(fixture.path().read_dir().unwrap().count(), 1);
    }

    fn token(text: &str) -> Token {
        Token::try_from(text.repeat(32)).unwrap()
    }

    fn connection() -> Connection {
        serde_json::from_value(json!({
            "window": {"installation": "fake", "executable": "Wow.exe", "pid": 1, "creation_time": 1, "hwnd": 1},
            "runtime": token("1"), "owner": token("2"), "fence": 1, "guid": "fixture", "build": "12345"
        })).unwrap()
    }

    fn entry(state: &str) -> JournalEntry {
        serde_json::from_value(json!({
            "ticket": token("3"), "deadline_millis": 2000, "state": state,
            "request_digest": "fixture", "reload": true
        }))
        .unwrap()
    }

    #[test]
    fn new_operation_stays_pending_when_old_ticket_completes() {
        let old = entry("submitted");
        let mut done = entry("done");
        done.receipt = Some(
            serde_json::from_value(json!({
                "head": {"runtime": token("1"), "ticket": old.ticket, "owner": token("2"),
                "fence": 1, "state": "reload_accepted"}, "report": null
            }))
            .unwrap(),
        );
        let resumed = recover_before_submit(
            &BTreeMap::from([(old.ticket.clone(), old.clone())]),
            |ticket| {
                assert_eq!(ticket, &old.ticket);
                Ok(done.clone())
            },
        )
        .unwrap()
        .unwrap();
        let status = transaction_status(&resumed);
        assert!(
            matches!(status, Some(error) if error.code == ExitCode::Pending && error.message.contains("new_command_not_submitted"))
        );
        assert_eq!(
            serde_json::to_value(resumed).unwrap()["recovered"]["receipt"]["head"]["ticket"],
            json!(old.ticket)
        );
    }

    struct Reloaded;

    impl Mailbox for Reloaded {
        fn input(&self) -> io::Result<Option<InputSample>> {
            Ok(Some(
                serde_json::from_value(json!({
                    "schema": SCHEMA, "runtime": token("4"), "sampleMillis": 1000,
                    "owner": "", "fence": 0, "guid": "fixture", "build": "12345",
                    "nextSlot": 1, "nextChallenge": token("5"), "escapeLimit": 0,
                    "slotReloadRequired": false, "inputBlocked": false,
                    "reason": "", "bindings": {"wake": "ALT-CTRL-F12", "reload": "ALT-CTRL-F11"}
                }))
                .unwrap(),
            ))
        }

        fn receipt(&self, _: &Token, _: &Token) -> io::Result<Option<Receipt>> {
            Ok(None)
        }
        fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
            Ok(None)
        }
        fn state(&self) -> io::Result<Option<MailboxState>> {
            Ok(Some(serde_json::from_value(json!({
                "schema": SCHEMA, "release": VERSION, "runtime": token("4"),
                "owner": "", "fence": 0, "guid": "fixture", "build": "12345", "product": "retail",
                "nextSlot": 1, "slots": SLOT_COUNT, "inventory": SLOT_COUNT,
                "inCombat": false, "running": false
            })).unwrap()))
        }
        fn errors(&self) -> io::Result<Vec<Diagnostic>> {
            Ok(Vec::new())
        }
        fn events(&self) -> io::Result<Vec<Diagnostic>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn recovery_observes_fresh_replacement_without_old_mailbox() {
        let mut connection = connection();
        let project = tempfile::tempdir().unwrap();
        connection.window.installation = project.path().join("game");
        let project_connection = project.path().join("journal");
        std::fs::create_dir(&project_connection).unwrap();
        let mut entry = entry("submitted");
        entry.receipt = Some(serde_json::from_value(json!({
            "head": {"runtime": connection.runtime, "ticket": entry.ticket, "owner": connection.owner,
            "fence": 1, "state": "reload_accepted"}, "report": null
        })).unwrap());
        let path = project_connection.join("journal.json");
        let snapshot =
            json!({"connection": connection, "entries": {(entry.ticket.as_str()): entry}});
        std::fs::write(&path, snapshot.to_string()).unwrap();
        let driver = MockInputDriver::new(connection.window.clone(), 1000);
        let result = recover_with(
            RecoverInput {
                installation: None,
                project_connection: Some(project_connection),
                ticket: entry.ticket.as_str().to_owned(),
                journal_only: false,
            },
            |connection, entry| Ok(readback(connection, entry, &Reloaded, &driver)?),
        )
        .unwrap();
        assert!(recovery_status(&result).is_none());
        assert_eq!(
            result.observed_recovery_evidence,
            Some(RecoveryEvidence::RuntimeReplaced {
                runtime: token("4")
            })
        );
        assert_eq!(result.entry.state, IntentState::Submitted);
        assert_eq!(std::fs::read_to_string(path).unwrap(), snapshot.to_string());
        assert!(driver.events().is_empty());
    }

    #[test]
    fn empty_installation_is_an_argument_error() {
        let empty = PathBuf::new();
        assert_eq!(
            default_state_root(&empty).unwrap_err().code,
            ExitCode::InvalidArgs
        );
        assert_eq!(
            doctor(DoctorInput {
                installation: Some(empty.clone()),
                project_connection: None,
                fix: false,
                probe_processes: false,
            })
            .unwrap_err()
            .code,
            ExitCode::InvalidArgs
        );
        assert!(matches!(recover(RecoverInput {
            installation: Some(empty), project_connection: None, ticket: token("3").as_str().to_owned(), journal_only: true,
        }), Err(error) if error.code == ExitCode::InvalidArgs));
    }

    #[test]
    fn unresolved_default_journals_block_rotation_before_creating_files() {
        let temp = tempfile::tempdir().unwrap();
        for project in [
            temp.path().to_owned(),
            temp.path().join("connections").join(token("1").as_str()),
        ] {
            std::fs::create_dir_all(&project).unwrap();
            for (state, slot) in [
                ("uncertain", false),
                ("sending", false),
                ("waiting", false),
                ("done", true),
                ("expired", true),
            ] {
                let mut entry = json!(entry(state));
                if slot {
                    entry["slot"] = json!({"index":1, "digest":"fixture"});
                }
                let file = project.join("journal.json");
                let body =
                    json!({"connection": connection(), "entries": {(token("3").as_str()): entry}})
                        .to_string();
                std::fs::write(&file, &body).unwrap();
                let error = next_default_project(temp.path(), &token("4")).unwrap_err();
                assert_eq!(error.code, ExitCode::Pending);
                assert!(
                    !temp
                        .path()
                        .join("connections")
                        .join(token("4").as_str())
                        .exists()
                );
                assert_eq!(std::fs::read_to_string(&file).unwrap(), body);
                assert_eq!(find_ticket(temp.path(), &token("3")).unwrap().0, project);
                std::fs::remove_file(file).unwrap();
            }
        }
    }

    #[test]
    fn terminal_slot_is_recovered_before_submitting_and_classified_as_pending() {
        let mut raw = json!(entry("done"));
        raw["slot"] = json!({"index":1,"digest":"fixture"});
        raw["recovery_evidence"] = json!({"kind":"runtime_replaced","runtime":token("4")});
        let entry: JournalEntry = serde_json::from_value(raw).unwrap();
        assert_eq!(journal_status(&entry).unwrap().code, ExitCode::Pending);
        let entries = BTreeMap::from([(entry.ticket.clone(), entry.clone())]);
        let transaction = recover_before_submit(&entries, |_| Ok(entry.clone())).unwrap();
        assert!(matches!(transaction, Some(Transaction::Recovered { .. })));
    }

    #[test]
    fn observed_acceptance_and_failed_resource_cleanup_have_distinct_outcomes() {
        let receipt = |state: &str, body: serde_json::Value| -> Receipt {
            serde_json::from_value(json!({
            "head":{"runtime":token("1"), "ticket":token("3"), "owner":token("2"), "fence":1,"state":state},
            "report":body
        })).unwrap()
        };
        for (observed, expected) in [
            (receipt("reload_accepted", json!(null)), ExitCode::Pending),
            (
                receipt(
                    "reported",
                    json!({"ok":true,"result":42,"resourcesReleased":false}),
                ),
                ExitCode::ExternalOrBusinessFailure,
            ),
        ] {
            let mut saved = entry("done");
            saved.receipt = Some(observed.clone());
            assert_eq!(
                transaction_status(&Transaction::Current(saved))
                    .unwrap()
                    .code,
                expected
            );
            let result = Recovery {
                entry: entry("submitted"),
                observed: Some(observed.clone()),
                observed_recovery_evidence: None,
                readback_error: None,
            };
            assert_eq!(recovery_status(&result).unwrap().code, expected);
            assert_eq!(result.observed.unwrap(), observed);
        }
    }

    #[cfg(windows)]
    mod restart {
        use super::*;
        use lychee_live::{
            delivery::ManagedInstallation, desktop::InputDriver, protocol::Operation,
        };

        struct PreviousProcessExited;
        impl Discovery for PreviousProcessExited {
            fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
                Ok(false)
            }
            fn inventory(&self) -> io::Result<Inventory> {
                unreachable!()
            }
            fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
                unreachable!()
            }
            fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
                unreachable!()
            }
            fn now_millis(&self) -> u64 {
                1000
            }
        }

        struct Client<'a> {
            runtime: Token,
            install: ManagedInstallation,
            driver: &'a MockInputDriver,
        }

        impl Mailbox for Client<'_> {
            fn input(&self) -> io::Result<Option<InputSample>> {
                let mut sample = Reloaded.input()?.unwrap();
                sample.runtime = self.runtime.clone();
                sample.sample_millis = self.driver.now_millis();
                if let Some(lock) = self.install.connection_lock()?
                    && lock.connection.runtime == self.runtime
                {
                    sample.owner = lock.connection.owner.as_str().to_owned();
                    sample.fence = lock.connection.fence;
                }
                Ok(Some(sample))
            }
            fn receipt(&self, runtime: &Token, ticket: &Token) -> io::Result<Option<Receipt>> {
                let lock = self.install.connection_lock()?.unwrap();
                let entries = read_journal(&lock.project_connection).unwrap().entries;
                let bind = entries.len() == 1;
                Ok(Some(serde_json::from_value(json!({
                    "head":{"runtime":runtime, "ticket":ticket, "owner":lock.connection.owner,
                        "fence":1, "state":if bind {"bound"} else {"reported"}},
                    "report": if bind { json!(null) } else { json!({"ok":true,"result":42}) }
                }))?))
            }
            fn state(&self) -> io::Result<Option<MailboxState>> {
                let mut state = Reloaded.state()?.unwrap();
                state.runtime = self.runtime.clone();
                Ok(Some(state))
            }
            fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
                Ok(None)
            }
            fn errors(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
            fn events(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
        }

        #[test]
        fn default_connection_survives_restarts_and_recovers_old_tickets() {
            // A subprocess owns the home override while other unit tests run in parallel.
            let marker = "LYCHEEDEV_RESTART_TEST_CHILD";
            if std::env::var_os(marker).is_none() {
                let temp = tempfile::tempdir().unwrap();
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "live::tests::restart::default_connection_survives_restarts_and_recovers_old_tickets", "--nocapture"])
                    .env(marker, temp.path()).env("LYCHEEDEV_HOME", temp.path().join("home")).output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
                return;
            }
            let temp = tempfile::tempdir().unwrap();
            let installation = temp.path().join("_retail_");
            std::fs::create_dir(&installation).unwrap();
            assert!(
                doctor(DoctorInput {
                    installation: Some(installation.clone()),
                    project_connection: None,
                    fix: true,
                    probe_processes: false
                })
                .unwrap()
                .addon_repaired
            );
            let mut tickets = Vec::new();
            for (pid, runtime) in [(101, "1"), (102, "4"), (102, "5")] {
                let mut window = connection().window;
                window.installation = installation.canonicalize().unwrap();
                window.pid = pid;
                window.creation_time = u64::from(pid);
                let driver = MockInputDriver::new(window.clone(), 1000);
                let client = Client {
                    runtime: token(runtime),
                    install: ManagedInstallation::new(&installation).unwrap(),
                    driver: &driver,
                };
                let transaction = native::perform_connected(
                    TransactionInput {
                        window: WindowInput {
                            installation: installation.clone(),
                            pid: Some(pid),
                        },
                        project_connection: None,
                        timeout_ms: 5_000,
                    },
                    &window,
                    &client,
                    &PreviousProcessExited,
                    &driver,
                    Operation::Run {
                        code: "return 42".into(),
                        budget: 30,
                    },
                    &|| false,
                )
                .unwrap();
                assert!(
                    transaction_status(&transaction).is_none(),
                    "runtime {runtime}: {:?} {}",
                    transaction_status(&transaction),
                    serde_json::to_value(&transaction).unwrap()
                );
                let Transaction::Current(done) = transaction else {
                    panic!("unexpected recovery")
                };
                tickets.push(done.ticket);
            }
            assert_eq!(
                journal_directories(&default_state_root(&installation).unwrap())
                    .unwrap()
                    .len(),
                3
            );
            for ticket in tickets {
                let recovered = recover(RecoverInput {
                    installation: Some(installation.clone()),
                    project_connection: None,
                    ticket: ticket.as_str().to_owned(),
                    journal_only: true,
                })
                .unwrap();
                assert_eq!(recovered.entry.ticket, ticket);
                assert_eq!(
                    recovered.entry.receipt.unwrap().report.unwrap()["result"],
                    42
                );
            }
        }
    }

    #[test]
    fn observed_report_failure_preserves_business_exit() {
        let output = Recovery {
            entry: entry("submitted"),
            observed: Some(serde_json::from_value(json!({
                "head": {"runtime": token("1"), "ticket": token("3"), "owner": token("2"), "fence": 1, "state": "reported"},
                "report": {"ok": false}
            })).unwrap()),
            observed_recovery_evidence: None,
            readback_error: None,
        };
        assert!(
            matches!(recovery_status(&output), Some(error) if error.code == ExitCode::ExternalOrBusinessFailure)
        );
    }

    #[test]
    fn observed_reload_with_unreleased_desktop_keys_is_pending() {
        let mut entry = entry("submitted");
        entry.resources_released = Some(false);
        let result = Recovery {
            entry,
            observed: None,
            observed_recovery_evidence: Some(RecoveryEvidence::RuntimeReplaced {
                runtime: token("4"),
            }),
            readback_error: None,
        };
        let error = recovery_status(&result).unwrap();
        assert_eq!(error.code, ExitCode::Pending);
        assert_eq!(
            error.message,
            "desktop key release failed; check modifier keys"
        );
    }

    #[test]
    fn done_entry_with_unreleased_desktop_keys_is_pending() {
        let mut raw = serde_json::to_value(entry("done")).unwrap();
        raw["resources_released"] = json!(false);
        raw["receipt"] = json!({
            "head": {"runtime": token("1"), "ticket": token("3"), "owner": token("2"),
            "fence": 1, "state": "reported"},
            "report": {"ok": true, "result": 42}
        });
        let entry: JournalEntry = serde_json::from_value(raw).unwrap();
        let error = journal_status(&entry).expect("unreleased keys must stay pending");
        assert_eq!(error.code, ExitCode::Pending);
    }

    #[cfg(windows)]
    #[test]
    fn perform_connected_rebinds_existing_lock_when_same_runtime_is_unbound() {
        use lychee_live::{
            delivery::{ConnectionLock, ManagedInstallation},
            desktop::InputDriver,
            protocol::Operation,
        };
        use std::sync::atomic::{AtomicBool, Ordering};

        struct UnboundUntilBind<'a> {
            runtime: Token,
            owner: Token,
            driver: &'a MockInputDriver,
            bound: AtomicBool,
            expired_ticket: Token,
        }

        impl Mailbox for UnboundUntilBind<'_> {
            fn input(&self) -> io::Result<Option<InputSample>> {
                let mut sample = Reloaded.input()?.unwrap();
                sample.runtime = self.runtime.clone();
                sample.sample_millis = self.driver.now_millis();
                if self.bound.load(Ordering::Relaxed) {
                    sample.owner = self.owner.as_str().to_owned();
                    sample.fence = 1;
                }
                Ok(Some(sample))
            }
            fn receipt(&self, runtime: &Token, ticket: &Token) -> io::Result<Option<Receipt>> {
                if ticket == &self.expired_ticket {
                    return Ok(None);
                }
                let is_bind = !self.bound.swap(true, Ordering::Relaxed);
                Ok(Some(serde_json::from_value(json!({
                    "head":{"runtime":runtime, "ticket":ticket, "owner":self.owner,
                        "fence":1, "state":if is_bind {"bound"} else {"reported"}},
                    "report": if is_bind { json!(null) } else { json!({"ok":true,"result":7}) }
                }))?))
            }
            fn state(&self) -> io::Result<Option<MailboxState>> {
                let mut state = Reloaded.state()?.unwrap();
                state.runtime = self.runtime.clone();
                Ok(Some(state))
            }
            fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
                Ok(None)
            }
            fn errors(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
            fn events(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let installation = temp.path().join("_retail_");
        std::fs::create_dir(&installation).unwrap();
        assert!(
            doctor(DoctorInput {
                installation: Some(installation.clone()),
                project_connection: None,
                fix: true,
                probe_processes: false,
            })
            .unwrap()
            .addon_repaired
        );
        let project = temp.path().join("explicit-rebind");
        std::fs::create_dir(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let mut conn = connection();
        conn.window.installation = installation.canonicalize().unwrap();
        conn.runtime = token("9");
        conn.owner = token("a");
        conn.guid = "fixture".into();
        conn.build = "12345".into();
        let expired = entry("expired");
        let expired_ticket = expired.ticket.clone();
        std::fs::write(
            project.join("journal.json"),
            json!({
                "connection": conn,
                "entries": { (expired_ticket.as_str()): expired }
            })
            .to_string(),
        )
        .unwrap();
        let lock = ConnectionLock {
            connection: conn.clone(),
            project_connection: project.clone(),
        };
        std::fs::write(
            conn.window
                .installation
                .join("Interface/AddOns/Lychee Dev/.lychee-live.connection.json"),
            serde_json::to_string(&lock).unwrap(),
        )
        .unwrap();
        assert_eq!(
            ManagedInstallation::new(&conn.window.installation)
                .unwrap()
                .connection_lock()
                .unwrap()
                .as_ref(),
            Some(&lock)
        );
        let driver = MockInputDriver::new(conn.window.clone(), 1000);
        let client = UnboundUntilBind {
            runtime: conn.runtime.clone(),
            owner: conn.owner.clone(),
            driver: &driver,
            bound: AtomicBool::new(false),
            expired_ticket: expired_ticket.clone(),
        };
        struct DummyDiscovery;
        impl Discovery for DummyDiscovery {
            fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
                Ok(true)
            }
            fn inventory(&self) -> io::Result<Inventory> {
                unreachable!()
            }
            fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
                unreachable!()
            }
            fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
                unreachable!()
            }
            fn now_millis(&self) -> u64 {
                1000
            }
        }
        let transaction = native::perform_connected(
            TransactionInput {
                window: WindowInput {
                    installation: installation.clone(),
                    pid: Some(conn.window.pid),
                },
                project_connection: Some(project.clone()),
                timeout_ms: 5_000,
            },
            &conn.window,
            &client,
            &DummyDiscovery,
            &driver,
            Operation::Run {
                code: "return 7".into(),
                budget: 30,
            },
            &|| false,
        )
        .unwrap();
        assert!(
            transaction_status(&transaction).is_none(),
            "{:?}",
            transaction_status(&transaction)
        );
        let saved = read_journal(&project).unwrap();
        assert_eq!(saved.entries[&expired_ticket].state, IntentState::Expired);
        assert_eq!(saved.entries.len(), 3);
    }

    #[test]
    fn perform_connected_calibrates_skewed_live_input_and_rejects_frozen_skewed_input() {
        use lychee_live::{
            desktop::{InputDriver, MockInputDriver},
            doctor::{Discovery, Inventory, ProcessImage},
            protocol::{
                Bindings, Bootstrap, Diagnostic, InputSample, Mailbox, MailboxState, Operation,
                Receipt, SCHEMA, SLOT_COUNT,
            },
        };

        struct SkewedClient<'a> {
            runtime: Token,
            driver: &'a MockInputDriver,
            start_host: u64,
            skew_millis: i64,
            live_ticking: bool,
        }

        impl Mailbox for SkewedClient<'_> {
            fn input(&self) -> io::Result<Option<InputSample>> {
                let now = self.driver.now_millis();
                let ticks = if self.live_ticking {
                    now.saturating_sub(self.start_host) / 200
                } else {
                    0
                };
                let write_host = self.start_host + ticks * 200;
                Ok(Some(InputSample {
                    schema: SCHEMA.into(),
                    runtime: self.runtime.clone(),
                    owner: String::new(),
                    fence: 0,
                    guid: "Player-1".into(),
                    build: "1.60.1.71309".into(),
                    next_slot: 1,
                    next_challenge: token("a"),
                    sample_millis: (i128::from(write_host) - i128::from(self.skew_millis)) as u64,
                    input_blocked: false,
                    escape_limit: 0,
                    bindings: Bindings {
                        wake: "ALT-CTRL-F12".into(),
                        reload: "ALT-CTRL-F11".into(),
                    },
                    reason: String::new(),
                    slot_reload_required: false,
                    frame_sequence: Some((ticks as u32) + 1),
                }))
            }
            fn receipt(&self, _: &Token, _: &Token) -> io::Result<Option<Receipt>> {
                Ok(None)
            }
            fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
                Ok(None)
            }
            fn state(&self) -> io::Result<Option<MailboxState>> {
                Ok(Some(MailboxState {
                    schema: SCHEMA.into(),
                    release: lychee_live::delivery::VERSION.into(),
                    runtime: self.runtime.clone(),
                    owner: String::new(),
                    fence: 0,
                    guid: "Player-1".into(),
                    build: "1.60.1.71309".into(),
                    product: "wow_forever".into(),
                    next_slot: 1,
                    slots: SLOT_COUNT,
                    inventory: SLOT_COUNT,
                    in_combat: false,
                    running: false,
                    reload_required: false,
                }))
            }
            fn errors(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
            fn events(&self) -> io::Result<Vec<Diagnostic>> {
                Ok(Vec::new())
            }
        }

        struct NoopDiscovery;
        impl Discovery for NoopDiscovery {
            fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
                Ok(true)
            }
            fn inventory(&self) -> io::Result<Inventory> {
                unreachable!()
            }
            fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
                unreachable!()
            }
            fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
                unreachable!()
            }
            fn now_millis(&self) -> u64 {
                10_000_000
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let installation = dir.path().join("_forever_");
        std::fs::create_dir_all(&installation).unwrap();
        std::fs::write(installation.join("Wow.exe"), b"").unwrap();
        assert!(
            doctor(DoctorInput {
                installation: Some(installation.clone()),
                project_connection: None,
                fix: true,
                probe_processes: false,
            })
            .unwrap()
            .addon_repaired
        );
        let installation = installation.canonicalize().unwrap();

        let window = WindowIdentity {
            installation: installation.clone(),
            executable: installation.join("Wow.exe"),
            pid: 42,
            creation_time: 100,
            hwnd: 200,
        };
        let driver = MockInputDriver::new(window.clone(), 10_000_000);
        // Frozen skewed client (1 hour behind GetTickCount64) must fail new_connection with Pending.
        let frozen_client = SkewedClient {
            runtime: token("7"),
            driver: &driver,
            start_host: 10_000_000,
            skew_millis: 3_600_000,
            live_ticking: false,
        };
        let err = match native::perform_connected(
            TransactionInput {
                window: WindowInput {
                    installation: installation.clone(),
                    pid: Some(42),
                },
                project_connection: Some(dir.path().join("frozen-project")),
                timeout_ms: 5_000,
            },
            &window,
            &frozen_client,
            &NoopDiscovery,
            &driver,
            Operation::Run {
                code: "return 1".into(),
                budget: 30,
            },
            &|| false,
        ) {
            Ok(_) => panic!("frozen skewed INPUT must fail with Pending"),
            Err(err) => err,
        };
        assert_eq!(err.code, ExitCode::Pending);

        // Live skewed clients (both 1 hour behind and 5s ahead of GetTickCount64) calibrate and pass new_connection.
        for (idx, skew) in [(8, 3_600_000_i64), (9, -5_000_i64)] {
            let driver_live = MockInputDriver::new(window.clone(), 10_000_000);
            let live_client = SkewedClient {
                runtime: token(&idx.to_string()),
                driver: &driver_live,
                start_host: 10_000_000,
                skew_millis: skew,
                live_ticking: true,
            };
            let result = match native::perform_connected(
                TransactionInput {
                    window: WindowInput {
                        installation: installation.clone(),
                        pid: Some(42),
                    },
                    project_connection: Some(dir.path().join(format!("live-project-{idx}"))),
                    timeout_ms: 5_000,
                },
                &window,
                &live_client,
                &NoopDiscovery,
                &driver_live,
                Operation::Run {
                    code: "return 1".into(),
                    budget: 30,
                },
                &|| true,
            ) {
                Ok(_) => panic!("cancelled submit must return Cancelled"),
                Err(err) => err,
            };
            assert_eq!(
                result.code,
                ExitCode::Cancelled,
                "live skewed INPUT (skew={skew}) should pass new_connection and reach submit cancellation"
            );
        }
    }
}
