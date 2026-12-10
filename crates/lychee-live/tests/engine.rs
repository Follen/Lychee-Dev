mod support;

use lychee_live::{
    channel::LiveChannel,
    delivery::ManagedInstallation,
    desktop::{InputDriver, MockInputDriver},
    doctor::{
        Discovery, DoctorRequest, DoctorTarget, Inventory, Owner, ProcessImage, Severity, doctor,
    },
    journal::{IntentState, NotSentCode},
    memory::locate_mailbox,
    protocol::{
        AllowedKeyAction, Bootstrap, Connection, Diagnostic, InputSample, Mailbox, MailboxState,
        Operation, Receipt, ReceiptHead, ReceiptState, Request, Token, WindowIdentity,
    },
};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::PathBuf,
    process::Command,
    time::Duration,
};
use support::{BASE, Fixture, IMAGE_SIZE, ROOT, sample, state, token};
use tempfile::TempDir;

struct DiscoveryFixture {
    window: WindowIdentity,
    alive: Cell<bool>,
    image_read: Cell<usize>,
}

impl Discovery for DiscoveryFixture {
    fn inventory(&self) -> io::Result<Inventory> {
        Ok(Inventory {
            installations: vec![self.window.installation.clone()],
            windows: self
                .alive
                .get()
                .then(|| self.window.clone())
                .into_iter()
                .collect(),
        })
    }
    fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
        if self.alive.get() && target == &self.window {
            Ok(())
        } else {
            Err(io::Error::other("original fixture process unavailable"))
        }
    }
    fn process_alive(&self, target: &WindowIdentity) -> io::Result<bool> {
        Ok(target == &self.window && self.alive.get())
    }
    fn image(&self, _target: &WindowIdentity) -> io::Result<ProcessImage> {
        self.image_read.set(self.image_read.get() + 1);
        let mut fixture = Fixture::new();
        let mut input = sample();
        input.input_blocked = true;
        input.reason = "input_combat_lockdown".into();
        fixture.mailbox(ROOT, &input, &state(true), None);
        Ok(ProcessImage {
            memory: Box::new(fixture.memory),
            base: BASE,
            size: IMAGE_SIZE,
        })
    }
    fn now_millis(&self) -> u64 {
        1000
    }
}

struct Environment {
    _dir: TempDir,
    discovery: DiscoveryFixture,
    connection: Connection,
    project: PathBuf,
    input: MockInputDriver,
}

impl Environment {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let installation = dir.path().join("fixture").join("_retail_");
        fs::create_dir_all(&installation).unwrap();
        let window = WindowIdentity {
            executable: installation.join("Wow.exe"),
            installation,
            pid: 4242,
            hwnd: 12345,
            creation_time: 99,
        };
        let connection = Connection {
            window: window.clone(),
            runtime: token(1),
            owner: token(2),
            fence: 1,
            guid: "Player-1".into(),
            build: "42".into(),
        };
        Self {
            project: dir.path().join("CON-fixture"),
            _dir: dir,
            discovery: DiscoveryFixture {
                window: window.clone(),
                alive: Cell::new(true),
                image_read: Cell::new(0),
            },
            connection,
            input: MockInputDriver::new(window, 1000),
        }
    }
    fn install(&self) {
        let repaired = doctor(&self.discovery, &self.request(true));
        assert!(repaired.addon_repaired, "{:?}", repaired.checks);
        assert_eq!(repaired.repaired_slots.len(), 128);
        assert_eq!(
            repaired.user_action.as_deref(),
            Some("manual_reload_required")
        );
    }
    fn request(&self, fix: bool) -> DoctorRequest {
        DoctorRequest {
            target: Some(DoctorTarget {
                installation: self.connection.window.installation.clone(),
                window: Some(self.connection.window.clone()),
            }),
            fix,
            project_connection: None,
        }
    }
    fn channel<'a>(&'a self, mailbox: &'a dyn Mailbox) -> LiveChannel<'a, MockInputDriver> {
        LiveChannel::new(&self.connection, &self.project, mailbox, &self.input)
    }
    fn payload(&self, index: usize) -> PathBuf {
        self.connection.window.installation.join(format!(
            "Interface/AddOns/Lychee Dev Slot {index:02}/Payload.lua"
        ))
    }
    fn installation(&self) -> ManagedInstallation {
        ManagedInstallation::new(&self.connection.window.installation).unwrap()
    }
}

struct MailboxFixture<'a> {
    clock: &'a MockInputDriver,
    sample: RefCell<InputSample>,
    receipt: RefCell<Option<Receipt>>,
    stale: Cell<bool>,
    receipt_error: Cell<bool>,
    input_reads: Cell<usize>,
}

impl<'a> MailboxFixture<'a> {
    fn new(clock: &'a MockInputDriver) -> Self {
        Self {
            clock,
            sample: RefCell::new(sample()),
            receipt: RefCell::new(None),
            stale: Cell::new(false),
            receipt_error: Cell::new(false),
            input_reads: Cell::new(0),
        }
    }
    fn complete(&self, ticket: &Token) {
        self.set_head(
            ticket,
            ReceiptState::Reported,
            Some(json!({"ok":true,"result":42})),
        );
    }
    fn set_head(&self, ticket: &Token, state: ReceiptState, report: Option<serde_json::Value>) {
        let mut sample = self.sample.borrow_mut();
        self.receipt.replace(Some(Receipt {
            head: ReceiptHead {
                runtime: sample.runtime.clone(),
                ticket: ticket.clone(),
                owner: sample.owner.clone(),
                fence: sample.fence,
                state,
                reason: None,
                report_bytes: None,
                report_checksum: None,
            },
            report,
        }));
        sample.next_slot += 1;
        sample.next_challenge = token(u64::from(sample.next_slot) + 100);
    }
}

impl Mailbox for MailboxFixture<'_> {
    fn input(&self) -> io::Result<Option<InputSample>> {
        self.input_reads.set(self.input_reads.get() + 1);
        let mut sample = self.sample.borrow().clone();
        if !self.stale.get() {
            sample.sample_millis = self.clock.now_millis()
        }
        Ok(Some(sample))
    }
    fn receipt(&self, _runtime: &Token, _ticket: &Token) -> io::Result<Option<Receipt>> {
        if self.receipt_error.get() {
            return Err(io::Error::other("mailbox unavailable"));
        }
        Ok(self.receipt.borrow().clone())
    }
    fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
        Ok(None)
    }
    fn state(&self) -> io::Result<Option<MailboxState>> {
        Ok(Some(state(false)))
    }
    fn errors(&self) -> io::Result<Vec<Diagnostic>> {
        Ok(Vec::new())
    }
    fn events(&self) -> io::Result<Vec<Diagnostic>> {
        Ok(Vec::new())
    }
}

#[test]
fn audit_lost_or_corrupt_locked_journal_blocks_replay() {
    for corrupt in [false, true] {
        let env = Environment::new();
        env.install();
        let mailbox = MailboxFixture::new(&env.input);
        let channel = env.channel(&mailbox);
        let request = run(9, 4000);
        channel.submit(&request, &|| false).unwrap();
        mailbox.complete(&request.ticket);
        channel.resume(&request.ticket).unwrap();
        let lock = env.installation().connection_lock().unwrap().unwrap();
        let journal = env.project.join("journal.json");
        if corrupt {
            fs::write(&journal, b"{").unwrap();
        } else {
            fs::remove_file(&journal).unwrap();
        }

        for error in [
            channel.submit(&request, &|| false).unwrap_err(),
            channel.resume(&request.ticket).unwrap_err(),
        ] {
            assert!(error.to_string().contains("journal recovery"), "{error}");
        }
        assert_eq!(env.input.events().len(), 6);
        assert!(env.installation().slots().unwrap().occupied.is_empty());
        assert_eq!(env.installation().connection_lock().unwrap(), Some(lock));
        assert_eq!(
            fs::read(&journal).ok().as_deref(),
            corrupt.then_some(&b"{"[..])
        );
    }
}

#[test]
fn audit_input_that_ages_after_quiet_wait_never_publishes() {
    let env = Environment::new();
    env.install();
    for (ticket, reads_before_aging) in [(9, 1), (10, 2)] {
        let mailbox = MailboxFixture::new(&env.input);
        mailbox.stale.set(true);
        mailbox.sample.borrow_mut().sample_millis = env.input.now_millis() + 500;
        let aged = Cell::new(false);
        let result = env
            .channel(&mailbox)
            .submit(&run(ticket, env.input.now_millis() + 2000), &|| {
                if mailbox.input_reads.get() >= reads_before_aging && !aged.replace(true) {
                    env.input.wait(Duration::from_millis(501));
                }
                false
            })
            .unwrap();
        assert!(aged.get());
        assert_eq!(result.not_sent_code, Some(NotSentCode::Pending));
        assert!(env.installation().slots().unwrap().occupied.is_empty());
        assert!(env.installation().connection_lock().unwrap().is_none());
        assert!(env.input.events().is_empty());
        assert_eq!(result.state, IntentState::NotSent);
    }
}

#[test]
fn audit_reload_recovers_when_original_receipt_disappears_with_runtime() {
    let env = Environment::new();
    env.install();
    let original = MailboxFixture::new(&env.input);
    let request = Request {
        ticket: token(9),
        deadline_millis: 3000,
        operation: Operation::Reload,
    };
    assert_eq!(
        env.channel(&original)
            .submit(&request, &|| false)
            .unwrap()
            .state,
        IntentState::Submitted
    );
    let replacement = token(5);
    let fresh = InputSample {
        runtime: replacement.clone(),
        sample_millis: env.input.now_millis(),
        owner: String::new(),
        fence: 0,
        ..sample()
    };
    let current = MailboxState {
        runtime: replacement.clone(),
        owner: String::new(),
        fence: 0,
        ..state(false)
    };
    // A fresh replacement alone could be an unrelated manual reload.
    let mut manual = Fixture::new();
    manual.mailbox(ROOT, &fresh, &current, None);
    let manual_mailbox = locate_mailbox(&manual.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    assert_eq!(
        env.channel(&manual_mailbox)
            .resume(&request.ticket)
            .unwrap()
            .state,
        IntentState::Submitted
    );
    original.set_head(&request.ticket, ReceiptState::ReloadAccepted, None);
    let accepted = env.channel(&original).resume(&request.ticket).unwrap();
    assert_eq!(accepted.state, IntentState::Submitted);
    assert_eq!(
        accepted.receipt.unwrap().head.state,
        ReceiptState::ReloadAccepted
    );
    for rejected in [
        InputSample {
            sample_millis: fresh.sample_millis - 501,
            ..fresh.clone()
        },
        InputSample {
            guid: "Different player".into(),
            ..fresh.clone()
        },
    ] {
        let mut fixture = Fixture::new();
        fixture.mailbox(ROOT, &rejected, &current, None);
        let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
            .unwrap()
            .mailbox
            .unwrap();
        let entry = env.channel(&mailbox).resume(&request.ticket).unwrap();
        assert_eq!(entry.state, IntentState::Submitted);
        assert!(entry.recovery_evidence.is_none());
    }
    let mut fixture = Fixture::new();
    fixture.mailbox(ROOT, &fresh, &current, None);
    let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let channel = env.channel(&mailbox);
    let result = channel.resume(&request.ticket).unwrap();
    assert_eq!(result.state, IntentState::Done);
    assert_eq!(
        serde_json::to_value(&result).unwrap()["recovery_evidence"],
        json!({
            "kind": "runtime_replaced", "runtime": replacement
        })
    );
    assert!(result.receipt.is_none());
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert!(channel.submit(&request, &|| false).is_err());
    assert_eq!(env.input.events().len(), 6);
    channel.release_replaced_runtime().unwrap();
}

#[test]
fn audit_pre_send_failure_keeps_only_preexisting_lock_and_leaves_slot_repairable() {
    for existing in [false, true] {
        for bad_identity in [false, true] {
            let env = Environment::new();
            env.install();
            let mailbox = MailboxFixture::new(&env.input);
            let channel = env.channel(&mailbox);
            let index = if existing {
                let prior = run(8, 4000);
                channel.submit(&prior, &|| false).unwrap();
                mailbox.complete(&prior.ticket);
                channel.resume(&prior.ticket).unwrap();
                2
            } else {
                1
            };
            let before = env.installation().connection_lock().unwrap();
            let messages = env.input.events().len();
            if bad_identity {
                mailbox.sample.borrow_mut().guid = "Wrong player".into();
            } else {
                fs::write(env.payload(index).with_file_name("Loader.lua"), b"damaged").unwrap();
            }
            let result = channel.submit(&run(9, 4000), &|| false).unwrap();
            assert_eq!(result.state, IntentState::NotSent);
            assert_eq!(env.input.events().len(), messages);
            assert_eq!(env.installation().connection_lock().unwrap(), before);
            assert!(env.installation().slots().unwrap().occupied.is_empty());
            if !bad_identity && !existing {
                let repaired = doctor(&env.discovery, &env.request(true));
                assert_eq!(repaired.repaired_slots, [1]);
            }
        }
    }
}

#[test]
fn audit_running_receipt_expires_and_cannot_be_replayed() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let channel = env.channel(&mailbox);
    let request = run(9, 2500);
    channel.submit(&request, &|| false).unwrap();
    mailbox.set_head(&request.ticket, ReceiptState::Running, None);
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Submitted
    );
    env.input.wait(Duration::from_secs(1));
    let expired = channel.resume(&request.ticket).unwrap();
    assert_eq!(expired.state, IntentState::Expired);
    assert_ne!(
        expired.receipt.map(|receipt| receipt.head.state),
        Some(ReceiptState::Reported)
    );
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert!(channel.submit(&run(9, 4000), &|| false).is_err());
    assert_eq!(env.input.events().len(), 6);
    assert_eq!(
        channel.submit(&run(10, 4000), &|| false).unwrap().state,
        IntentState::Submitted
    );
}

#[test]
fn audit_doctor_preserves_unrelated_directory_at_old_staging_name() {
    let env = Environment::new();
    let install = env.installation();
    let stage = install.addons().join(".lychee-live-next-Lychee Dev");
    fs::create_dir_all(&stage).unwrap();
    let marker = stage.join("my-file.txt");
    fs::write(&marker, b"keep me").unwrap();
    let report = doctor(&env.discovery, &env.request(true));
    assert!(report.addon_repaired, "{:?}", report.checks);
    assert_eq!(fs::read(marker).unwrap(), b"keep me");
    assert!(install.addon_current().unwrap());
}

#[test]
fn audit_doctor_reports_unmanaged_addon_as_user_action() {
    let env = Environment::new();
    let install = env.installation();
    let addon = install.addons().join("Lychee Dev");
    fs::create_dir_all(&addon).unwrap();
    fs::write(addon.join("my-file.txt"), b"keep me").unwrap();
    let report = doctor(&env.discovery, &env.request(false));
    let check = report.checks.iter().find(|c| c.check == "addon").unwrap();
    assert_eq!(check.owner, Owner::UserAction);
    assert_eq!(check.action_code, "unmanaged_addon_conflict");
    let shown = addon.to_str().unwrap();
    assert!(
        check
            .detail
            .contains(shown.strip_prefix(r"\\?\").unwrap_or(shown))
    );
    assert!(check.user_instruction.is_some());
    assert!(check.suggested_command.is_none());
    let repaired = doctor(&env.discovery, &env.request(true));
    assert_eq!(
        repaired.user_action.as_deref(),
        Some("unmanaged_addon_conflict")
    );
    assert_eq!(fs::read(addon.join("my-file.txt")).unwrap(), b"keep me");
}

fn run(ticket: u64, deadline: u64) -> Request {
    Request {
        ticket: token(ticket),
        deadline_millis: deadline,
        operation: Operation::Run {
            code: "return 42".into(),
            budget: 10,
        },
    }
}

#[test]
fn quiet_abort_writes_no_slot_and_can_retry_the_original_ticket() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let channel = env.channel(&mailbox);
    env.input.set_physical_key_down(true);
    let request = run(9, 3000);
    let result = channel
        .submit(&request, &|| env.input.now_millis() >= 1580)
        .unwrap();
    assert_eq!(result.state, IntentState::NotSent);
    assert!(!env.input.hook_installed());
    assert!(env.input.events().is_empty());
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    env.input.set_physical_key_down(false);
    assert!(env.input.now_millis() >= 1580);
    let result = channel.submit(&request, &|| false).unwrap();
    assert_eq!(result.state, IntentState::Submitted);
    assert!(env.input.now_millis() >= 2080);
    assert_eq!(env.installation().slots().unwrap().occupied, [1]);
}

#[test]
fn stale_input_times_out_before_publication() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    mailbox.stale.set(true);
    mailbox.sample.borrow_mut().sample_millis = 500;
    let result = env
        .channel(&mailbox)
        .submit(&run(9, 1700), &|| false)
        .unwrap();
    assert_eq!(result.state, IntentState::NotSent);
    assert!(env.input.events().is_empty());
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert!(!env.input.hook_installed());
}

#[test]
fn submitted_ticket_is_serialized_persisted_and_never_replayed() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 4000);
    assert_eq!(
        env.channel(&mailbox)
            .submit(&request, &|| false)
            .unwrap()
            .state,
        IntentState::Submitted
    );
    assert_eq!(env.input.events().len(), 6);
    let resumed_channel = env.channel(&mailbox);
    assert!(resumed_channel.submit(&request, &|| false).is_err());
    assert!(resumed_channel.submit(&run(10, 4000), &|| false).is_err());
    mailbox.complete(&request.ticket);
    assert_eq!(
        resumed_channel.resume(&request.ticket).unwrap().state,
        IntentState::Done
    );
    assert!(resumed_channel.submit(&request, &|| false).is_err());
    assert_eq!(env.input.events().len(), 6);
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    resumed_channel.submit(&run(10, 4000), &|| false).unwrap();
    let next_payload = fs::read_to_string(env.payload(2)).unwrap();
    assert!(next_payload.contains(&format!("ackTicket=\"{}\"", request.ticket.as_str())));
    assert_eq!(env.input.events().len(), 12);
    assert!(
        env.input
            .events()
            .iter()
            .all(|event| event.action == AllowedKeyAction::Wake
                && matches!(event.key, 0x11 | 0x12 | 0x7b))
    );
    assert_eq!(env.input.keys_down(), 0);
    assert!(!env.input.hook_installed());
}

#[test]
fn crash_in_sending_recovers_as_uncertain_and_never_emits_again() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 2500);
    let journal_path = env.project.join("journal.json");
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.channel(&mailbox).submit(&request, &|| {
            assert!(env.input.events().is_empty());
            if fs::read(env.payload(1))
                .unwrap()
                .starts_with(b"LycheeDevSlotEnvelope = {")
            {
                assert!(
                    fs::read(&journal_path)
                        .unwrap()
                        .windows(9)
                        .any(|window| window == b"\"sending\"")
                );
                panic!("simulated interruption after publication");
            }
            false
        })
    }));
    assert!(result.is_err());
    assert_eq!(env.installation().slots().unwrap().occupied, [1]);
    let channel = env.channel(&mailbox);
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Uncertain
    );
    assert!(channel.submit(&run(10, 4000), &|| false).is_err());
    env.input.wait(Duration::from_secs(2));
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Expired
    );
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert!(env.input.events().is_empty());
    assert!(!env.input.hook_installed());
}

#[test]
fn midway_input_failure_and_cancellation_release_keys_and_hook() {
    for inject_failure in [false, true] {
        let env = Environment::new();
        env.install();
        let mailbox = MailboxFixture::new(&env.input);
        let request = run(9, 4000);
        if inject_failure {
            env.input.fail_next_send_after(2);
        }
        let cancel = || !inject_failure && env.input.keys_down() == 2;
        let channel = env.channel(&mailbox);
        let result = channel.submit(&request, &cancel).unwrap();
        assert_eq!(result.state, IntentState::Uncertain);
        assert_eq!(env.input.events().len(), 4);
        assert_eq!(env.input.keys_down(), 0);
        assert!(!env.input.hook_installed());
        assert!(channel.submit(&request, &|| false).is_err());
        mailbox.complete(&request.ticket);
        assert_eq!(
            channel.resume(&request.ticket).unwrap().state,
            IntentState::Done
        );
        assert_eq!(env.input.events().len(), 4);
    }
}

#[test]
fn doctor_checks_disk_and_memory_and_preserves_active_connection_and_report() {
    let env = Environment::new();
    assert_eq!(
        doctor(&env.discovery, &DoctorRequest::default())
            .inventory
            .windows
            .as_slice(),
        std::slice::from_ref(&env.connection.window)
    );
    assert!(
        !env.connection
            .window
            .installation
            .join("Interface")
            .exists()
    );
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 4000);
    let channel = env.channel(&mailbox);
    channel.submit(&request, &|| false).unwrap();
    mailbox.complete(&request.ticket);
    fs::remove_file(env.payload(2).with_file_name("Loader.lua")).unwrap();
    let expected_lock = env.installation().connection_lock().unwrap();
    let journal = fs::read(env.project.join("journal.json")).unwrap();
    let occupied = fs::read(env.payload(1)).unwrap();
    let check = doctor(&env.discovery, &env.request(true));
    assert!(check.repaired_slots.is_empty());
    assert!(!check.zombie_lock_cleared);
    for name in [
        "addon",
        "slots",
        "connection_lock",
        "window",
        "memory_locator",
        "bootstrap",
        "protocol",
        "bindings",
        "input",
        "callback_errors",
        "callback_events",
    ] {
        assert!(
            check.checks.iter().any(|check| check.check == name),
            "missing {name}"
        );
    }
    assert!(
        check
            .checks
            .iter()
            .any(|check| check.action_code == "active_foreign_owner"
                && check.owner == Owner::UserAction
                && check.severity == Severity::Blocker)
    );
    assert!(
        check
            .checks
            .iter()
            .any(|check| check.action_code == "in_combat")
    );
    assert_eq!(check.windows[0].errors[0].reason, "fixture_error");
    assert_eq!(env.installation().connection_lock().unwrap(), expected_lock);
    assert_eq!(fs::read(env.project.join("journal.json")).unwrap(), journal);
    assert_eq!(fs::read(env.payload(1)).unwrap(), occupied);
    assert_eq!(
        channel
            .resume(&request.ticket)
            .unwrap()
            .receipt
            .unwrap()
            .report,
        Some(json!({"ok":true,"result":42}))
    );
    assert_eq!(env.input.events().len(), 6);
    env.discovery.alive.set(false);
    let journal = fs::read(env.project.join("journal.json")).unwrap();
    let check = doctor(&env.discovery, &env.request(true));
    assert!(check.zombie_lock_cleared);
    assert_eq!(check.repaired_slots, [2]);
    assert_eq!(fs::read(env.project.join("journal.json")).unwrap(), journal);
    assert!(env.installation().connection_lock().unwrap().is_none());
}

#[test]
fn bridge_lua_51_exercises_challenge_rotation_and_rings() {
    run_lua_suite("bridge.lua");
}

#[test]
fn bridge_and_workbench_counterexamples_lua_51() {
    run_lua_suite("counterexamples.lua");
}

fn run_lua_suite(script: &str) {
    let crate_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new("lua")
        .arg(crate_path.join("tests").join(script))
        .arg(crate_path.join("../../addon/Bridge"))
        .output()
        .expect("Lua 5.1 required for offline Bridge tests");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn combat_observation_never_changes_files_or_emits_input() {
    let env = Environment::new();
    env.install();
    let image = env.discovery.image(&env.connection.window).unwrap();
    let located = locate_mailbox(image.memory.as_ref(), image.base, image.size).unwrap();
    let observation = located.mailbox.unwrap().observe().unwrap();
    assert!(observation.state.in_combat);
    assert_eq!(observation.errors.len(), 1);
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert!(env.installation().connection_lock().unwrap().is_none());
    assert!(env.input.events().is_empty());
    assert!(!env.input.hook_installed());
}

#[test]
fn published_slot_roundtrips_through_lua_and_named_memory() {
    let env = Environment::new();
    env.install();
    let before = MailboxFixture::new(&env.input);
    before.sample.borrow_mut().next_slot = 2;
    before.sample.borrow_mut().next_challenge = token(2);
    let result = "Lua's \"result\"\nمرحبا";
    let request = Request {
        ticket: token(9),
        deadline_millis: 4000,
        operation: Operation::Run {
            code: format!("return {result:?}"),
            budget: 10,
        },
    };
    assert_eq!(
        env.channel(&before)
            .submit(&request, &|| false)
            .unwrap()
            .state,
        IntentState::Submitted
    );
    assert_eq!(env.installation().slots().unwrap().occupied, [2]);
    assert_eq!(env.input.events().len(), 6);
    let crate_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let head = env.project.join("head.fixture");
    let body = env.project.join("body.fixture");
    let output = Command::new("lua")
        .arg(crate_path.join("tests/slot_roundtrip.lua"))
        .arg(crate_path.join("../../addon/Bridge"))
        .arg(env.payload(2))
        .arg(&head)
        .arg(&body)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut fixture = Fixture::new();
    fixture.mailbox(
        ROOT,
        &sample(),
        &state(false),
        Some((
            &request.ticket,
            fs::read(head).unwrap(),
            fs::read(body).unwrap(),
        )),
    );
    let reader = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let entry = env.channel(&reader).resume(&request.ticket).unwrap();
    assert_eq!(entry.state, IntentState::Done);
    assert_eq!(
        entry.receipt.unwrap().report,
        Some(json!({"ok":true,"resourcesReleased":true,"result":result}))
    );
    assert!(env.installation().slots().unwrap().occupied.is_empty());
}

#[test]
fn competition_during_quiet_wait_cannot_publish_or_repair() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 3000);
    let channel = env.channel(&mailbox);
    let tried = Cell::new(false);
    let submitted = channel
        .submit(&request, &|| {
            if !tried.replace(true) {
                assert!(
                    env.channel(&mailbox)
                        .submit(&run(10, 3000), &|| false)
                        .is_err()
                );
                let report = doctor(&env.discovery, &env.request(true));
                assert!(!report.zombie_lock_cleared);
                assert!(report.repaired_slots.is_empty());
                assert!(env.installation().slots().unwrap().occupied.is_empty());
            }
            false
        })
        .unwrap();
    assert!(tried.get());
    assert_eq!(submitted.state, IntentState::Submitted);
    assert_eq!(env.input.events().len(), 6);
}

#[test]
fn reload_uses_its_effective_chord_and_exact_ticket() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = Request {
        ticket: token(9),
        deadline_millis: 3000,
        operation: Operation::Reload,
    };
    let channel = env.channel(&mailbox);
    assert_eq!(
        channel.submit(&request, &|| false).unwrap().state,
        IntentState::Submitted
    );
    assert_eq!(env.input.events().len(), 6);
    assert!(
        env.input
            .events()
            .iter()
            .all(|event| event.action == AllowedKeyAction::Reload
                && matches!(event.key, 0x11 | 0x12 | 0x7a))
    );
    mailbox.set_head(&token(8), ReceiptState::ReloadAccepted, None);
    assert!(channel.resume(&request.ticket).is_err());
    mailbox.set_head(&request.ticket, ReceiptState::ReloadAccepted, None);
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Submitted
    );
    assert_eq!(env.installation().slots().unwrap().occupied, [1]);
    env.input.wait(Duration::from_secs(3));
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Expired
    );
    assert!(env.installation().slots().unwrap().occupied.is_empty());
}

#[test]
fn automatic_dead_connection_release_requires_settled_matching_journal() {
    use lychee_live::doctor::release_dead_connection;
    let env = Environment::new();
    env.install();
    let install = env.installation();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 4000);
    env.channel(&mailbox).submit(&request, &|| false).unwrap();
    let lock = install.connection_lock().unwrap().unwrap();
    let path = env.project.join("journal.json");
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    env.discovery.alive.set(false);
    fs::remove_file(&path).unwrap();
    assert!(release_dead_connection(&env.discovery, &install, &lock).is_err());
    for state in [
        "submitted",
        "uncertain",
        "waiting",
        "sending",
        "done",
        "expired",
    ] {
        snapshot["entries"][request.ticket.as_str()]["state"] = json!(state);
        // Terminal cases still own the published slot.
        fs::write(&path, snapshot.to_string()).unwrap();
        assert!(
            release_dead_connection(&env.discovery, &install, &lock).is_err(),
            "{state}"
        );
        assert_eq!(install.connection_lock().unwrap().as_ref(), Some(&lock));
    }
    snapshot["entries"][request.ticket.as_str()]["slot"] = json!(null);
    snapshot["connection"]["owner"] = json!(token(7));
    fs::write(&path, snapshot.to_string()).unwrap();
    assert!(release_dead_connection(&env.discovery, &install, &lock).is_err());
    snapshot["connection"] = json!(lock.connection);
    fs::write(&path, snapshot.to_string()).unwrap();
    let mut other = lock.clone();
    other.connection.owner = token(7);
    assert!(release_dead_connection(&env.discovery, &install, &other).is_err());
    env.discovery.alive.set(true);
    assert!(release_dead_connection(&env.discovery, &install, &lock).is_err());
    env.discovery.alive.set(false);
    release_dead_connection(&env.discovery, &install, &lock).unwrap();
    assert!(install.connection_lock().unwrap().is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), snapshot.to_string());
}

#[test]
fn doctor_settles_dead_runtime_tickets_and_retires_their_slots() {
    for state in ["sending", "submitted", "uncertain"] {
        let env = Environment::new();
        env.install();
        let mailbox = MailboxFixture::new(&env.input);
        let request = run(9, 4000);
        env.channel(&mailbox).submit(&request, &|| false).unwrap();
        let path = env.project.join("journal.json");
        let mut snapshot: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        snapshot["entries"][request.ticket.as_str()]["state"] = json!(state);
        fs::write(&path, snapshot.to_string()).unwrap();
        assert_eq!(env.installation().slots().unwrap().occupied, [1]);
        env.discovery.alive.set(false);
        let repaired = doctor(&env.discovery, &env.request(true));
        assert!(repaired.zombie_lock_cleared);
        assert!(env.installation().slots().unwrap().occupied.is_empty());
        let entry = env
            .channel(&mailbox)
            .journal_entry(&request.ticket)
            .unwrap();
        assert_eq!(entry.state, IntentState::Expired);
        assert!(!entry.needs_cleanup() && entry.cleanup_error.is_none());
        assert_eq!(env.input.events().len(), 6);
    }
}

#[test]
fn doctor_without_journal_retires_only_slots_matching_the_dead_owner() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    env.channel(&mailbox)
        .submit(&run(9, 4000), &|| false)
        .unwrap();
    let payload = fs::read_to_string(env.payload(1)).unwrap();
    let foreign = payload
        .replace("index=1,", "index=2,")
        .replace(env.connection.owner.as_str(), token(55).as_str());
    fs::write(env.payload(2), &foreign).unwrap();
    fs::remove_file(env.project.join("journal.json")).unwrap();
    env.discovery.alive.set(false);
    assert!(doctor(&env.discovery, &env.request(true)).zombie_lock_cleared);
    assert_eq!(env.installation().slots().unwrap().occupied, [2]);
    assert_eq!(fs::read_to_string(env.payload(2)).unwrap(), foreign);
}

#[test]
fn expired_initial_bind_with_unreadable_receipts_allows_a_new_bind() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    mailbox.sample.borrow_mut().owner.clear();
    mailbox.sample.borrow_mut().fence = 0;
    let channel = env.channel(&mailbox);
    let request = Request {
        operation: Operation::Bind,
        ..run(9, 2000)
    };
    channel.submit(&request, &|| false).unwrap();
    mailbox.receipt_error.set(true);
    assert!(channel.resume(&request.ticket).is_err());
    env.input.wait(Duration::from_secs(2));
    let expired = channel.resume(&request.ticket).unwrap();
    assert_eq!(expired.state, IntentState::Expired);
    assert!(!expired.needs_cleanup());
    assert!(expired.reason.unwrap().contains("mailbox unavailable"));
    let retry = Request {
        operation: Operation::Bind,
        ..run(10, 5000)
    };
    assert_eq!(
        channel.submit(&retry, &|| false).unwrap().state,
        IntentState::Submitted
    );
    assert_eq!(
        channel.journal_entry(&request.ticket).unwrap().state,
        IntentState::Expired
    );
}

#[test]
fn desktop_release_failure_survives_successful_addon_readback() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let channel = env.channel(&mailbox);
    let request = run(9, 4000);
    env.input.fail_key_releases(true);
    let uncertain = channel.submit(&request, &|| false).unwrap();
    assert_eq!(uncertain.state, IntentState::Uncertain);
    assert_eq!(uncertain.resources_released, Some(false));
    mailbox.complete(&request.ticket);
    let entry = channel.resume(&request.ticket).unwrap();
    assert_eq!(entry.state, IntentState::Done);
    assert_eq!(entry.resources_released, Some(false));
    assert_eq!(channel.journal_entry(&request.ticket).unwrap(), entry);
}

#[test]
fn upgrade_repairs_managed_payload_and_retires_excess_slots() {
    let env = Environment::new();
    env.install();
    let install = env.installation();
    let addons = install.addons();
    let source = env.payload(128).parent().unwrap().to_path_buf();
    let extra = addons.join("Lychee Dev Slot 129");
    fs::create_dir(&extra).unwrap();
    for (old, new) in [
        ("Lychee Dev Slot 128.toc", "Lychee Dev Slot 129.toc"),
        ("Loader.lua", "Loader.lua"),
    ] {
        let bytes = fs::read_to_string(source.join(old))
            .unwrap()
            .replace("128", "129");
        fs::write(extra.join(new), bytes).unwrap();
    }
    let foreign = addons.join("Lychee Dev Slot 130");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("user.txt"), "leave in place").unwrap();
    fs::write(addons.join("Lychee Dev/Bridge/SlotRuntime.lua"), "corrupt").unwrap();
    assert!(!install.addon_current().unwrap());
    assert_eq!(install.slots().unwrap().excess_managed, [129]);
    let repaired = doctor(&env.discovery, &env.request(true));
    assert!(repaired.addon_repaired);
    assert_eq!(repaired.retired_slots, [129]);
    assert!(install.addon_current().unwrap());
    assert_eq!(install.slots().unwrap().valid, 128);
    assert!(!extra.exists());
    assert_eq!(
        fs::read_to_string(foreign.join("user.txt")).unwrap(),
        "leave in place"
    );
}

#[test]
fn replacement_runtime_releases_original_owner_only_after_recovery() {
    let env = Environment::new();
    env.install();
    let original = MailboxFixture::new(&env.input);
    let request = run(9, 2000);
    env.channel(&original).submit(&request, &|| false).unwrap();
    assert!(env.channel(&original).release_replaced_runtime().is_err());
    let mut fixture = Fixture::new();
    let state = MailboxState {
        runtime: token(5),
        guid: "Player-2".into(),
        ..state(false)
    };
    fixture.mailbox(ROOT, &sample(), &state, None);
    let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let channel = env.channel(&mailbox);
    assert!(channel.release_replaced_runtime().is_err());
    env.input.wait(Duration::from_secs(1));
    assert_eq!(
        channel.resume(&request.ticket).unwrap().state,
        IntentState::Expired
    );
    channel.release_replaced_runtime().unwrap();
    assert!(env.installation().connection_lock().unwrap().is_none());
    assert_eq!(
        channel.journal_entry(&request.ticket).unwrap().state,
        IntentState::Expired
    );
}

#[test]
fn interrupted_terminal_cleanup_retires_only_the_original_payload() {
    for overwritten in [false, true] {
        let env = Environment::new();
        env.install();
        let mailbox = MailboxFixture::new(&env.input);
        let channel = env.channel(&mailbox);
        let request = run(9, 4000);
        channel.submit(&request, &|| false).unwrap();
        let path = env.project.join("journal.json");
        let mut snapshot: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let entry = &mut snapshot["entries"][request.ticket.as_str()];
        entry["state"] = json!("done");
        mailbox.complete(&request.ticket);
        entry["receipt"] = json!(*mailbox.receipt.borrow());
        fs::write(path, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        if overwritten {
            fs::write(env.payload(1), b"foreign payload").unwrap();
        }
        let interrupted = channel.journal_entry(&request.ticket).unwrap();
        assert!(interrupted.needs_cleanup() && interrupted.cleanup_error.is_none());
        assert!(channel.submit(&run(10, 4000), &|| false).is_err());
        let release_error = channel.release_replaced_runtime().unwrap_err();
        assert!(release_error.to_string().contains("pending slot cleanup"));
        let completed = channel.resume(&request.ticket).unwrap();
        assert!(!completed.needs_cleanup());
        assert_eq!(completed.receipt, interrupted.receipt);
        assert_eq!(
            fs::read(env.payload(1)).unwrap(),
            if overwritten {
                b"foreign payload".as_slice()
            } else {
                b"LycheeDevSlotEnvelope = nil\n"
            }
        );
        assert_eq!(env.input.events().len(), 6);
    }
}

#[test]
fn cleanup_failure_preserves_report_blocks_next_run_and_unblocks_after_reload() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let channel = env.channel(&mailbox);

    // 1. First probe completes with result=73, but in-game cleanup fails (resourcesReleased=false).
    let first = run(9, 4000);
    assert_eq!(
        channel.submit(&first, &|| false).unwrap().state,
        IntentState::Submitted
    );
    let failed_cleanup_report = json!({
        "ok": true,
        "result": 73,
        "resourcesReleased": false,
        "logs": ["listener leak simulated"],
    });
    let payload = serde_json::to_vec(&failed_cleanup_report).unwrap();
    *mailbox.receipt.borrow_mut() = Some(Receipt {
        head: ReceiptHead {
            runtime: token(1),
            ticket: first.ticket.clone(),
            owner: token(2).as_str().into(),
            fence: 1,
            state: ReceiptState::Reported,
            reason: None,
            report_bytes: Some(payload.len()),
            report_checksum: Some(support::checksum(&payload)),
        },
        report: Some(failed_cleanup_report.clone()),
    });
    let finished = channel.resume(&first.ticket).unwrap();
    assert_eq!(finished.state, IntentState::Done);
    assert_eq!(
        finished.receipt.as_ref().and_then(|r| r.report.as_ref()),
        Some(&failed_cleanup_report)
    );
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    let events_after_first = env.input.events().len();
    assert_eq!(events_after_first, 6);

    // 2. Next run is blocked BEFORE slot write or keypress; first probe's report stays intact.
    let blocked = channel.submit(&run(10, 4000), &|| false).unwrap_err();
    assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
    assert!(blocked.to_string().contains("reload"));
    assert_eq!(env.input.events().len(), events_after_first);
    assert!(env.installation().slots().unwrap().occupied.is_empty());
    assert_eq!(
        channel
            .journal_entry(&first.ticket)
            .unwrap()
            .receipt
            .unwrap()
            .report,
        Some(failed_cleanup_report.clone())
    );

    // 3. Reload remains allowed on the tainted connection and completes once a clean runtime appears.
    mailbox.sample.borrow_mut().next_slot = 2;
    mailbox.sample.borrow_mut().next_challenge = token(12);
    let reload = Request {
        ticket: token(11),
        deadline_millis: 4000,
        operation: Operation::Reload,
    };
    assert_eq!(
        channel.submit(&reload, &|| false).unwrap().state,
        IntentState::Submitted
    );
    *mailbox.receipt.borrow_mut() = Some(Receipt {
        head: ReceiptHead {
            runtime: token(1),
            ticket: reload.ticket.clone(),
            owner: token(2).as_str().into(),
            fence: 1,
            state: ReceiptState::ReloadAccepted,
            reason: None,
            report_bytes: None,
            report_checksum: None,
        },
        report: None,
    });
    assert_eq!(
        channel.resume(&reload.ticket).unwrap().state,
        IntentState::Submitted
    );
    let replacement = token(5);
    let fresh = InputSample {
        runtime: replacement.clone(),
        sample_millis: env.input.now_millis(),
        owner: String::new(),
        fence: 0,
        next_slot: 1,
        next_challenge: token(13),
        ..sample()
    };
    let clean_state = MailboxState {
        runtime: replacement.clone(),
        owner: String::new(),
        fence: 0,
        reload_required: false,
        ..state(false)
    };
    let mut reloaded_mem = Fixture::new();
    reloaded_mem.mailbox(ROOT, &fresh, &clean_state, None);
    let reloaded_mailbox = locate_mailbox(&reloaded_mem.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let reload_done = env
        .channel(&reloaded_mailbox)
        .resume(&reload.ticket)
        .unwrap();
    assert_eq!(reload_done.state, IntentState::Done);
    assert_eq!(
        reload_done.recovery_evidence,
        Some(lychee_live::journal::RecoveryEvidence::RuntimeReplaced {
            runtime: replacement.clone(),
        })
    );

    // 4. Release old runtime lock; old journal keeps probe 1's report and never re-runs it.
    env.channel(&reloaded_mailbox)
        .release_replaced_runtime()
        .unwrap();
    assert!(env.installation().connection_lock().unwrap().is_none());
    assert_eq!(
        channel
            .journal_entry(&first.ticket)
            .unwrap()
            .receipt
            .unwrap()
            .report,
        Some(failed_cleanup_report)
    );

    // 5. After reload, a new command on the clean replacement runtime runs normally.
    let next_connection = Connection {
        runtime: replacement.clone(),
        owner: token(6),
        fence: 1,
        ..env.connection.clone()
    };
    let next_project = env.project.parent().unwrap().join("project-reloaded");
    let next_mailbox = MailboxFixture::new(&env.input);
    next_mailbox.sample.borrow_mut().runtime = replacement;
    next_mailbox.sample.borrow_mut().owner = token(6).as_str().into();
    next_mailbox.sample.borrow_mut().next_slot = 1;
    next_mailbox.sample.borrow_mut().next_challenge = token(14);
    let next_channel = LiveChannel::new(&next_connection, &next_project, &next_mailbox, &env.input);
    let after_reload = run(15, 4000);
    assert_eq!(
        next_channel.submit(&after_reload, &|| false).unwrap().state,
        IntentState::Submitted
    );
}

#[test]
fn last_slot_is_reserved_for_reload_and_blocks_run_without_input() {
    let env = Environment::new();
    env.install();
    let mut at_last = Fixture::new();
    let last_sample = InputSample {
        next_slot: 128,
        sample_millis: env.input.now_millis(),
        ..sample()
    };
    let last_state = MailboxState {
        next_slot: 128,
        ..state(false)
    };
    at_last.mailbox(ROOT, &last_sample, &last_state, None);
    let mailbox = locate_mailbox(&at_last.memory, BASE, IMAGE_SIZE)
        .unwrap()
        .mailbox
        .unwrap();
    let channel = env.channel(&mailbox);

    // Run on slot 128 must be fast-blocked with 0 slots written and 0 keypresses.
    let blocked = channel.submit(&run(20, 4000), &|| false).unwrap_err();
    assert_eq!(blocked.kind(), io::ErrorKind::WouldBlock);
    assert!(blocked.to_string().contains("reload"));
    assert!(env.input.events().is_empty());
    assert!(env.installation().slots().unwrap().occupied.is_empty());

    // Reload on slot 128 remains authorized and publishes into slot 128.
    let reload = Request {
        ticket: token(21),
        deadline_millis: 4000,
        operation: Operation::Reload,
    };
    assert_eq!(
        channel.submit(&reload, &|| false).unwrap().state,
        IntentState::Submitted
    );
    assert_eq!(env.installation().slots().unwrap().occupied, [128]);
    assert_eq!(env.input.events().len(), 6);
}

#[test]
fn doctor_fix_upgrades_outdated_addon_while_preserving_active_connection_and_slots() {
    let env = Environment::new();
    env.install();
    let mailbox = MailboxFixture::new(&env.input);
    let request = run(9, 4000);
    let channel = env.channel(&mailbox);
    channel.submit(&request, &|| false).unwrap();
    // Simulate an outdated embedded addon + damaged unused slot while an active connection exists.
    let marker = env
        .installation()
        .addons()
        .join("Lychee Dev")
        .join(".lycheedev-install.json");
    fs::write(
        &marker,
        blake3::hash(b"outdated release").to_hex().as_bytes(),
    )
    .unwrap();
    fs::remove_file(env.payload(2).with_file_name("Loader.lua")).unwrap();
    let expected_lock = env.installation().connection_lock().unwrap();
    let expected_journal = fs::read(env.project.join("journal.json")).unwrap();
    let expected_slot1 = fs::read(env.payload(1)).unwrap();

    let report = doctor(&env.discovery, &env.request(true));
    assert!(
        report.addon_repaired,
        "outdated addon must be upgraded in place"
    );
    assert!(
        report.repaired_slots.is_empty(),
        "active connection slots must stay untouched"
    );
    assert!(!report.zombie_lock_cleared);
    assert!(env.installation().addon_current().unwrap());
    assert_eq!(env.installation().connection_lock().unwrap(), expected_lock);
    assert_eq!(
        fs::read(env.project.join("journal.json")).unwrap(),
        expected_journal
    );
    assert_eq!(fs::read(env.payload(1)).unwrap(), expected_slot1);
}

#[test]
fn doctor_calibrates_skewed_live_input_and_reports_detail_for_frozen_input() {
    use lychee_live::memory::MemoryReader;
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    struct DynamicMemory {
        host_now: Arc<AtomicU64>,
        skew_millis: i64,
        live_ticking: bool,
        start_host: u64,
    }

    impl DynamicMemory {
        fn snapshot(&self) -> Fixture {
            let now = self.host_now.load(Ordering::Relaxed);
            let ticks = if self.live_ticking {
                (now.saturating_sub(self.start_host)) / 200
            } else {
                0
            };
            let write_host = self.start_host + ticks * 200;
            let mut input = sample();
            input.frame_sequence = Some((ticks as u32) + 1);
            input.sample_millis = (i128::from(write_host) - i128::from(self.skew_millis)) as u64;
            let mut fixture = Fixture::new();
            fixture.mailbox(ROOT, &input, &state(false), None);
            fixture
        }
    }

    impl MemoryReader for DynamicMemory {
        fn read(&self, address: u64, out: &mut [u8]) -> io::Result<usize> {
            self.snapshot().memory.read(address, out)
        }
    }

    struct SkewDiscovery {
        window: WindowIdentity,
        host_now: Arc<AtomicU64>,
        skew_millis: i64,
        live_ticking: bool,
        start_host: u64,
    }

    impl Discovery for SkewDiscovery {
        fn inventory(&self) -> io::Result<Inventory> {
            Ok(Inventory {
                installations: vec![self.window.installation.clone()],
                windows: vec![self.window.clone()],
            })
        }
        fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
            (target == &self.window)
                .then_some(())
                .ok_or_else(|| io::Error::other("window mismatch"))
        }
        fn process_alive(&self, target: &WindowIdentity) -> io::Result<bool> {
            Ok(target == &self.window)
        }
        fn image(&self, _target: &WindowIdentity) -> io::Result<ProcessImage> {
            Ok(ProcessImage {
                memory: Box::new(DynamicMemory {
                    host_now: Arc::clone(&self.host_now),
                    skew_millis: self.skew_millis,
                    live_ticking: self.live_ticking,
                    start_host: self.start_host,
                }),
                base: BASE,
                size: IMAGE_SIZE,
            })
        }
        fn now_millis(&self) -> u64 {
            self.host_now.load(Ordering::Relaxed)
        }
        fn wait(&self, duration: Duration) {
            self.host_now
                .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
        }
    }

    let env = Environment::new();
    env.install();

    // Case 1: Live WoW client whose GetTime() is 1 hour behind GetTickCount64 (post-sleep skew).
    let live_discovery = SkewDiscovery {
        window: env.discovery.window.clone(),
        host_now: Arc::new(AtomicU64::new(10_000_000)),
        skew_millis: 3_600_000,
        live_ticking: true,
        start_host: 10_000_000,
    };
    let live_report = doctor(&live_discovery, &env.request(false));
    let live_input = live_report
        .checks
        .iter()
        .find(|c| c.check == "input")
        .expect("input check");
    assert_eq!(live_input.severity, Severity::Ok, "{live_input:?}");
    assert!(
        live_input.detail.contains("clock offset") && live_input.detail.contains("calibrated"),
        "expected calibrated clock offset detail, got: {:?}",
        live_input.detail
    );

    // Case 2: Frozen WoW client with skewed clock — must warn with non-empty diagnostic detail.
    let frozen_discovery = SkewDiscovery {
        window: env.discovery.window.clone(),
        host_now: Arc::new(AtomicU64::new(10_000_000)),
        skew_millis: 3_600_000,
        live_ticking: false,
        start_host: 10_000_000,
    };
    let frozen_report = doctor(&frozen_discovery, &env.request(false));
    let frozen_input = frozen_report
        .checks
        .iter()
        .find(|c| c.check == "input")
        .expect("input check");
    assert_eq!(frozen_input.severity, Severity::Warn, "{frozen_input:?}");
    assert_eq!(frozen_input.action_code, "input_not_ready");
    assert!(
        !frozen_input.detail.is_empty()
            && frozen_input.detail.contains("INPUT stale")
            && frozen_input.detail.contains("sampleMillis=6400000"),
        "expected non-empty stale detail, got: {:?}",
        frozen_input.detail
    );
}

#[test]
fn skewed_clock_input_calibrates_submits_and_still_rejects_frozen_aging() {
    struct SkewedMailbox<'a> {
        clock: &'a MockInputDriver,
        start_host: u64,
        skew_millis: i64,
        frozen: Cell<bool>,
    }

    impl Mailbox for SkewedMailbox<'_> {
        fn input(&self) -> io::Result<Option<InputSample>> {
            let now = self.clock.now_millis();
            let ticks = if self.frozen.get() {
                0
            } else {
                now.saturating_sub(self.start_host) / 200
            };
            let write_host = self.start_host + ticks * 200;
            let mut s = sample();
            s.frame_sequence = Some((ticks as u32) + 1);
            s.sample_millis = (i128::from(write_host) - i128::from(self.skew_millis)) as u64;
            Ok(Some(s))
        }
        fn receipt(&self, _: &Token, _: &Token) -> io::Result<Option<Receipt>> {
            Ok(None)
        }
        fn bootstrap(&self) -> io::Result<Option<Bootstrap>> {
            Ok(None)
        }
        fn state(&self) -> io::Result<Option<MailboxState>> {
            Ok(Some(state(false)))
        }
        fn errors(&self) -> io::Result<Vec<Diagnostic>> {
            Ok(Vec::new())
        }
        fn events(&self) -> io::Result<Vec<Diagnostic>> {
            Ok(Vec::new())
        }
    }

    let env = Environment::new();
    env.install();
    // Advance host clock to 10_000_000 ms while client clock sits 1 hour behind (or 5s ahead).
    env.input.wait(Duration::from_millis(9_999_000));
    let start = env.input.now_millis();
    let live_box = SkewedMailbox {
        clock: &env.input,
        start_host: start,
        skew_millis: 3_600_000,
        frozen: Cell::new(false),
    };
    let submitted = env
        .channel(&live_box)
        .submit(&run(21, start + 3_000), &|| false)
        .unwrap();
    assert_eq!(submitted.state, IntentState::Submitted);
    assert!(!env.input.events().is_empty());

    // Frozen skewed mailbox never advances and must time out as NotSent without sending keys.
    let env2 = Environment::new();
    env2.install();
    env2.input.wait(Duration::from_millis(9_999_000));
    let start2 = env2.input.now_millis();
    let frozen_box = SkewedMailbox {
        clock: &env2.input,
        start_host: start2,
        skew_millis: 3_600_000,
        frozen: Cell::new(true),
    };
    let rejected = env2
        .channel(&frozen_box)
        .submit(&run(22, start2 + 1_000), &|| false)
        .unwrap();
    assert_eq!(rejected.state, IntentState::NotSent);
    assert_eq!(rejected.not_sent_code, Some(NotSentCode::Pending));
    assert!(env2.input.events().is_empty());
}
