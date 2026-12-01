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

use crate::error::{CliError, Result, read_json};

commands! {
    "live", LiveCommand, LiveAction;
    /// Diagnose the managed addon. Use --fix to repair it and clean verified stale locks.
    "doctor" Doctor(DoctorInput) -> DoctorReport, true, doctor, "--installation WoW/_retail_";
    /// Read the bound process's mailbox state, errors and events.
    "status" Status(WindowInput) -> Observation, false, status, "--installation WoW/_retail_ --pid 1234";
    /// Request one managed Live v2 reload and read its outcome.
    "reload" Reload(TransactionInput) -> Transaction, true, reload => transaction_status, "--installation WoW/_retail_ --project-connection .lycheedev/session";
    /// Run a Lua file through the Live v2 workbench.
    "exec" Exec(ExecInput) -> Transaction, true, exec => transaction_status, "--installation WoW/_retail_ --project-connection .lycheedev/session --file probe.lua";
    /// Inspect the original journal and read a matching receipt, without sending input.
    "recover" Recover(RecoverInput) -> Recovery, false, recover => recovery_status, "--project-connection .lycheedev/session --ticket 0123456789abcdef0123456789abcdef";
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = doctor_arguments)]
struct DoctorInput {
    /// Inspect an explicit installation. Defaults to disk-only for an explicit path.
    #[arg(long)]
    installation: Option<PathBuf>,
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
}

fn doctor(input: DoctorInput) -> Result<DoctorReport> {
    let installation = input
        .installation
        .map(|path| path.canonicalize())
        .transpose()?;
    let request = DoctorRequest {
        target: installation.as_ref().map(|path| DoctorTarget {
            installation: path.clone(),
            window: None,
        }),
        project_connection: input.project_connection,
        fix: input.fix,
    };
    #[cfg(windows)]
    if input.probe_processes || installation.is_none() {
        return Ok(doctor::doctor(
            &doctor::WindowsDiscovery::default(),
            &request,
        ));
    }
    #[cfg(not(windows))]
    if input.probe_processes {
        return Err(windows_required());
    }
    Ok(doctor::doctor(&DiskDiscovery(installation), &request))
}

#[derive(Args, Deserialize, JsonSchema)]
struct WindowInput {
    #[arg(long)]
    installation: PathBuf,
    /// Required when multiple clients share the installation.
    #[arg(long)]
    pid: Option<u32>,
}

#[derive(Args, Deserialize, JsonSchema)]
struct TransactionInput {
    #[command(flatten)]
    #[serde(flatten)]
    window: WindowInput,
    /// Directory for this connection's durable transaction journal.
    #[arg(long)]
    project_connection: PathBuf,
    #[arg(long, default_value_t = timeout_ms(), value_parser = clap::value_parser!(u64).range(1..=120_000))]
    #[serde(default = "timeout_ms")]
    #[schemars(range(min = 1, max = 120000))]
    timeout_ms: u64,
}

#[derive(Args, Deserialize, JsonSchema)]
struct ExecInput {
    #[command(flatten)]
    #[serde(flatten)]
    transaction: TransactionInput,
    #[arg(long)]
    file: PathBuf,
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
struct RecoverInput {
    #[arg(long)]
    project_connection: PathBuf,
    #[arg(long)]
    ticket: String,
    /// Read only the recorded evidence on disk.
    #[arg(long)]
    #[serde(default)]
    journal_only: bool,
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
    let journal: JournalSnapshot = read_json(&input.project_connection.join("journal.json"))?;
    safe_output_path(
        &input.project_connection,
        std::slice::from_ref(&journal.connection.window.installation),
    )?;
    let entry = journal
        .entries
        .get(&ticket)
        .cloned()
        .ok_or_else(|| CliError::args("unknown journal ticket"))?;
    if entry.ticket != ticket {
        return Err(CliError::protocol(
            "journal ticket does not match its entry",
        ));
    }
    if let Some(receipt) = &entry.receipt {
        receipt.validate_for(&journal.connection, &ticket)?;
    }
    if let Some(RecoveryEvidence::RuntimeReplaced { runtime }) = &entry.recovery_evidence
        && runtime == &journal.connection.runtime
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
        match observe(&journal.connection, &output.entry) {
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
        return receipt_status(receipt);
    }
    if output.observed_recovery_evidence.is_some() {
        return None;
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
        ReceiptState::Reported => match receipt
            .report
            .as_ref()
            .and_then(|report| report.get("ok"))
            .and_then(serde_json::Value::as_bool)
        {
            Some(true) => None,
            Some(false) => Some(rejected(Some(
                "the workbench reported a failed Lua execution",
            ))),
            None => Some(CliError::protocol(
                "the workbench report must include a boolean ok field",
            )),
        },
        ReceiptState::Running => Some(CliError::protocol(
            "a running receipt cannot prove completion",
        )),
        ReceiptState::Bound | ReceiptState::ReloadAccepted => None,
    }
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
        return failure.or_else(|| {
            entry.cleanup_error.as_ref().map(|error| {
                CliError::new(
                    ExitCode::Pending,
                    format!("completion verified, slot cleanup pending: {error}"),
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
    let entry = entries.values().find(|entry| {
        matches!(
            entry.state,
            IntentState::Sending | IntentState::Submitted | IntentState::Uncertain
        ) || entry.cleanup_error.is_some()
    });
    let Some(entry) = entry else { return Ok(None) };
    Ok(Some(Transaction::Recovered {
        outcome: NotSubmitted::NewCommandNotSubmitted,
        recovered: resume(&entry.ticket)?,
    }))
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
fn reload(_: TransactionInput) -> Result<Transaction> {
    Err(windows_required())
}
#[cfg(not(windows))]
fn exec(_: ExecInput) -> Result<Transaction> {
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
        channel::{LiveChannel, Readback, readback},
        delivery::ManagedInstallation,
        desktop::{InputDriver, WindowsInputDriver},
        doctor::WindowsDiscovery,
        memory::{MemoryMailbox, locate_mailbox},
        protocol::{MAX_CODE, Mailbox, Operation, Request, SCHEMA},
    };

    use super::{
        CliError, Connection, Discovery, ExecInput, ExitCode, IntentState, JournalEntry,
        JournalSnapshot, Observation, Path, Result, Token, Transaction, TransactionInput,
        WindowIdentity, WindowInput, journal_status, read_json, safe_output_path,
    };

    fn pending(message: &str) -> CliError {
        CliError::new(ExitCode::Pending, message)
    }

    fn select(input: &WindowInput) -> Result<WindowIdentity> {
        let installation = input.installation.canonicalize()?;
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
            Ok(readback(connection, entry, mailbox, &WindowsInputDriver)?)
        })
    }

    pub(super) fn reload(input: TransactionInput) -> Result<Transaction> {
        transaction(input, Operation::Reload)
    }

    pub(super) fn exec(input: ExecInput) -> Result<Transaction> {
        let mut code = String::new();
        File::open(&input.file)?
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
        let window = select(&input.window)?;
        let project = safe_output_path(
            &input.project_connection,
            std::slice::from_ref(&window.installation),
        )?;
        mailbox(&window, |mailbox| {
            let driver = WindowsInputDriver;
            let install = ManagedInstallation::new(&window.installation)?;
            let lock = install.connection_lock()?;
            let journal_path = project.join("journal.json");
            let (connection, binding) = if let Some(lock) = lock {
                if lock.connection.window != window || lock.project_connection != project {
                    return Err(CliError::args(
                        "use the installation's original process and project connection",
                    ));
                }
                let snapshot: JournalSnapshot = read_json(&journal_path)?;
                if snapshot.connection != lock.connection {
                    return Err(CliError::protocol(
                        "journal connection identity does not match the managed lock",
                    ));
                }
                let channel = LiveChannel::new(&lock.connection, &project, mailbox, &driver);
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
                if current.runtime != lock.connection.runtime {
                    channel.release_replaced_runtime()?;
                    return Err(CliError::args(
                        "runtime replaced; select a new --project-connection directory",
                    ));
                }
                (lock.connection, false)
            } else {
                (new_connection(&window, &project, mailbox, &driver)?, true)
            };
            let channel = LiveChannel::new(&connection, &project, mailbox, &driver);
            let deadline = driver.now_millis() + input.timeout_ms;
            if binding {
                let entry = submit(&channel, &driver, Operation::Bind, deadline, cancelled)?;
                if journal_status(&entry).is_some() {
                    return Ok(Transaction::Current(entry));
                }
            }
            submit(&channel, &driver, operation, deadline, cancelled).map(Transaction::Current)
        })
    }

    fn new_connection(
        window: &WindowIdentity,
        project: &Path,
        mailbox: &MemoryMailbox<'_>,
        driver: &WindowsInputDriver,
    ) -> Result<Connection> {
        let sample = mailbox
            .input()?
            .ok_or_else(|| pending("fresh INPUT unavailable; check live doctor"))?;
        if sample.schema != SCHEMA || !sample.fresh_at(driver.now_millis()) || sample.input_blocked
        {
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
            let saved: JournalSnapshot = read_json(&journal_path)?;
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

    fn submit(
        channel: &LiveChannel<'_, WindowsInputDriver>,
        driver: &WindowsInputDriver,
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
                    "reason": "", "bindings": {"wake": "CTRL-ALT-F12", "reload": "CTRL-ALT-F11"}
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
        let entry = entry("submitted");
        let path = project_connection.join("journal.json");
        let snapshot =
            json!({"connection": connection, "entries": {(entry.ticket.as_str()): entry}});
        std::fs::write(&path, snapshot.to_string()).unwrap();
        let driver = MockInputDriver::new(connection.window.clone(), 1000);
        let result = recover_with(
            RecoverInput {
                project_connection,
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
}
