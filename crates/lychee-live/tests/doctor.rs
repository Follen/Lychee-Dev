use lychee_live::{
    delivery::ManagedInstallation,
    doctor::{
        Check, Discovery, DoctorReport, DoctorRequest, DoctorTarget, Inventory, Owner,
        ProcessImage, Severity, doctor,
    },
    protocol::{SLOT_COUNT, WindowIdentity},
};
use std::{fs, io, path::PathBuf};
use tempfile::TempDir;

const DYNAMIC: [&str; 8] = [
    "window",
    "memory_locator",
    "bootstrap",
    "protocol",
    "bindings",
    "input",
    "callback_errors",
    "callback_events",
];

/// The CLI's disk-only discovery: no process evidence is available at all.
struct DiskOnly(PathBuf);

impl Discovery for DiskOnly {
    fn inventory(&self) -> io::Result<Inventory> {
        Ok(Inventory {
            installations: vec![self.0.clone()],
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
        Err(io::Error::new(io::ErrorKind::Unsupported, "no memory"))
    }
    fn now_millis(&self) -> u64 {
        0
    }
}

/// A probing discovery that finds no running client.
struct NoClients(PathBuf);

impl Discovery for NoClients {
    fn inventory(&self) -> io::Result<Inventory> {
        Ok(Inventory {
            installations: vec![self.0.clone()],
            windows: Vec::new(),
        })
    }
    fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
        Err(io::Error::other("window not found"))
    }
    fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
        Ok(false)
    }
    fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
        Err(io::Error::other("window not found"))
    }
    fn now_millis(&self) -> u64 {
        0
    }
}

struct Env {
    _dir: TempDir,
    /// Canonical, as the CLI passes it (`\\?\` verbatim on Windows).
    installation: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("World of Warcraft").join("_retail_");
        fs::create_dir_all(&raw).unwrap();
        Self {
            installation: raw.canonicalize().unwrap(),
            _dir: dir,
        }
    }
    fn request(&self, fix: bool) -> DoctorRequest {
        DoctorRequest {
            target: Some(DoctorTarget {
                installation: self.installation.clone(),
                window: None,
            }),
            project_connection: None,
            fix,
        }
    }
    fn plain(&self) -> String {
        let text = self.installation.to_string_lossy().into_owned();
        text.strip_prefix(r"\\?\")
            .map_or(text.clone(), str::to_owned)
    }
}

fn check<'a>(report: &'a DoctorReport, name: &str) -> &'a Check {
    report
        .checks
        .iter()
        .find(|check| check.check == name)
        .unwrap_or_else(|| panic!("missing {name}: {:#?}", report.checks))
}

#[test]
fn disk_only_doctor_skips_process_checks_without_blockers() {
    let env = Env::new();
    let report = doctor(&DiskOnly(env.installation.clone()), &env.request(false));
    let blockers: Vec<_> = report
        .checks
        .iter()
        .filter(|check| check.severity == Severity::Blocker)
        .collect();
    assert!(blockers.is_empty(), "{blockers:#?}");
    for name in DYNAMIC {
        let check = check(&report, name);
        assert_eq!(check.severity, Severity::Ok, "{name}");
        assert_eq!(check.owner, Owner::None, "{name}");
        assert_eq!(check.action_code, "skipped_disk_only", "{name}");
    }
    assert_eq!(
        check(&report, "window").detail,
        "disk-only mode; pass --probe-processes to inspect running clients"
    );
    assert_eq!(report.user_action, None);
}

#[test]
fn fix_command_uses_live_subcommand_installation_flag_and_plain_path() {
    let env = Env::new();
    let report = doctor(&DiskOnly(env.installation.clone()), &env.request(false));
    let addon = check(&report, "addon");
    assert_eq!(addon.action_code, "addon_missing_or_outdated");
    assert_eq!(
        addon.suggested_command.as_deref(),
        Some(
            format!(
                "lycheedev live doctor --fix --installation \"{}\"",
                env.plain()
            )
            .as_str()
        )
    );
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains(r"\\\\?\\"), "verbatim prefix leaked: {json}");
    assert_eq!(report.inventory.installations, [PathBuf::from(env.plain())]);

    let probing = doctor(&NoClients(env.installation.clone()), &env.request(false));
    assert_eq!(
        check(&probing, "addon").suggested_command.as_deref(),
        Some(
            format!(
                "lycheedev live doctor --fix --installation \"{}\" --probe-processes",
                env.plain()
            )
            .as_str()
        )
    );
}

#[test]
fn fix_reports_post_repair_state_without_stale_warnings() {
    let env = Env::new();
    let report = doctor(&DiskOnly(env.installation.clone()), &env.request(true));
    assert!(report.addon_repaired, "{:#?}", report.checks);
    assert_eq!(report.repaired_slots.len(), usize::from(SLOT_COUNT));
    assert_eq!(check(&report, "addon").severity, Severity::Ok);
    assert_eq!(check(&report, "slots").severity, Severity::Ok);
    assert!(
        report
            .checks
            .iter()
            .all(|check| check.severity != Severity::Blocker && check.suggested_command.is_none()),
        "{:#?}",
        report.checks
    );
    // No client was probed: say so instead of demanding a reload.
    assert_eq!(report.user_action, None);
    let activation = check(&report, "activation");
    assert_eq!(activation.action_code, "reload_if_running");
    assert_eq!(activation.severity, Severity::Warn);
    assert!(
        activation
            .user_instruction
            .as_deref()
            .unwrap()
            .contains("/reload")
    );

    let again = doctor(&DiskOnly(env.installation.clone()), &env.request(true));
    assert!(!again.addon_repaired);
    assert!(again.repaired_slots.is_empty());
    assert!(again.checks.iter().all(|check| check.check != "activation"));
}

#[test]
fn probed_fix_without_running_client_needs_no_reload() {
    let env = Env::new();
    let report = doctor(&NoClients(env.installation.clone()), &env.request(true));
    assert!(report.addon_repaired);
    let activation = check(&report, "activation");
    assert_eq!(activation.severity, Severity::Ok);
    assert_ne!(
        report.user_action.as_deref(),
        Some("manual_reload_required")
    );
}

#[test]
fn slot_details_use_compact_ranges() {
    let env = Env::new();
    let report = doctor(&DiskOnly(env.installation.clone()), &env.request(false));
    assert_eq!(
        check(&report, "slots").detail,
        "damaged or missing slots: 1..=128 (128 slots)"
    );

    let repaired = doctor(&DiskOnly(env.installation.clone()), &env.request(true));
    assert!(
        check(&repaired, "repair")
            .detail
            .contains("rebuilt slots 1..=128 (128 slots)"),
        "{:#?}",
        repaired.checks
    );
    assert_eq!(
        repaired.repaired_slots_summary.as_deref(),
        Some("1..=128 (128 slots)")
    );
    assert_eq!(repaired.retired_slots_summary, None);

    let addons = ManagedInstallation::new(&env.installation)
        .unwrap()
        .addons()
        .to_path_buf();
    let source = addons.join("Lychee Dev Slot 128");
    for index in [129, 130, 131, 140] {
        let extra = addons.join(format!("Lychee Dev Slot {index}"));
        fs::create_dir(&extra).unwrap();
        for (old, new) in [
            (
                "Lychee Dev Slot 128.toc".to_owned(),
                format!("Lychee Dev Slot {index}.toc"),
            ),
            ("Loader.lua".to_owned(), "Loader.lua".to_owned()),
        ] {
            let bytes = fs::read_to_string(source.join(old))
                .unwrap()
                .replace("128", &index.to_string());
            fs::write(extra.join(new), bytes).unwrap();
        }
    }
    let report = doctor(&DiskOnly(env.installation.clone()), &env.request(false));
    assert_eq!(
        check(&report, "slot_capacity").detail,
        "managed slots outside the v2 pool: 129..=131, 140 (4 slots)"
    );
    let retired = doctor(&DiskOnly(env.installation.clone()), &env.request(true));
    assert_eq!(retired.repaired_slots_summary, None);
    assert_eq!(
        retired.retired_slots_summary.as_deref(),
        Some("129..=131, 140 (4 slots)")
    );
    let retired_json = serde_json::to_value(&retired).unwrap();
    assert!(retired_json.get("repaired_slots_summary").is_none());
    assert_eq!(
        retired_json["retired_slots_summary"],
        "129..=131, 140 (4 slots)"
    );
}

/// A probing discovery that finds neither installations nor running clients.
struct EmptyProbingDiscovery;

impl Discovery for EmptyProbingDiscovery {
    fn inventory(&self) -> io::Result<Inventory> {
        Ok(Inventory::default())
    }
    fn verify(&self, _: &WindowIdentity) -> io::Result<()> {
        Err(io::Error::other("window not found"))
    }
    fn process_alive(&self, _: &WindowIdentity) -> io::Result<bool> {
        Ok(false)
    }
    fn image(&self, _: &WindowIdentity) -> io::Result<ProcessImage> {
        Err(io::Error::other("window not found"))
    }
    fn now_millis(&self) -> u64 {
        0
    }
    fn probes_processes(&self) -> bool {
        true
    }
}

#[test]
fn probed_doctor_preserves_explicit_installation_without_os_error_zero() {
    let env = Env::new();
    let report = doctor(&EmptyProbingDiscovery, &env.request(false));
    assert!(
        report
            .checks
            .iter()
            .all(|check| !check.detail.contains("os error 0") && check.check != "discovery"),
        "unexpected discovery/os-error-0 check: {:#?}",
        report.checks
    );
    assert!(
        report
            .inventory
            .installations
            .contains(&PathBuf::from(env.plain())),
        "explicit installation missing from inventory: {:?}",
        report.inventory.installations
    );
    assert_eq!(check(&report, "window").action_code, "start_client");

    #[cfg(windows)]
    {
        let windows_report = doctor(
            &lychee_live::doctor::WindowsDiscovery::default(),
            &env.request(false),
        );
        assert!(
            windows_report
                .checks
                .iter()
                .all(|check| !check.detail.contains("os error 0") && check.check != "discovery"),
            "WindowsDiscovery produced discovery/os-error-0 blocker: {:#?}",
            windows_report.checks
        );
        assert!(
            windows_report
                .inventory
                .installations
                .contains(&PathBuf::from(env.plain())),
            "WindowsDiscovery dropped explicit installation: {:?}",
            windows_report.inventory.installations
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_discovery_scans_channel_folders_and_test_executables() {
    let root = tempfile::tempdir().unwrap();
    for (folder, exe) in [
        ("_forever_", "Wow.exe"),
        ("_classic_beta_", "WowB.exe"),
        ("_ptr_", "WowT.exe"),
    ] {
        let dir = root.path().join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(exe), b"").unwrap();
    }
    let discovery = lychee_live::doctor::WindowsDiscovery {
        roots: vec![root.path().to_path_buf()],
    };
    let report = doctor(&discovery, &DoctorRequest::default());
    for folder in ["_forever_", "_classic_beta_", "_ptr_"] {
        let expected = PathBuf::from(lychee_core::display_path(
            &root.path().join(folder).canonicalize().unwrap(),
        ));
        assert!(
            report.inventory.installations.contains(&expected),
            "expected {} in {:?}",
            expected.display(),
            report.inventory.installations
        );
    }
}
