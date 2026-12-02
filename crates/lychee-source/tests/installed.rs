//! Opt-in read-only validation against an installed addon and its pinned archive.
use lychee_core::resolve_product;
use lychee_source::{
    git_store::read_addon,
    index::SnapshotFile,
    ops::{ValidateDetail, ValidateOptions, ValidateTarget, validate, validate_with},
};
use std::{env, path::Path, time::Instant};

#[test]
#[ignore = "requires a local addon and pinned snapshot"]
fn installed_addon() {
    let addon = read_addon(Path::new(&env::var("ADDON_DIR").unwrap())).unwrap();
    let index = SnapshotFile::open(Path::new(&env::var("ADDON_SNAPSHOT").unwrap())).unwrap();
    let product = resolve_product(&env::var("ADDON_PRODUCT").unwrap())
        .unwrap()
        .id;
    let start = Instant::now();
    let result = validate_with(
        &addon,
        &index,
        &ValidateTarget {
            product,
            manifest: None,
            interface: None,
        },
        &ValidateDetail {
            flow: env::var_os("ADDON_FLOW").is_some(),
            include_unknown_flow: env::var_os("ADDON_FLOW_UNKNOWN").is_some(),
            ..ValidateDetail::default()
        },
    )
    .unwrap();
    let elapsed = start.elapsed();
    let encoded = serde_json::to_vec(&result).unwrap().len();
    println!("encoded_bytes={encoded} inputs={}", addon.files.len());
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Some(1))
        .collect();
    let undefined: Vec<_> = errors
        .iter()
        .filter(|d| d.code == "undefined-global")
        .collect();
    println!(
        "{} {:?} files={} errors={} undefined={} issues={} flow={:?} elapsed={elapsed:?}",
        result.manifest,
        product,
        result.closure.files.len(),
        errors.len(),
        undefined.len(),
        result.issues.len(),
        result
            .flow
            .as_ref()
            .map(|f| (f.limited, f.findings.len(), f.unknown_count))
    );
    if let Some(flow) = &result.flow {
        for f in flow
            .findings
            .iter()
            .filter(|f| f.is_confirmed() || f.subject.contains("limit"))
            .take(20)
        {
            println!(
                "{:?} {} {}:{} from {:?}",
                f.kind,
                f.subject,
                f.location.path,
                f.location.line,
                f.chain
                    .first()
                    .map(|step| (&step.detail, &step.location.path, step.location.line))
            );
        }
    }
    for msg in errors
        .iter()
        .map(|d| format!("{} {}", d.code, d.message))
        .collect::<std::collections::BTreeSet<_>>()
        .iter()
        .take(100)
    {
        println!("{msg}");
    }
    for i in result.issues.iter().take(20) {
        println!("{} {}:{} {}", i.code, i.path, i.line, i.detail);
    }
}

#[test]
#[ignore = "requires a pinned Retail snapshot"]
fn retail_negative_controls() {
    use lychee_core::ProductId;
    use lychee_source::git_store::AddonTree;
    use lychee_wow_lua::flow::FindingKind;
    let index = SnapshotFile::open(Path::new(&env::var("ADDON_SNAPSHOT").unwrap())).unwrap();
    let lua = r#"GetSpellInfo(133)
UnitBuff('player', 1)
GetAddOnMetadata('Probe','Version')
GetCoinTextureString(100)
C_Calendar.GetDate()
local aura = C_UnitAuras.GetAuraDataByIndex('target',1,'HELPFUL')
if aura.auraInstanceID > 0 then print('found') end
local frame = CreateFrame('Button',nil,UIParent,'SecureActionButtonTemplate')
frame:SetScript('OnClick',function(self) self:SetAttribute('unit','target') end)
local auras = C_UnitAuras.GetUnitAuras('target','HELPFUL')
if auras[2].auraInstanceID > 0 then print(1) end
local read = UnitHealth
if read('target') > 0 then print(2) end
if UnitIsUnit('player','target') then print(3) end
"#;
    let tree = AddonTree {
        manifests: vec!["Probe/Probe.toc".into()],
        files: [
            (
                "Probe/Probe.toc".into(),
                b"## Interface: 120105\nProbe.lua".to_vec(),
            ),
            ("Probe/Probe.lua".into(), lua.as_bytes().to_vec()),
        ]
        .into(),
        ..AddonTree::default()
    };
    let result = validate(
        &tree,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: None,
        },
        &ValidateOptions { flow: true },
    )
    .unwrap();
    for line in 1..=5 {
        assert!(
            result.issues.iter().any(|i| i.line == line
                && matches!(i.code.as_str(), "api-deprecated" | "api-unavailable"))
                || result.diagnostics.iter().any(|d| d.location.line == line
                    && matches!(d.code.as_str(), "undefined-global" | "undefined-field")),
            "missing line {line}: {:?} {:?}",
            result.issues,
            result.diagnostics
        );
    }
    let findings = result.flow.unwrap().findings;
    for (line, kind) in [
        (7, FindingKind::SecretOperation),
        (9, FindingKind::Combat),
        (11, FindingKind::SecretOperation),
        (13, FindingKind::SecretOperation),
        (14, FindingKind::SecretOperation),
    ] {
        assert!(
            findings
                .iter()
                .any(|f| f.location.line == line && f.kind == kind),
            "{findings:?}"
        );
    }
}
