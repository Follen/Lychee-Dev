mod support;

use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};
use std::path::Path;
use std::time::Duration;

use lychee_live::channel::LiveChannel;
use lychee_live::delivery::{EMBEDDED_DIGEST, VERSION};
use lychee_live::desktop::{InputDriver, MockInputDriver};
use lychee_live::journal::IntentState;
use lychee_live::memory::locate_mailbox;
use lychee_live::protocol::{
    AllowedKeyAction, Binding, Bindings, Connection, Mailbox, Operation, Receipt, ReceiptHead,
    ReceiptState, Request, SCHEMA, Token, WindowIdentity,
};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use serde_json::{Value, json};
use support::{BASE, Fixture, IMAGE_SIZE, ROOT, checksum, frame, sample, state, token};

fn check_bindings(wake: &str, reload: &str) {
    let permitted = |s: &str| {
        (1..=12).any(|key| s == format!("ALT-CTRL-F{key}"))
            || (0..=9).any(|digit| s == format!("ALT-CTRL-{digit}"))
    };
    let bindings = Bindings {
        wake: wake.into(),
        reload: reload.into(),
    };
    for (action, selected) in [
        (AllowedKeyAction::Wake, wake),
        (AllowedKeyAction::Reload, reload),
    ] {
        assert_eq!(
            Binding::parse(selected).is_ok(),
            permitted(selected),
            "{selected:?}"
        );
        let resolved = bindings.resolve(action);
        if wake != reload && permitted(wake) && permitted(reload) {
            assert_eq!(resolved.unwrap(), Binding::parse(selected).unwrap());
        } else {
            assert!(resolved.is_err(), "{bindings:?} {action:?}");
        }
    }
}

#[test]
fn zero_escape_zero_chat_exhausts_the_binding_pairs() {
    let mut chords: Vec<_> = (1..=12)
        .map(|key| format!("ALT-CTRL-F{key}"))
        .chain((0..=9).map(|digit| format!("ALT-CTRL-{digit}")))
        .collect();
    chords.extend(
        [
            "ESC",
            "ESCAPE",
            "ENTER",
            "RETURN",
            "/",
            "SLASH",
            "SPACE",
            "T",
            "Y",
            "CHAT",
            "\u{1b}",
            "\r",
            "\n",
            "ALT-CTRL-ENTER",
            "ALT-CTRL-/",
            "ALT-CTRL-F0",
            "ALT-CTRL-F13",
            "ALT-CTRL-F01",
            "ALT-CTRL-F+1",
            "ALT-CTRL-10",
            "ALT-CTRL-01",
            "ALT-CTRL-+8",
            "ALT-CTRL-8 ",
            "CTRL-ALT-F1",
            "CTRL-ALT-8",
            "",
            "ALT-CTRL-F1 ",
        ]
        .map(String::from),
    );
    for wake in &chords {
        for reload in &chords {
            check_bindings(wake, reload);
        }
    }
}

// The locator and mailbox decoder both see the same in-memory publication.
fn observation_fixture(runtime: &Token, state_frame: &[u8]) -> Fixture {
    let mut fixture = Fixture::new();
    let schema = fixture.text(SCHEMA.as_bytes());
    let release = fixture.text(VERSION.as_bytes());
    let identity = fixture.text(runtime.as_str().as_bytes());
    let state = fixture.text(state_frame);
    let errors = fixture.text(&frame(runtime, None, 7, 1, &json!([])));
    let events = fixture.text(&frame(runtime, None, 8, 1, &json!([])));
    let publication = fixture.table(&[
        ("schema", schema),
        ("release", release),
        ("runtime", identity),
        ("state", state),
        ("errors", errors),
        ("events", events),
    ]);
    fixture.lua_root(ROOT, publication, publication);
    fixture
}

fn read_receipt(ticket: &Token, head: &[u8], body: &[u8]) -> io::Result<Option<Receipt>> {
    let mut fixture = Fixture::new();
    fixture.mailbox(
        ROOT,
        &sample(),
        &state(false),
        Some((ticket, head.to_vec(), body.to_vec())),
    );
    locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)?
        .mailbox
        .unwrap()
        .receipt(&token(1), ticket)
}

fn fix_header_checksum(bytes: &mut [u8]) {
    let sum = checksum(&bytes[..76]);
    bytes[76..80].copy_from_slice(&sum.to_le_bytes());
}

fn damaged_frames(good: &[u8], index: usize, random: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut wrong_nonce = good.to_vec();
    let nonce_byte = index % 16;
    wrong_nonce[8 + nonce_byte] ^= 1;
    let footer_nonce = good.len() - 32;
    wrong_nonce[footer_nonce + nonce_byte] ^= 1;
    fix_header_checksum(&mut wrong_nonce);

    let byte = (index % 32) / 8;
    let mask = 1 << (index % 8);
    let mut bad_checksum = good.to_vec();
    bad_checksum[68 + byte] ^= mask;
    fix_header_checksum(&mut bad_checksum);

    let mut wrong_length = good.to_vec();
    wrong_length[64 + byte] ^= mask;
    fix_header_checksum(&mut wrong_length);

    let mut bad_header = good.to_vec();
    bad_header[76 + byte] ^= mask;
    let mut unframed = random.to_vec();
    if unframed.starts_with(b"LYCMEM06") {
        unframed[0] ^= 1;
    }
    vec![
        ("nonce", wrong_nonce),
        ("payload checksum", bad_checksum),
        ("header checksum", bad_header),
        ("length", wrong_length),
        ("truncated", good[..index % good.len()].to_vec()),
        ("unframed bytes", unframed),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: RngSeed::Fixed(0x1c4e_0001),
        failure_persistence: None,
        ..ProptestConfig::with_cases(64)
    })]

    #[test]
    fn arbitrary_binding_text_obeys_the_same_allowlist(
        arbitrary in any::<String>(), suffix in ".{0,12}", key in 1..=12u8,
    ) {
        let valid = format!("ALT-CTRL-F{key}");
        for candidate in [arbitrary, format!("ALT-CTRL-F{suffix}")] {
            check_bindings(&candidate, &valid);
            check_bindings(&valid, &candidate);
        }
    }

    #[test]
    fn corrupt_receipt_heads_and_bodies_never_verify(
        ticket_id in 2..=u64::MAX, sequence in any::<u32>(), value in any::<i64>(),
        index in 0..4096usize, bytes in prop::collection::vec(any::<u8>(), 0..512),
    ) {
        let ticket = token(ticket_id);
        let runtime = token(1);
        let report = json!({"value": value});
        let payload = serde_json::to_vec(&report).unwrap();
        let head = ReceiptHead {
            runtime: runtime.clone(), ticket: ticket.clone(), owner: token(2).as_str().into(),
            fence: 1, state: ReceiptState::Reported, reason: None,
            report_bytes: Some(payload.len()), report_checksum: Some(checksum(&payload)),
        };
        let head_frame = frame(&runtime, Some(&ticket), 2, sequence, &head);
        let body = |seq| frame(&runtime, Some(&ticket), 3, seq, &report);
        let body_frame = body(sequence);
        let verified = read_receipt(&ticket, &head_frame, &body_frame).unwrap().unwrap();
        prop_assert_eq!(verified.head, head);
        prop_assert_eq!(verified.report, Some(report.clone()));
        prop_assert!(read_receipt(&ticket, &head_frame, &body(sequence.wrapping_add(1))).is_err());

        for (damage, bad) in damaged_frames(&head_frame, index, &bytes) {
            prop_assert!(read_receipt(&ticket, &bad, &body_frame).is_err(), "head {}", damage);
        }
        for (damage, bad) in damaged_frames(&body_frame, index, &bytes) {
            prop_assert!(read_receipt(&ticket, &head_frame, &bad).is_err(), "body {}", damage);
        }
    }

    #[test]
    fn corrupt_state_frames_never_form_an_observation(
        sequence in any::<u32>(), combat in any::<bool>(), index in 0..4096usize,
        bytes in prop::collection::vec(any::<u8>(), 0..512),
    ) {
        let expected = state(combat);
        let good = frame(&expected.runtime, None, 1, sequence, &expected);
        let observe = |bytes: &[u8]| {
            let fixture = observation_fixture(&expected.runtime, bytes);
            locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE).unwrap().mailbox.unwrap().observe()
        };
        prop_assert_eq!(&observe(&good).unwrap().state, &expected);
        for (damage, bad) in damaged_frames(&good, index, &bytes) {
            prop_assert!(observe(&bad).is_err(), "state {}", damage);
        }
    }
}

// Only one inert slot is needed for a journal transaction.
include!(concat!(env!("OUT_DIR"), "/addon.rs"));

fn install_one_slot(installation: &Path) {
    let addons = installation.join("Interface/AddOns");
    let addon = addons.join("Lychee Dev");
    for (name, bytes) in ADDON_FILES {
        let path = addon.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fs::write(
        addon.join(".lycheedev-install.json"),
        EMBEDDED_DIGEST.trim(),
    )
    .unwrap();
    let slot = addons.join("Lychee Dev Slot 01");
    fs::create_dir(&slot).unwrap();
    let toc = include_str!("../src/slot.toc.in")
        .replace("@INDEX@", "1")
        .replace("@VERSION@", VERSION)
        .replace("@SCHEMA@", SCHEMA);
    fs::write(slot.join("Lychee Dev Slot 01.toc"), toc).unwrap();
    fs::write(
        slot.join("Loader.lua"),
        include_str!("../src/slot.lua.in").replace("@INDEX@", "1"),
    )
    .unwrap();
    fs::write(slot.join("Payload.lua"), b"LycheeDevSlotEnvelope = nil\n").unwrap();
}

#[test]
fn disk_repair_converges_from_both_slot_rename_boundaries() {
    use lychee_live::delivery::ManagedInstallation;
    use lychee_live::doctor::{
        Discovery, DoctorRequest, DoctorTarget, Inventory, ProcessImage, doctor,
    };

    struct Disk<'a>(&'a Path);
    impl Discovery for Disk<'_> {
        fn inventory(&self) -> io::Result<Inventory> {
            Ok(Inventory {
                installations: vec![self.0.to_owned()],
                windows: vec![],
            })
        }
        fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
            unreachable!()
        }
        fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
            unreachable!()
        }
        fn now_millis(&self) -> u64 {
            0
        }
    }

    for published in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        install_one_slot(&path);
        let install = ManagedInstallation::new(&path).unwrap();
        let slot = install.addons().join("Lychee Dev Slot 01");
        let backup = install.addons().join(".lychee-live-old-Lychee Dev Slot 01");
        fs::rename(&slot, &backup).unwrap();
        fs::write(backup.join("Payload.lua"), b"damaged before repair").unwrap();
        if published {
            install_one_slot(&path);
        }
        let request = DoctorRequest {
            fix: true,
            target: Some(DoctorTarget {
                installation: path.clone(),
                window: None,
            }),
            ..Default::default()
        };
        let first = doctor(&Disk(&path), &request);
        assert_eq!(first.repaired_slots.contains(&1), !published);
        assert!(install.slots().unwrap().damaged.is_empty());
        assert!(!backup.exists());
        assert_eq!(
            fs::read(slot.join("Payload.lua")).unwrap(),
            b"LycheeDevSlotEnvelope = nil\n"
        );
        let second = doctor(&Disk(&path), &request);
        assert!(!second.addon_repaired && second.repaired_slots.is_empty());
    }
}

#[test]
fn journal_state_machine_never_replays_a_submitted_or_interrupted_send() {
    let dir = tempfile::tempdir().unwrap();
    let installation = dir.path().join("_retail_");
    install_one_slot(&installation);
    let window = WindowIdentity {
        executable: installation.join("Wow.exe"),
        installation,
        pid: 1,
        hwnd: 2,
        creation_time: 3,
    };
    let connection = Connection {
        window: window.clone(),
        runtime: token(1),
        owner: token(2),
        fence: 1,
        guid: sample().guid,
        build: sample().build,
    };
    let input = MockInputDriver::new(window, 1000);
    let project = dir.path().join("connection");
    for (ticket, interrupt) in [(token(9), false), (token(10), true)] {
        let mut fixture = Fixture::new();
        let mut input_sample = sample();
        input_sample.sample_millis = input.now_millis() + 500;
        fixture.mailbox(ROOT, &input_sample, &state(false), None);
        let mailbox = locate_mailbox(&fixture.memory, BASE, IMAGE_SIZE)
            .unwrap()
            .mailbox
            .unwrap();
        let reopen = || LiveChannel::new(&connection, &project, &mailbox, &input);
        let request = Request {
            ticket,
            deadline_millis: input.now_millis() + 2000,
            operation: Operation::Bind,
        };
        let before = input.events().len();
        assert_eq!(
            reopen().submit(&request, &|| true).unwrap().state,
            IntentState::NotSent
        );
        for changed in [
            Request {
                deadline_millis: request.deadline_millis + 1,
                ..request.clone()
            },
            Request {
                operation: Operation::Reload,
                ..request.clone()
            },
        ] {
            assert_eq!(
                reopen().submit(&changed, &|| false).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(
                reopen().journal_entry(&request.ticket).unwrap().state,
                IntentState::NotSent
            );
        }
        assert_eq!(input.events().len(), before);
        let expected = if interrupt {
            // Unwind after the first simulated key-down, while the intact journal still says Sending.
            struct Interrupted;
            let crash = catch_unwind(AssertUnwindSafe(|| {
                reopen().submit(&request, &|| {
                    if input.events().len() > before {
                        panic_any(Interrupted);
                    }
                    false
                })
            }))
            .unwrap_err();
            assert!(crash.is::<Interrupted>());
            let saved: Value =
                serde_json::from_slice(&fs::read(project.join("journal.json")).unwrap()).unwrap();
            assert_eq!(
                saved["entries"][request.ticket.as_str()]["state"],
                "sending"
            );
            IntentState::Uncertain
        } else {
            assert_eq!(
                reopen().submit(&request, &|| false).unwrap().state,
                IntentState::Submitted
            );
            IntentState::Submitted
        };
        let sent = input.events();
        assert!(sent.len() > before);
        assert_eq!(
            reopen().journal_entry(&request.ticket).unwrap().state,
            expected
        );
        assert_eq!(
            reopen().submit(&request, &|| false).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(reopen().resume(&request.ticket).unwrap().state, expected);
        assert_eq!(input.events(), sent);

        input.wait(Duration::from_millis(
            request.deadline_millis - input.now_millis(),
        ));
        assert_eq!(
            reopen().resume(&request.ticket).unwrap().state,
            IntentState::Expired
        );
        assert_eq!(input.events(), sent);
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: RngSeed::Fixed(0x1c4e_0003),
        failure_persistence: None,
        ..ProptestConfig::with_cases(128)
    })]

    #[test]
    fn input_clock_calibrates_arbitrary_skew_and_never_accepts_stale_samples(
        skew_ms in prop::sample::select(vec![
            -5_000_000_i64,
            -1_500,
            -250,
            0,
            600,
            3_600_000,
            4_294_967_296,
        ]),
        steps in proptest::collection::vec((0u8..4u8, 1u64..=300u64), 1..25),
    ) {
        use lychee_live::protocol::{InputClock, MAX_INPUT_AGE_MILLIS};

        let mut host_now: u64 = 10_000_000_000;
        let mut true_write_host: u64 = host_now;
        let mut seq: u32 = 1;
        let mut current = sample();
        current.frame_sequence = Some(seq);
        current.sample_millis = (i128::from(true_write_host) - i128::from(skew_ms)) as u64;

        let mut clock = InputClock::new();
        for (action, dt) in steps {
            host_now += dt;
            match action {
                0 => {
                    // Live Lua publish at current host_now.
                    seq += 1;
                    true_write_host = host_now;
                    current.frame_sequence = Some(seq);
                    current.sample_millis =
                        (i128::from(true_write_host) - i128::from(skew_ms)) as u64;
                }
                1 => {
                    // Runtime reload: new runtime token, sequence restarts at 1.
                    seq = 1;
                    true_write_host = host_now;
                    current.runtime = if current.runtime == token(1) {
                        token(5)
                    } else {
                        token(1)
                    };
                    current.frame_sequence = Some(seq);
                    current.sample_millis =
                        (i128::from(true_write_host) - i128::from(skew_ms)) as u64;
                }
                _ => {
                    // No Lua write (client idle or frozen while host_now advances).
                }
            }
            let accepted = clock.observe(&current, host_now);
            if accepted && (clock.calibrated_offset_millis().is_some() || skew_ms == 0) {
                let true_age = host_now - true_write_host;
                prop_assert!(
                    true_age <= MAX_INPUT_AGE_MILLIS,
                    "accepted stale sample: true_age={true_age}, skew={skew_ms}, offset={:?}",
                    clock.calibrated_offset_millis()
                );
            }
        }

        // Regardless of skew, once a client ticks every 200ms under 50ms polling, InputClock calibrates and accepts.
        let mut fresh_clock = InputClock::new();
        let mut host: u64 = 20_000_000_000;
        let mut s = sample();
        let mut tick_seq = 1u32;
        let mut last_write = host;
        s.frame_sequence = Some(tick_seq);
        s.sample_millis = (i128::from(last_write) - i128::from(skew_ms)) as u64;
        let mut ever_accepted = fresh_clock.observe(&s, host);
        for _ in 0..10 {
            host += 50;
            if host - last_write >= 200 {
                tick_seq += 1;
                last_write = host;
                s.frame_sequence = Some(tick_seq);
                s.sample_millis = (i128::from(last_write) - i128::from(skew_ms)) as u64;
            }
            if fresh_clock.observe(&s, host) && (skew_ms == 0 || tick_seq > 1) {
                ever_accepted = true;
                break;
            }
        }
        prop_assert!(ever_accepted, "live skewed client failed to calibrate for skew={skew_ms}");

        // Freezing after calibration must expire after MAX_INPUT_AGE_MILLIS + 1 ms.
        prop_assert!(!fresh_clock.observe(&s, host + MAX_INPUT_AGE_MILLIS + 1));
    }
}
