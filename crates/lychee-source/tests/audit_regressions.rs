use std::fs;

use lychee_core::ProductId;
use lychee_source::{
    git_store::{AddonTree, read_addon},
    index::{Snapshot, SnapshotFile, Topic},
    ops::{
        ChangeKind, ContextQuery, DEFAULT_DEF_CHUNK_BYTES, DiffOptions, Direction, Query, RefQuery,
        ValidateOptions, ValidateTarget, context, diff, diff_with, export_defs, export_defs_files,
        export_defs_to_dir, query, refs, validate,
    },
};

fn snapshot(dir: &std::path::Path, revision: &str, files: &[(&str, &str)]) -> SnapshotFile {
    let path = dir.join(format!("{revision}.index"));
    let files = files
        .iter()
        .map(|(name, text)| ((*name).into(), text.as_bytes().to_vec()))
        .collect();
    Snapshot::build(revision, files)
        .unwrap()
        .publish(&path)
        .unwrap();
    SnapshotFile::open(&path).unwrap()
}

#[test]
fn diff_tracks_security_metadata_by_slot_name_and_index() {
    let dir = tempfile::tempdir().unwrap();
    let metadata = |move_flag: bool| {
        let slots = |flag: &str, first: &str, second: &str| {
            let make = |name, marked| {
                let security = if marked {
                    format!(", {flag} = true")
                } else {
                    String::new()
                };
                format!(r#"{{ Name = "{name}", Type = "number"{security} }}"#)
            };
            format!(
                "{{ {}, {} }}",
                make(first, !move_flag),
                make(second, move_flag)
            )
        };
        let arguments = slots("ConditionalSecret", "first", "second");
        let returns = slots("NeverSecret", "first", "second");
        let payload = slots("NeverSecret", "first", "second");
        format!(
            r#"APIDocumentation:AddDocumentationTable({{
            Namespace = "C_Test", Functions = {{
                {{ Name = "Args", Type = "Function", Arguments = {arguments} }},
                {{ Name = "Returns", Type = "Function", Returns = {returns} }},
            }},
            Events = {{ {{ Name = "Test", Type = "Event", LiteralName = "TEST_EVENT",
                Payload = {payload} }} }},
        }})"#
        )
    };
    let before = snapshot(dir.path(), "before", &[("api.lua", &metadata(false))]);
    let after = snapshot(dir.path(), "after", &[("api.lua", &metadata(true))]);
    let result = diff(&before, &after, 0, None).unwrap();
    assert_eq!(result.changes.items.len(), 3);
    assert!(
        result
            .changes
            .items
            .iter()
            .all(|item| item.security_changed),
        "{result:#?}"
    );
}

fn validate_fixture(lua: &str) -> lychee_source::ops::Validation {
    let dir = tempfile::tempdir().unwrap();
    let metadata = r#"APIDocumentation:AddDocumentationTable({
        Name = "SimpleFrameAPI", Type = "ScriptObject",
        Functions = { { Name = "Show", Type = "Function" } },
    })
    APIDocumentation:AddDocumentationTable({
        Namespace = "C_Test", Functions = { { Name = "Available", Type = "Function" } },
    })
    APIDocumentation:AddDocumentationTable({
        Namespace = "C_ClassColor", Functions = { { Name = "GetClassColor", Type = "Function" } },
    })"#;
    let index = snapshot(
        dir.path(),
        "client",
        &[
            (
                "Interface/AddOns/Blizzard_UnitFrame/Mainline/PlayerFrame.xml",
                r#"<Ui><Frame name="PlayerFrame"/></Ui>"#,
            ),
            ("api.lua", metadata),
        ],
    );
    let addon = AddonTree {
        manifests: vec!["Fixture/Fixture.toc".into()],
        files: [
            (
                "Fixture/Fixture.toc".into(),
                b"## Interface: 120105\nMain.lua".to_vec(),
            ),
            ("Fixture/Main.lua".into(), lua.as_bytes().to_vec()),
        ]
        .into(),
        ..AddonTree::default()
    };
    validate(
        &addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions::default(),
    )
    .unwrap()
}

#[test]
fn validate_knows_indexed_blizzard_xml_frame_globals() {
    let report = validate_fixture("PlayerFrame:Show()\nUnknownFixtureFrame:Show()");
    assert!(report.analysis.is_none());
    let undefined: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|diag| matches!(diag.code.as_str(), "undefined-global" | "undefined-field"))
        .map(|diag| diag.location.line)
        .collect();
    assert_eq!(undefined, [2], "{report:#?}");
}

#[test]
fn validate_resolves_addon_owned_c_namespace_before_api_lookup() {
    let lua = "local C_Local = {Run = function() return 42 end}\nC_Local.Run()\n\
               C_Addon = {Run = function() return 7 end}\nC_Addon.Run()\n\
               C_Test.Missing()\nC_Unknown.Run()";
    let report = validate_fixture(lua);
    let unavailable: Vec<_> = report
        .issues
        .iter()
        .filter(|issue| issue.code == "api-unavailable")
        .map(|issue| issue.detail.as_str())
        .collect();
    assert_eq!(unavailable, ["C_Test.Missing"], "{report:#?}");
}

#[test]
fn truncated_page_at_offset_limit_has_no_unusable_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let body = "-- match\n".repeat(100_003);
    let index = snapshot(dir.path(), "pagination", &[("main.lua", &body)]);
    let request = Query {
        text: "match".into(),
        topic: Some(Topic::Lua),
        offset: 99_999,
        limit: Some(1),
        ..Query::default()
    };
    let penultimate = query(&index, &request).unwrap();
    assert_eq!(penultimate.next_offset, Some(100_000));
    let final_page = query(
        &index,
        &Query {
            offset: 100_000,
            ..request
        },
    )
    .unwrap();
    assert_eq!(final_page.items.len(), 1);
    assert!(final_page.truncated);
    assert_eq!(final_page.next_offset, None);
}

#[test]
fn duplicate_callable_metadata_across_files_is_a_snapshot_gap() {
    let dir = tempfile::tempdir().unwrap();
    let duplicate = r#"APIDocumentation:AddDocumentationTable({
        Namespace = "C_Test", Functions = { { Name = "Duplicate", Type = "Function" } },
    })"#;
    let index = snapshot(
        dir.path(),
        "duplicates",
        &[("first.lua", duplicate), ("second.lua", duplicate)],
    );
    assert_eq!(index.coverage().metadata_issues, 1);
    assert!(
        !export_defs(&index)
            .unwrap()
            .contains("function C_Test.Duplicate")
    );
}

#[test]
fn validate_resolves_blizzard_deps_savedvars_xml_mixins_load_order_and_deprecations() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "retail",
        &[
            (
                "Interface/AddOns/Blizzard_SharedXML/Blizzard_SharedXML_Mainline.toc",
                "## Interface: 120105\n",
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SpellDoc.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_Spell",
                    Functions = { { Name = "GetSpellInfo", Type = "Function" } },
                })"#,
            ),
        ],
    );
    let addon = AddonTree {
        manifests: vec!["Demo/Demo.toc".into()],
        files: [
            (
                "Demo/Demo.toc".into(),
                b"## Interface: 120105\n## Dep: Blizzard_SharedXML\n## SavedVariables: DemoDB\nUI.lua\nData.lua\nUI.xml\n".to_vec(),
            ),
            (
                "Demo/UI.lua".into(),
                b"local _, ns = ...\nns.Data:Init()\nDemoDB = DemoDB or {}\nMyGoodMixin = {}\nfunction MyGoodMixin:OnLoad() end\nlocal s = GetSpellInfo(123)\nprint(s)\n".to_vec(),
            ),
            (
                "Demo/Data.lua".into(),
                b"local _, ns = ...\nns.Data = {}\nfunction ns.Data:Init() end\n".to_vec(),
            ),
            (
                "Demo/UI.xml".into(),
                b"<Ui>\n<Frame name=\"GoodFrame\" mixin=\"MyGoodMixin\"><Scripts><OnLoad method=\"OnLoad\"/></Scripts></Frame>\n<Frame name=\"BadFrame\" mixin=\"NoSuchMixin\"><Scripts><OnShow method=\"MissingMethod\"/></Scripts></Frame>\n</Ui>\n".to_vec(),
            ),
        ]
        .into(),
        ..AddonTree::default()
    };
    let report = validate(
        &addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions::default(),
    )
    .unwrap();
    assert!(report.analysis.is_none());
    assert!(
        !report.issues.iter().any(|i| i.code == "missing-load"),
        "Blizzard_SharedXML should resolve against snapshot TOCs: {:#?}",
        report.issues
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "load-order" && i.detail.contains("ns.Data")),
        "{:#?}",
        report.issues
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "mixin-unavailable" && i.detail == "NoSuchMixin"),
        "{:#?}",
        report.issues
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "handler-method-unavailable" && i.detail == "BadFrame.MissingMethod"),
        "{:#?}",
        report.issues
    );
    assert!(
        !report
            .issues
            .iter()
            .any(|i| i.code == "handler-method-unavailable" && i.detail.contains("GoodFrame")),
        "{:#?}",
        report.issues
    );
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "api-deprecated" && i.detail.contains("C_Spell.GetSpellInfo")),
        "{:#?}",
        report.issues
    );
    assert!(
        !report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("DemoDB")),
        "SavedVariables DemoDB should not trigger diagnostics: {:#?}",
        report.diagnostics
    );
}

#[test]
fn query_deduplicates_namespaces_and_ranks_createframe_first() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "queryrank",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/EncounterTimelineDoc.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_EncounterTimeline",
                    Functions = {
                        { Name = "GetEventInfo", Type = "Function" },
                        { Name = "GetEventList", Type = "Function" },
                        { Name = "CancelEvent", Type = "Function" },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_CharacterCreate/CharacterCreate.lua",
                "CharacterCreateFrame = {}\nfunction CharacterCreateFrame.Init() end\nfunction CharacterCreateFrame.Reset() end\n",
            ),
            (
                "Interface/AddOns/Blizzard_BoostTutorial/Tutorial.lua",
                "function HelpfulHelper() end\n",
            ),
            (
                "Interface/AddOns/Blizzard_UnitFrame/UnitFrame.lua",
                "function HelpfulHelper() end\n",
            ),
        ],
    );
    let old_client = query(
        &index,
        &Query {
            text: "secretwrap".into(),
            topic: Some(Topic::Api),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(old_client.items.iter().all(|hit| hit.name != "secretwrap"));
    let timeline = query(
        &index,
        &Query {
            text: "C_EncounterTimeline".into(),
            topic: Some(Topic::Api),
            limit: Some(10),
            ..Query::default()
        },
    )
    .unwrap();
    let ns_count = timeline
        .items
        .iter()
        .filter(|h| h.kind == "namespace" && h.name == "C_EncounterTimeline")
        .count();
    assert_eq!(ns_count, 1, "{:#?}", timeline.items);
    assert!(
        timeline
            .items
            .iter()
            .any(|h| h.name == "C_EncounterTimeline.GetEventInfo"),
        "{:#?}",
        timeline.items
    );

    let cf = query(
        &index,
        &Query {
            text: "CreateFrame".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    assert_eq!(cf.items[0].name, "CreateFrame", "{:#?}", cf.items);

    let helper = query(
        &index,
        &Query {
            text: "HelpfulHelper".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    assert!(
        helper.items[0].path.contains("Blizzard_UnitFrame"),
        "Canonical file should outrank BoostTutorial: {:#?}",
        helper.items
    );
}

#[test]
fn context_normalizes_aliases_caps_events_inlines_definitions_and_attaches_predicates() {
    let dir = tempfile::tempdir().unwrap();
    let mut big_events = String::new();
    for i in 0..30 {
        big_events.push_str(&format!("frame:RegisterEvent('UNRELATED_EVENT_{i}')\n"));
    }
    let index = snapshot(
        dir.path(),
        "ctx",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/StatusBarDoc.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Name = "SimpleStatusBarAPI", Type = "ScriptObject",
                    Functions = {
                        {
                            Name = "SetValue", Type = "Function",
                            SecretArguments = "AllowedWhenTainted",
                            SecretWhenUnitAuraRestricted = true,
                            Arguments = {
                                { Name = "value", Type = "number", Documentation = { "New bar value." } },
                                { Name = "spell", Type = "SpellIdentifier" },
                            },
                        },
                    },
                    Tables = {
                        {
                            Name = "StatusBarInterpolation", Type = "Enumeration",
                            Fields = { { Name = "Immediate", Type = "StatusBarInterpolation", EnumValue = 0 } },
                        },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SecretPredicatesDocumentation.lua",
                r#"local SecretPredicates = {
                    Tables = {},
                    Predicates = {
                        {
                            Name = "SecretWhenUnitAuraRestricted",
                            Type = "Secret",
                            Documentation = { "Value is secret while unit aura restrictions apply." },
                        },
                    },
                }
                APIDocumentation:AddDocumentationTable(SecretPredicates)"#,
            ),
            (
                "Interface/AddOns/Blizzard_SharedXML/CallbackRegistry.lua",
                "CallbackRegistryMixin = {}\nfunction CallbackRegistryMixin:RegisterCallback(event, cb)\n  return cb\nend\nEventRegistry = CreateFromMixins(CallbackRegistryMixin)\n",
            ),
            (
                "Interface/AddOns/Blizzard_Menu/Menu.lua",
                "BaseMenuDescriptionMixin = {}\nfunction BaseMenuDescriptionMixin:CreateCheckbox(label)\n  return label\nend\n",
            ),
            (
                "Interface/AddOns/Blizzard_SecureUI/SecureTemplates.xml",
                "<Ui>\n<Button name=\"DemoSecureTemplate\" virtual=\"true\">\n  <Size x=\"36\" y=\"36\"/>\n</Button>\n</Ui>\n",
            ),
            (
                "Interface/AddOns/Blizzard_UnitFrame/Noise.lua",
                &format!(
                    "local CreateCheckbox = CreateCheckbox\nlocal frame = CreateFrame('Frame')\n{big_events}\nfunction NoiseHandler()\n  frame:RegisterEvent('RELEVANT_EVENT')\n  BaseMenuDescriptionMixin:CreateCheckbox('x')\nend\n"
                ),
            ),
        ],
    );

    let bar_ctx = context(
        &index,
        &ContextQuery {
            name: "StatusBar:SetValue".into(),
            examples: Some(5),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(bar_ctx.name, "SimpleStatusBarAPI.SetValue");
    assert_eq!(bar_ctx.signatures.len(), 1);
    assert!(
        bar_ctx.types.iter().any(|t| t.name == "SpellIdentifier"),
        "{:#?}",
        bar_ctx.types
    );
    assert!(
        bar_ctx
            .predicates
            .iter()
            .any(|p| p.name == "SecretWhenUnitAuraRestricted"),
        "{:#?}",
        bar_ctx.predicates
    );

    let enum_ctx = context(
        &index,
        &ContextQuery {
            name: "Enum.StatusBarInterpolation".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert!(
        enum_ctx
            .signatures
            .iter()
            .any(|s| s.name == "StatusBarInterpolation"),
        "{enum_ctx:#?}"
    );

    let reg_ctx = context(
        &index,
        &ContextQuery {
            name: "EventRegistry:RegisterCallback".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(reg_ctx.name, "CallbackRegistryMixin.RegisterCallback");
    assert!(!reg_ctx.definitions.is_empty(), "{reg_ctx:#?}");

    let bare_ctx = context(
        &index,
        &ContextQuery {
            name: "CreateCheckbox".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert!(
        bare_ctx
            .declarations
            .iter()
            .any(|d| d.name == "BaseMenuDescriptionMixin.CreateCheckbox"),
        "{bare_ctx:#?}"
    );
    assert!(
        !bare_ctx
            .declarations
            .iter()
            .any(|d| d.name == "CreateCheckbox" && d.kind == "assignment"),
        "Upvalue cache must be excluded: {bare_ctx:#?}"
    );
    assert!(
        bare_ctx.related_events.len() <= 15
            && !bare_ctx
                .related_events
                .iter()
                .any(|e| e.starts_with("UNRELATED_EVENT_")),
        "File-wide events must not leak: {:#?}",
        bare_ctx.related_events
    );
    assert!(
        bare_ctx
            .related_events
            .iter()
            .any(|e| e == "RELEVANT_EVENT"),
        "{:#?}",
        bare_ctx.related_events
    );

    let tpl_ctx = context(
        &index,
        &ContextQuery {
            name: "DemoSecureTemplate".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(tpl_ctx.declarations[0].end_line, 4);
    assert!(
        tpl_ctx
            .definitions
            .iter()
            .any(|d| d.lines.iter().any(|l| l.contains("</Button>"))),
        "{tpl_ctx:#?}"
    );
}

#[test]
fn diff_with_filters_and_export_defs_multi_file_split() {
    let dir = tempfile::tempdir().unwrap();
    let before = snapshot(
        dir.path(),
        "v1",
        &[(
            "api.lua",
            r#"APIDocumentation:AddDocumentationTable({
                Namespace = "C_Test",
                Functions = {
                    { Name = "OldOnly", Type = "Function" },
                    { Name = "Changed", Type = "Function", Returns = { { Name = "a", Type = "number" }, { Name = "b", Type = "number" } } },
                },
            })"#,
        )],
    );
    let after = snapshot(
        dir.path(),
        "v2",
        &[(
            "api.lua",
            r#"APIDocumentation:AddDocumentationTable({
                Namespace = "C_Test",
                Functions = {
                    { Name = "NewOnly", Type = "Function", SecretReturns = true },
                    { Name = "Changed", Type = "Function", Returns = { { Name = "a", Type = "number" } } },
                },
            })"#,
        )],
    );
    let added = diff_with(
        &before,
        &after,
        &DiffOptions {
            filter: Some("newonly".into()),
            topic: Some("function".into()),
            change: Some(ChangeKind::Added),
            ..DiffOptions::default()
        },
    )
    .unwrap();
    assert_eq!(added.changes.items.len(), 1);
    assert_eq!(added.changes.items[0].name, "C_Test.NewOnly");
    assert!(added.changes.items[0].after_location.is_some());

    let modified = diff_with(
        &before,
        &after,
        &DiffOptions {
            change: Some(ChangeKind::Modified),
            ..DiffOptions::default()
        },
    )
    .unwrap();
    assert_eq!(modified.changes.items.len(), 1);
    assert!(
        modified.changes.items[0].summary.contains("-b:number"),
        "{:#?}",
        modified.changes.items[0]
    );

    let files = export_defs_files(&after, 2048).unwrap();
    assert!(
        files.len() >= 2,
        "expected multi-file split: {}",
        files.len()
    );
    assert!(files.iter().all(|(_, body)| body.len() <= 2048));
    let joined: String = files.iter().map(|(_, c)| c.as_str()).collect();
    assert!(files.iter().all(|(_, c)| c.starts_with("---@meta\n")));
    assert!(joined.contains("function CreateFrame("));
    assert!(joined.contains("---@class StatusBar:"));
    assert!(joined.contains("SecretReturns"));
    let out_dir = dir.path().join("defs_out");
    let small = export_defs_to_dir(&after, &out_dir, 2048).unwrap();
    let unrelated = out_dir.join("custom.d.lua");
    fs::write(&unrelated, "local keep = true").unwrap();
    let written = export_defs_to_dir(&after, &out_dir, DEFAULT_DEF_CHUNK_BYTES).unwrap();
    assert!(small.len() > written.len());
    assert!(small[written.len()..].iter().all(|p| !p.exists()));
    assert!(unrelated.is_file());
    assert!(!written.is_empty());
    assert!(written.iter().all(|p| p.is_file()));
}

#[test]
#[ignore = "real-snapshot verification against .tmp/eval-snapshots"]
fn verify_real_eval_snapshots() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let retail_path = root.join(".tmp/eval-snapshots/retail-12.1.5.lycsrc");
    let forever_path = root.join(".tmp/eval-snapshots/forever.lycsrc");
    let retail = SnapshotFile::open(&retail_path).unwrap();
    let forever = SnapshotFile::open(&forever_path).unwrap();

    // 1. Query metrics
    let cf_q = query(
        &retail,
        &Query {
            text: "CreateFrame".into(),
            limit: Some(10),
            ..Query::default()
        },
    )
    .unwrap();
    println!(
        "QUERY CreateFrame #1: {} ({}, {:?})",
        cf_q.items[0].name, cf_q.items[0].path, cf_q.items[0].layer
    );
    assert_eq!(cf_q.items[0].name, "CreateFrame");

    let et_q = query(
        &retail,
        &Query {
            text: "C_EncounterTimeline".into(),
            topic: Some(Topic::Api),
            limit: Some(25),
            ..Query::default()
        },
    )
    .unwrap();
    let et_ns = et_q.items.iter().filter(|h| h.kind == "namespace").count();
    let et_fn = et_q.items.iter().filter(|h| h.kind == "function").count();
    println!("QUERY C_EncounterTimeline: {et_ns} namespace rows, {et_fn} function rows");
    assert_eq!(et_ns, 1);
    assert!(et_fn >= 10);

    // 2. Context metrics
    for sym in [
        "UnitHealth",
        "UnitCastingInfo",
        "PLAYER_REGEN_DISABLED",
        "C_Spell.GetSpellInfo",
        "StatusBar:SetValue",
        "Enum.BagIndex",
        "EventRegistry:RegisterCallback",
        "CreateCheckbox",
        "SecureActionButtonTemplate",
    ] {
        let c = context(
            &retail,
            &ContextQuery {
                name: sym.into(),
                examples: Some(5),
                flow: sym == "UnitHealth" || sym == "canaccessvalue",
                ..ContextQuery::default()
            },
        )
        .unwrap();
        let bytes = serde_json::to_vec(&c).unwrap().len();
        println!(
            "CONTEXT {sym:30} -> name={:35} sigs={:2} types={:2} preds={:2} defs={:2} events={:2} ex={:2} bytes={bytes}",
            c.name,
            c.signatures.len(),
            c.types.len(),
            c.predicates.len(),
            c.definitions.len(),
            c.related_events.len(),
            c.examples.len()
        );
        assert!(
            c.related_events.len() <= 15,
            "{sym}: {:?}",
            c.related_events
        );
    }
    let can_ctx = context(
        &retail,
        &ContextQuery {
            name: "canaccessvalue".into(),
            examples: Some(5),
            flow: true,
            ..ContextQuery::default()
        },
    )
    .unwrap();
    let can_bytes = serde_json::to_vec(&can_ctx).unwrap().len();
    println!(
        "CONTEXT --flow canaccessvalue: bytes={can_bytes}, flow_findings={}",
        can_ctx.flow.as_ref().map_or(0, |f| f.findings.len())
    );
    assert_eq!(can_ctx.flow.as_ref().unwrap().findings.len(), 0);

    // 3. Export-defs multi-file split
    let def_files = export_defs_files(&retail, DEFAULT_DEF_CHUNK_BYTES).unwrap();
    let max_file = def_files.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
    println!(
        "EXPORT-DEFS retail: {} files, max file {} bytes",
        def_files.len(),
        max_file
    );
    assert!(max_file <= DEFAULT_DEF_CHUNK_BYTES);

    // 4. Diff filtered
    let d = diff_with(
        &forever,
        &retail,
        &DiffOptions {
            filter: Some("UnitAttackSpeed".into()),
            ..DiffOptions::default()
        },
    )
    .unwrap();
    println!(
        "DIFF UnitAttackSpeed: {} items, summary={:?}",
        d.changes.items.len(),
        d.changes.items.first().map(|c| &c.summary)
    );

    // 5. Wave 1 eval-b1, eval-b2, eval-b3 addons
    let check_addon = |label: &str,
                       path: std::path::PathBuf,
                       snap: &SnapshotFile,
                       product: ProductId,
                       flow: bool| {
        if !path.is_dir() {
            return;
        }
        let tree = read_addon(&path).unwrap();
        let v = validate(
            &tree,
            snap,
            &ValidateTarget {
                product,
                manifest: None,
                interface: None,
            },
            &ValidateOptions { flow },
        )
        .unwrap();
        let bytes = serde_json::to_vec(&v).unwrap().len();
        let flow_n = v.flow.as_ref().map_or(0, |f| f.findings.len());
        let flow_u = v.flow.as_ref().map_or(0, |f| f.unknown_count);
        println!(
            "VALIDATE {label:32} bytes={bytes:6} issues={:2} diags={:2} unres={:2} flow={flow_n:2} (unknown={flow_u:2})",
            v.issues.len(),
            v.diagnostics.len(),
            v.unresolved.len()
        );
        if !v.issues.is_empty() {
            println!(
                "   issues: {:?}",
                v.issues
                    .iter()
                    .map(|i| (&i.code, i.line, &i.detail))
                    .collect::<Vec<_>>()
            );
        }
        if !v.diagnostics.is_empty() {
            println!(
                "   diags:  {:?}",
                v.diagnostics
                    .iter()
                    .map(|d| (&d.code, d.location.line, &d.message))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(ref f) = v.flow
            && !f.findings.is_empty()
        {
            println!(
                "   flow:   {:?}",
                f.findings
                    .iter()
                    .map(|x| (x.kind, x.location.line, &x.subject, x.state))
                    .collect::<Vec<_>>()
            );
        }
    };

    for case in [
        "case1_healthbar",
        "case1_healthbar_buggy",
        "case2_auratracker_buggy",
        "case2_auratracker_fixed",
        "case3_spellcd",
        "case4_castbar",
        "case5_securebtn_clean",
        "case5_securebtn_buggy",
        "case6_secretsink_clean",
        "case6_secretsink_buggy",
        "case7_new121",
    ] {
        check_addon(
            &format!("b1/{case}"),
            root.join(".tmp/eval-b1").join(case),
            &retail,
            ProductId::Retail,
            true,
        );
    }
    for case in [
        "EvalAsyncLoader",
        "EvalContextMenu",
        "EvalEditModeFrame",
        "EvalMixinTracker",
        "EvalMixinTrackerBroken",
        "EvalScrollList",
    ] {
        check_addon(
            &format!("b2/{case}"),
            root.join(".tmp/eval-b2").join(case),
            &retail,
            ProductId::Retail,
            false,
        );
    }
    check_addon(
        "b3/NsGood",
        root.join(".tmp/eval-b3/t15/NsGood"),
        &retail,
        ProductId::Retail,
        false,
    );
    check_addon(
        "b3/NsBad",
        root.join(".tmp/eval-b3/t15/NsBad"),
        &retail,
        ProductId::Retail,
        false,
    );
    check_addon(
        "b3/OrderProbe",
        root.join(".tmp/eval-b3/t15/OrderProbe"),
        &retail,
        ProductId::Retail,
        false,
    );
    check_addon(
        "b3/DualGood(retail)",
        root.join(".tmp/eval-b3/t16/DualGood"),
        &retail,
        ProductId::Retail,
        false,
    );
    check_addon(
        "b3/DualGood(forever)",
        root.join(".tmp/eval-b3/t16/DualGood"),
        &forever,
        ProductId::Forever,
        false,
    );
    check_addon(
        "b3/Gauntlet",
        root.join(".tmp/eval-b3/t17/Gauntlet"),
        &retail,
        ProductId::Retail,
        true,
    );
    check_addon(
        "b3/BagCounter(forever)",
        root.join(".tmp/eval-b3/t19/BagCounter"),
        &forever,
        ProductId::Forever,
        true,
    );
}

#[test]
fn snapshot_calls_remain_advisory_and_transitive_mixins_resolve() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "observed",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SpellDoc.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_Spell",
                    Functions = { { Name = "GetSpellInfo", Type = "Function" } },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_Collections/Mainline/ToyBox.lua",
                "function UpdateToys(id)\n  local itemID, name = C_ToyBox.GetToyInfo(id)\n  if PlayerHasToy(id) and IsInRaid() then\n    return GetNumGroupMembers(), itemID, name\n  end\nend\n",
            ),
            (
                "Interface/AddOns/Blizzard_Deprecated/Deprecated.lua",
                "function LegacyWrapper()\n  return UnitBuff('player', 1), C_Legacy.Dead()\nend\n",
            ),
            (
                "Interface/AddOns/Blizzard_SharedXML/Mainline/TitledPanel.lua",
                "TitledPanelMixin = {}\nfunction TitledPanelMixin:SetTitle(title)\n  self._title = title\nend\nPortraitFrameMixin = CreateFromMixins(TitledPanelMixin)\nfunction PortraitFrameMixin:SetPortraitToAsset(tex)\n  self._tex = tex\nend\n",
            ),
            (
                "Interface/AddOns/Blizzard_SharedXML/Mainline/PortraitFrame.xml",
                r#"<Ui><Frame name="PortraitFrameTemplate" mixin="PortraitFrameMixin" virtual="true"/></Ui>"#,
            ),
        ],
    );
    let addon = AddonTree {
        manifests: vec!["Probe/Probe.toc".into()],
        files: [
            (
                "Probe/Probe.toc".into(),
                b"## Interface: 120105\nMain.lua\nPanel.xml\n".to_vec(),
            ),
            (
                "Probe/Main.lua".into(),
                b"local function Check(id)\n  local itemID, toyName = C_ToyBox.GetToyInfo(id)\n  local count = GetNumGroupMembers()\n  if itemID and toyName and PlayerHasToy(id) and IsInRaid() and count > 0 then\n    print(toyName)\n  end\nend\nCheck(1)\nMyPanelMixin = {}\nfunction MyPanelMixin:OnLoad()\n  self:SetTitle('Hello')\n  self:SetPortraitToAsset('tex')\nend\n".to_vec(),
            ),
            (
                "Probe/Panel.xml".into(),
                b"<Ui><Frame name=\"ProbePanel\" inherits=\"PortraitFrameTemplate\" mixin=\"MyPanelMixin\"><Scripts><OnLoad method=\"OnLoad\"/></Scripts></Frame></Ui>".to_vec(),
            ),
        ]
        .into(),
        ..AddonTree::default()
    };
    let clean = validate(
        &addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions::default(),
    )
    .unwrap();
    assert!(
        clean.issues.is_empty(),
        "expected 0 issues: {:#?}",
        clean.issues
    );
    assert!(
        clean
            .diagnostics
            .iter()
            .all(|d| d.code == "undefined-global" && d.severity == Some(3)),
        "{:?}",
        clean.diagnostics
    );
    for name in ["PlayerHasToy", "IsInRaid", "GetNumGroupMembers", "C_ToyBox"] {
        assert!(clean.diagnostics.iter().any(|d| d.message.contains(name)));
    }

    // Deprecated files and non-existent methods on documented C_* namespaces must STILL be flagged.
    let buggy = AddonTree {
        manifests: vec!["Bad/Bad.toc".into()],
        files: [
            (
                "Bad/Bad.toc".into(),
                b"## Interface: 120105\nBad.lua\n".to_vec(),
            ),
            (
                "Bad/Bad.lua".into(),
                b"UnitBuff('player', 1)\nC_Legacy.Dead()\nC_Spell.DoesNotExist()\n".to_vec(),
            ),
        ]
        .into(),
        ..AddonTree::default()
    };
    let bad = validate(
        &buggy,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions::default(),
    )
    .unwrap();
    assert!(
        bad.issues
            .iter()
            .any(|i| i.code == "api-deprecated" && i.detail.contains("UnitBuff")),
        "{:#?}",
        bad.issues
    );
    assert!(
        !bad.issues
            .iter()
            .any(|i| i.code == "api-unavailable" && i.detail == "C_Legacy.Dead"),
        "{:#?}",
        bad.issues
    );
    assert!(
        bad.issues
            .iter()
            .any(|i| i.code == "api-unavailable" && i.detail == "C_Spell.DoesNotExist"),
        "{:#?}",
        bad.issues
    );
}

#[test]
fn context_caps_large_types_namespaces_dedups_enum_and_normalizes_query_refs_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let mut big_enum_fields = String::new();
    for i in 0..45 {
        big_enum_fields.push_str(&format!(
            "{{ Name = \"Unit{i}\", Type = \"UnitTokenType\", EnumValue = {i} }},\n"
        ));
    }
    let mut big_ns_funcs = String::new();
    for i in 0..30 {
        big_ns_funcs.push_str(&format!(
            "{{ Name = \"Func{i:02}\", Type = \"Function\" }},\n"
        ));
    }
    let mut soundkit_lua = String::from("SOUNDKIT = {\n");
    for i in 0..60 {
        soundkit_lua.push_str(&format!("  SOUND_{i} = {i},\n"));
    }
    soundkit_lua.push_str("}\n");

    let index = snapshot(
        dir.path(),
        "polish4",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/Doc.lua",
                &format!(
                    r#"APIDocumentation:AddDocumentationTable({{
                        Name = "SimpleScriptRegionResizingAPI", Type = "ScriptObject",
                        Functions = {{
                            {{ Name = "SetPoint", Type = "Function", Arguments = {{ {{ Name = "point", Type = "string" }} }} }},
                        }},
                    }})
                    APIDocumentation:AddDocumentationTable({{
                        Namespace = "C_BigNs",
                        Functions = {{
                            {big_ns_funcs}
                        }},
                        Events = {{
                            {{
                                Name = "BigUnitEvent", Type = "Event", LiteralName = "BIG_UNIT_EVENT",
                                Payload = {{ {{ Name = "unit", Type = "UnitTokenType" }} }},
                            }},
                        }},
                        Tables = {{
                            {{
                                Name = "UnitTokenType", Type = "Enumeration",
                                Fields = {{ {big_enum_fields} }},
                            }},
                            {{
                                Name = "InventoryType", Type = "Enumeration",
                                Fields = {{
                                    {{ Name = "IndexHeadType", Type = "InventoryType", EnumValue = 1 }},
                                    {{ Name = "IndexChestType", Type = "InventoryType", EnumValue = 5 }},
                                }},
                            }},
                        }},
                    }})"#
                ),
            ),
            (
                "Interface/AddOns/Blizzard_SharedXML/SoundKitConstants.lua",
                &soundkit_lua,
            ),
            (
                "Interface/AddOns/Blizzard_UI/Main.lua",
                "function Layout(frame)\n  frame:SetPoint('CENTER')\nend\n",
            ),
        ],
    );

    // 1. Inline types field cap (>30 -> 25)
    let ev = context(
        &index,
        &ContextQuery {
            name: "BIG_UNIT_EVENT".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(ev.types.len(), 1);
    assert_eq!(ev.types[0].fields.len(), 25);
    assert!(ev.truncated);
    assert!(
        ev.truncated_sections.contains(&"types".to_owned()),
        "{:?}",
        ev.truncated_sections
    );
    assert!(
        ev.notes
            .iter()
            .any(|n| n.contains("UnitTokenType truncated to 25 of 45 fields")),
        "{:?}",
        ev.notes
    );

    // 2. Namespace cap (>20 -> 20 signatures & declarations)
    let ns = context(
        &index,
        &ContextQuery {
            name: "C_BigNs".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(ns.signatures.len(), 20);
    assert!(ns.declarations.len() <= 20);
    assert!(ns.truncated);
    assert!(
        ns.truncated_sections.contains(&"signatures".to_owned()),
        "{:?}",
        ns.truncated_sections
    );
    assert!(
        ns.notes
            .iter()
            .any(|n| n.contains("Namespace C_BigNs truncated to 20 of 30 functions")),
        "{:?}",
        ns.notes
    );

    // 3. Deduplicate primary Enum from `types`
    let inv = context(
        &index,
        &ContextQuery {
            name: "Enum.InventoryType".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(inv.signatures.len(), 1);
    assert!(
        !inv.types.iter().any(|t| t.name == "InventoryType"),
        "primary enum must not be duplicated into types: {:#?}",
        inv.types
    );

    // 4. Long definition slice sets truncated + truncated_sections = ["definitions"]
    let sk = context(
        &index,
        &ContextQuery {
            name: "SOUNDKIT".into(),
            examples: Some(3),
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert!(sk.truncated, "{sk:#?}");
    assert!(
        sk.truncated_sections.contains(&"definitions".to_owned()),
        "{:?}",
        sk.truncated_sections
    );
    assert!(sk.definitions[0].truncated, "{:#?}", sk.definitions[0]);

    // 5. query & refs alias normalization
    let q_sp = query(
        &index,
        &Query {
            text: "Frame:SetPoint".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    assert_eq!(
        q_sp.items[0].name, "SimpleScriptRegionResizingAPI.SetPoint",
        "{:#?}",
        q_sp.items
    );

    let q_enum = query(
        &index,
        &Query {
            text: "Enum.InventoryType".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    assert_eq!(q_enum.items[0].name, "InventoryType", "{:#?}", q_enum.items);

    let r_sp = refs(
        &index,
        &RefQuery {
            name: "Frame:SetPoint".into(),
            direction: Direction::Incoming,
            ..RefQuery::default()
        },
    )
    .unwrap();
    assert!(
        r_sp.items.iter().any(|e| e.to == "frame.SetPoint"),
        "{:#?}",
        r_sp.items
    );
}

#[test]
fn undocumented_observed_c_namespace_allowed_while_documented_namespace_rejects_unknown_method() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "undoc-c-ns",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/CalendarDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_Calendar",
                    Functions = {
                        { Name = "GetNumDayEvents", Type = "Function" },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_Collections/Blizzard_HeirloomCollection.lua",
                "function UpdateHeirlooms() return C_Heirloom.GetNumDisplayedHeirlooms() end\n",
            ),
        ],
    );

    let clean_addon = AddonTree {
        manifests: vec!["Col/Col.toc".into()],
        files: [
            (
                "Col/Col.toc".into(),
                b"## Interface: 120105\nMain.lua\n".to_vec(),
            ),
            (
                "Col/Main.lua".into(),
                b"local n = C_Heirloom.GetNumHeirlooms()\nlocal _ = n\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect(),
        ..AddonTree::default()
    };
    let clean = validate(
        &clean_addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions { flow: false },
    )
    .unwrap();
    assert!(
        clean.issues.is_empty(),
        "undocumented observed C_Heirloom namespace should not emit api-unavailable: {:#?}",
        clean.issues
    );
    assert!(
        clean
            .diagnostics
            .iter()
            .any(|d| d.code == "undefined-global"
                && d.severity == Some(3)
                && d.message.contains("C_Heirloom")),
        "expected advisory for undocumented C_Heirloom: {:#?}",
        clean.diagnostics
    );

    let bad_addon = AddonTree {
        manifests: vec!["Cal/Cal.toc".into()],
        files: [
            (
                "Cal/Cal.toc".into(),
                b"## Interface: 120105\nMain.lua\n".to_vec(),
            ),
            (
                "Cal/Main.lua".into(),
                b"local d = C_Calendar.GetDate()\nlocal _ = d\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect(),
        ..AddonTree::default()
    };
    let bad = validate(
        &bad_addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions { flow: false },
    )
    .unwrap();
    assert!(
        bad.issues
            .iter()
            .any(|i| i.code == "api-unavailable" && i.detail == "C_Calendar.GetDate"),
        "documented C_Calendar must still reject unknown C_Calendar.GetDate: {:#?}",
        bad.issues
    );
}

#[test]
fn partially_documented_namespace_recognizes_only_exact_active_blizzard_calls() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "partial-pet-journal",
        &[
            (
                "Blizzard_APIDocumentationGenerated/PetJournalInfoDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({Namespace="C_PetJournal",
             Functions={{Name="GetNumPets",Type="Function"}}})"#,
            ),
            (
                "Blizzard_Collections/Pets.lua",
                "C_PetJournal.GetPetInfoBySpeciesID(1)\nlocal C_PetJournal = {}; C_PetJournal.OnlyLocal()",
            ),
            ("Blizzard_Deprecated/Pets.lua", "C_PetJournal.Old()"),
            (
                "Blizzard_Collections/Blizzard_Collections.toc",
                "## Interface: 120105\nPets.lua",
            ),
            (
                "Blizzard_Collections/Unloaded.lua",
                "C_PetJournal.OnlyUnloaded()",
            ),
        ],
    );
    let addon = AddonTree {
        manifests: vec!["Test/Test.toc".into()],
        files: [
            ("Test/Test.toc".into(), b"## Interface: 120105\nTest.lua".to_vec()),
            ("Test/Test.lua".into(), b"C_PetJournal.GetPetInfoBySpeciesID(1)\nC_PetJournal.DoesNotExist()\nC_PetJournal.Old()\nC_PetJournal.OnlyLocal()\nC_PetJournal.OnlyUnloaded()".to_vec()),
        ].into(),
        ..AddonTree::default()
    };
    let report = validate(
        &addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions { flow: false },
    )
    .unwrap();
    let missing: std::collections::BTreeSet<_> = report
        .issues
        .iter()
        .filter(|i| i.code == "api-unavailable")
        .map(|i| i.detail.as_str())
        .collect();
    assert_eq!(
        missing,
        [
            "C_PetJournal.DoesNotExist",
            "C_PetJournal.Old",
            "C_PetJournal.OnlyLocal",
            "C_PetJournal.OnlyUnloaded"
        ]
        .into()
    );
}

#[test]
fn single_toc_with_mismatched_folder_name_is_auto_selected() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "single-toc",
        &[(
            "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitDocumentation.lua",
            r#"APIDocumentation:AddDocumentationTable({
                Functions = { { Name = "UnitName", Type = "Function" } },
            })"#,
        )],
    );
    let addon = AddonTree {
        manifests: vec!["MyFolderV2/ActualAddon.toc".into()],
        files: [
            (
                "MyFolderV2/ActualAddon.toc".into(),
                b"## Interface: 120105\nMain.lua\n".to_vec(),
            ),
            (
                "MyFolderV2/Main.lua".into(),
                b"local _ = UnitName('player')\n".to_vec(),
            ),
        ]
        .into_iter()
        .collect(),
        ..AddonTree::default()
    };
    let report = validate(
        &addon,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateOptions { flow: false },
    )
    .unwrap();
    assert_eq!(report.manifest, "MyFolderV2/ActualAddon.toc");
    assert!(report.issues.is_empty(), "{:#?}", report.issues);
}

#[test]
fn widget_alias_context_returns_examples_and_filters_deprecated_glue_and_other_flavors() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "filter-examples",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SimpleScriptRegionResizingAPIDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Name = "SimpleScriptRegionResizingAPI",
                    Type = "ScriptObject",
                    Functions = { { Name = "SetPoint", Type = "Function" } },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitAuraDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_UnitAuras",
                    Functions = { { Name = "GetAuraDataByIndex", Type = "Function" } },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_GlueXML/Mainline/AccountLogin.lua",
                "function GlueLogin() AccountLogin:SetPoint('CENTER') end\n",
            ),
            (
                "Interface/AddOns/Blizzard_AchievementUI/Cata/Blizzard_AchievementUI.lua",
                "function CataAch() AchievementFrame:SetPoint('CENTER') end\n",
            ),
            (
                "Interface/AddOns/Blizzard_UnitFrame/Mainline/UnitFrame.lua",
                "function UnitFrame_Update(f) f:SetPoint('TOPLEFT') end\n",
            ),
            (
                "Interface/AddOns/Blizzard_Deprecated/Classic/Deprecated_Auras.lua",
                "function OldAura() return C_UnitAuras.GetAuraDataByIndex('player', 1) end\n",
            ),
            (
                "Interface/AddOns/Blizzard_MawBuffs/Blizzard_MawBuffs.lua",
                "function MawUpdate() return C_UnitAuras.GetAuraDataByIndex('player', 1) end\n",
            ),
        ],
    );

    let ctx_sp = context(
        &index,
        &ContextQuery {
            name: "Frame:SetPoint".into(),
            examples: Some(5),
            flow: false,
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert!(
        !ctx_sp.examples.is_empty(),
        "Frame:SetPoint context should fall back to *.SetPoint examples: {ctx_sp:#?}"
    );
    assert!(
        ctx_sp
            .examples
            .iter()
            .all(|u| !u.edge.location.path.contains("Blizzard_GlueXML")
                && !u.edge.location.path.contains("/Cata/")),
        "Frame:SetPoint context examples must filter GlueXML and wrong-flavor paths: {:#?}",
        ctx_sp.examples
    );

    let ctx_aura = context(
        &index,
        &ContextQuery {
            name: "C_UnitAuras.GetAuraDataByIndex".into(),
            examples: Some(5),
            flow: false,
            ..ContextQuery::default()
        },
    )
    .unwrap();
    assert_eq!(ctx_aura.examples.len(), 1, "{:#?}", ctx_aura.examples);
    assert!(
        ctx_aura.examples[0]
            .edge
            .location
            .path
            .contains("Blizzard_MawBuffs"),
        "{:#?}",
        ctx_aura.examples
    );

    let retail_refs = refs(
        &index,
        &RefQuery {
            name: "Frame:SetPoint".into(),
            direction: Direction::Incoming,
            product: Some(ProductId::Retail),
            ..RefQuery::default()
        },
    )
    .unwrap();
    assert_eq!(retail_refs.items.len(), 1, "{:#?}", retail_refs.items);
    assert!(
        retail_refs.items[0]
            .location
            .path
            .contains("Blizzard_UnitFrame/Mainline/"),
        "{:#?}",
        retail_refs.items
    );

    let classic_refs = refs(
        &index,
        &RefQuery {
            name: "Frame:SetPoint".into(),
            direction: Direction::Incoming,
            product: Some(ProductId::Classic),
            ..RefQuery::default()
        },
    )
    .unwrap();
    assert_eq!(classic_refs.items.len(), 1, "{:#?}", classic_refs.items);
    assert!(
        classic_refs
            .items
            .iter()
            .all(|e| !e.location.path.contains("/Mainline/")
                && !e.location.path.contains("Blizzard_GlueXML")),
        "{:#?}",
        classic_refs.items
    );

    // Forever uses Mainline + Camelot, so Mainline files are included while Cata/Glue are excluded.
    let forever_refs = refs(
        &index,
        &RefQuery {
            name: "Frame:SetPoint".into(),
            direction: Direction::Incoming,
            product: Some(ProductId::Forever),
            ..RefQuery::default()
        },
    )
    .unwrap();
    assert_eq!(forever_refs.items.len(), 1, "{:#?}", forever_refs.items);
    assert!(
        forever_refs
            .items
            .iter()
            .all(|e| e.location.path.contains("/Mainline/")
                && !e.location.path.contains("/Cata/")
                && !e.location.path.contains("Blizzard_GlueXML")),
        "{:#?}",
        forever_refs.items
    );
}

#[test]
#[ignore = "real-snapshot wave2 verification against LocalAppData cached snapshots"]
fn verify_wave2_real_cached_snapshots() {
    let local_app = std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA");
    let snap_dir = std::path::PathBuf::from(local_app).join("LycheeDev/cache/snapshots");
    let retail =
        SnapshotFile::open(&snap_dir.join("297d7aaaa736f346b3e036f38ee088eaf7f8c07f.lycsrc"))
            .unwrap();
    let forever =
        SnapshotFile::open(&snap_dir.join("734f065329cff4992835b01a84f210a297db91b6.lycsrc"))
            .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();

    let check = |label: &str, rel: &str, snap: &SnapshotFile, product: ProductId, flow: bool| {
        let tree = read_addon(&root.join(rel)).unwrap();
        let v = validate(
            &tree,
            snap,
            &ValidateTarget {
                product,
                manifest: None,
                interface: None,
            },
            &ValidateOptions { flow },
        )
        .unwrap();
        println!(
            "W2 {label:32} issues={} diags={} unres={} flow={}",
            v.issues.len(),
            v.diagnostics.len(),
            v.unresolved.len(),
            v.flow.as_ref().map_or(0, |f| f.findings.len()),
        );
        for i in &v.issues {
            println!("   ISSUE: {} {}:{} {}", i.code, i.path, i.line, i.detail);
        }
        for d in &v.diagnostics {
            println!(
                "   DIAG:  {} {}:{} {}",
                d.code, d.location.path, d.location.line, d.message
            );
        }
        if let Some(ref f) = v.flow {
            for x in &f.findings {
                println!(
                    "   FLOW:  {:?} {}:{} {} ({:?})",
                    x.kind, x.location.path, x.location.line, x.subject, x.state
                );
            }
        }
        v
    };

    check(
        "B1/case2-raid-roster",
        ".tmp/eval-w2-b1/case2-raid-roster",
        &retail,
        ProductId::Retail,
        true,
    );
    check(
        "B1/case3-power-clean",
        ".tmp/eval-w2-b1/case3-power-clean",
        &retail,
        ProductId::Retail,
        true,
    );
    check(
        "B1/case4-secure-unit-buggy",
        ".tmp/eval-w2-b1/case4-secure-unit-buggy",
        &retail,
        ProductId::Retail,
        true,
    );
    check(
        "B1/case4-secure-unit-clean",
        ".tmp/eval-w2-b1/case4-secure-unit-clean",
        &retail,
        ProductId::Retail,
        true,
    );
    check(
        "B2/Case09_QuestHelper",
        ".tmp/eval-w2-b2/addons/Case09_QuestHelper",
        &retail,
        ProductId::Retail,
        false,
    );
    check(
        "B2/Case11_MountToyBrowser",
        ".tmp/eval-w2-b2/addons/Case11_MountToyBrowser",
        &retail,
        ProductId::Retail,
        false,
    );
    check(
        "B2/Case13_TabbedPortraitClean",
        ".tmp/eval-w2-b2/addons/Case13_TabbedPortraitClean",
        &retail,
        ProductId::Retail,
        false,
    );
    check(
        "B2/Case13_TabbedPortraitBroken",
        ".tmp/eval-w2-b2/addons/Case13_TabbedPortraitBroken",
        &retail,
        ProductId::Retail,
        false,
    );
    check(
        "B3/Case17_FiveBugs",
        ".tmp/eval-w2-b3/Case17_FiveBugs",
        &retail,
        ProductId::Retail,
        true,
    );
    check(
        "B3/Case19_ForeverMail",
        ".tmp/eval-w2-b3/Case19_ForeverMail",
        &forever,
        ProductId::Forever,
        false,
    );

    for sym in [
        "NAME_PLATE_UNIT_ADDED",
        "C_QuestLog",
        "Enum.InventoryType",
        "SOUNDKIT",
    ] {
        let c = context(
            &retail,
            &ContextQuery {
                name: sym.into(),
                examples: Some(5),
                ..ContextQuery::default()
            },
        )
        .unwrap();
        let bytes = serde_json::to_vec(&c).unwrap().len();
        println!(
            "CTX {sym:24} bytes={bytes:6} sigs={}({}) types={}({}) decls={}({}) defs={} ex={}({}) trunc={} sections={:?} notes={:?}",
            c.signatures.len(),
            serde_json::to_vec(&c.signatures).unwrap().len(),
            c.types.len(),
            serde_json::to_vec(&c.types).unwrap().len(),
            c.declarations.len(),
            serde_json::to_vec(&c.declarations).unwrap().len(),
            c.definitions.len(),
            c.examples.len(),
            serde_json::to_vec(&c.examples).unwrap().len(),
            c.truncated,
            c.truncated_sections,
            c.notes
        );
    }
    let q_fp = query(
        &retail,
        &Query {
            text: "Frame:SetPoint".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    println!(
        "QUERY Frame:SetPoint #1: {:?} ({:?})",
        q_fp.items.first().map(|h| &h.name),
        q_fp.items.first().map(|h| h.layer)
    );
    let q_ei = query(
        &retail,
        &Query {
            text: "Enum.InventoryType".into(),
            limit: Some(5),
            ..Query::default()
        },
    )
    .unwrap();
    println!(
        "QUERY Enum.InventoryType #1: {:?} ({:?})",
        q_ei.items.first().map(|h| &h.name),
        q_ei.items.first().map(|h| h.layer)
    );
    let r_fp = refs(
        &retail,
        &RefQuery {
            name: "Frame:SetPoint".into(),
            direction: Direction::Incoming,
            limit: Some(5),
            ..RefQuery::default()
        },
    )
    .unwrap();
    println!(
        "REFS Frame:SetPoint count={} first={:?}",
        r_fp.items.len(),
        r_fp.items.first().map(|r| &r.to)
    );
}

#[test]
fn directory_snapshot_indexes_third_party_addon_deterministically_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let addon = dir.path().join("MyThirdParty");
    fs::create_dir_all(addon.join(".git")).unwrap();
    fs::create_dir_all(addon.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(addon.join("Core")).unwrap();
    fs::write(addon.join(".git/ignored.lua"), "IgnoredGlobal = 1\n").unwrap();
    fs::write(
        addon.join("node_modules/pkg/ignored.lua"),
        "IgnoredNpm = 1\n",
    )
    .unwrap();
    fs::write(
        addon.join("MyThirdParty.toc"),
        "## Interface: 120105\nCore\\Search.lua\n",
    )
    .unwrap();
    fs::write(
        addon.join("Core/Search.lua"),
        "MyAddonSearch = {}\nfunction MyAddonSearch:RunQuery(term)\n  return term\nend\n",
    )
    .unwrap();

    let tree1 = lychee_source::git_store::SourceTree::from_directory(&addon).unwrap();
    let tree2 = lychee_source::git_store::SourceTree::from_directory(&addon).unwrap();
    assert_eq!(tree1.commit, tree2.commit);
    assert_eq!(tree1.commit.len(), 64);
    assert_eq!(tree1.files.len(), 2);

    let snap_path = dir.path().join("dir.lycsrc");
    Snapshot::from_directory(&addon)
        .unwrap()
        .publish(&snap_path)
        .unwrap();
    let index = SnapshotFile::open(&snap_path).unwrap();
    let hits = query(
        &index,
        &Query {
            text: "MyAddonSearch".into(),
            ..Query::default()
        },
    )
    .unwrap();
    assert!(
        hits.items
            .iter()
            .any(|h| h.name == "MyAddonSearch.RunQuery" && h.path == "Core/Search.lua"),
        "{:#?}",
        hits.items
    );
    let ignored = query(
        &index,
        &Query {
            text: "IgnoredGlobal".into(),
            ..Query::default()
        },
    )
    .unwrap();
    assert!(ignored.items.is_empty(), "{:#?}", ignored.items);
}

#[test]
fn multi_flavor_choose_toc_and_classic_legacy_globals_work_across_all_six_products() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "six-products",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Functions = { { Name = "UnitName", Type = "Function" } },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_Collections/Classic/MountCollection.lua",
                "function GetSpellInfo(id) return id end\n",
            ),
            (
                "Interface/AddOns/Blizzard_Deprecated/Blizzard_Deprecated.toc",
                "Classic/Deprecated_1_15_8.lua [AllowLoadGameType classic]\n",
            ),
            (
                "Interface/AddOns/Blizzard_Deprecated/Classic/Deprecated_1_15_8.lua",
                "UnitBuff = function(unit, i) return unit, i end\n",
            ),
        ],
    );

    let addon_root = dir.path().join("AddOns");
    let multi = addon_root.join("MultiFlavor");
    fs::create_dir_all(&multi).unwrap();
    fs::write(multi.join("dd_author.toc"), "## Author: Manager\n").unwrap();
    fs::write(
        multi.join("MultiFlavor_Mainline.toc"),
        "## Interface: 120105\nMain.lua\n",
    )
    .unwrap();
    fs::write(
        multi.join("MultiFlavor-Mists.toc"),
        "## Interface: 50504\nClassic.lua\n",
    )
    .unwrap();
    fs::write(
        multi.join("MultiFlavor-Vanilla.toc"),
        "## Interface: 11509\nClassic.lua\n",
    )
    .unwrap();
    fs::write(
        multi.join("MultiFlavor-BCC.toc"),
        "## Interface: 20506\nClassic.lua\n",
    )
    .unwrap();
    fs::write(
        multi.join("MultiFlavor-WOTLKC.toc"),
        "## Interface: 38002\nClassic.lua\n",
    )
    .unwrap();
    fs::write(
        multi.join("MultiFlavor_Forever.toc"),
        "## Interface: 16001\nMain.lua\n",
    )
    .unwrap();
    fs::write(multi.join("Main.lua"), "local _ = UnitName('player')\n").unwrap();
    fs::write(
        multi.join("Classic.lua"),
        "local a = GetSpellInfo(133)\nlocal b = UnitBuff('player', 1)\nlocal _ = a, b\n",
    )
    .unwrap();

    let tree = read_addon(&multi).unwrap();
    for (product, expected_toc) in [
        (ProductId::Retail, "MultiFlavor/MultiFlavor_Mainline.toc"),
        (ProductId::Classic, "MultiFlavor/MultiFlavor-Mists.toc"),
        (ProductId::ClassicEra, "MultiFlavor/MultiFlavor-Vanilla.toc"),
        (ProductId::Anniversary, "MultiFlavor/MultiFlavor-BCC.toc"),
        (ProductId::Titan, "MultiFlavor/MultiFlavor-WOTLKC.toc"),
        (ProductId::Forever, "MultiFlavor/MultiFlavor_Forever.toc"),
    ] {
        let report = validate(
            &tree,
            &index,
            &ValidateTarget {
                product,
                manifest: None,
                interface: None,
            },
            &ValidateOptions::default(),
        )
        .unwrap();
        assert_eq!(report.manifest, expected_toc, "{product:?}");
        assert!(
            report.issues.is_empty(),
            "{product:?} should have 0 issues (no false api-deprecated on Classic): {:#?}",
            report.issues
        );
        assert!(
            report.diagnostics.is_empty(),
            "{product:?} should have 0 diagnostics: {:#?}",
            report.diagnostics
        );
    }

    // Retail and Forever MUST still flag GetSpellInfo and UnitBuff as api-deprecated.
    let retail_bad = AddonTree {
        manifests: vec!["Legacy/Legacy.toc".into()],
        files: [
            (
                "Legacy/Legacy.toc".into(),
                b"## Interface: 120105, 16001\nBad.lua\n".to_vec(),
            ),
            (
                "Legacy/Bad.lua".into(),
                b"GetSpellInfo(133)\nUnitBuff('player', 1)\n".to_vec(),
            ),
        ]
        .into(),
        ..AddonTree::default()
    };
    for product in [ProductId::Retail, ProductId::Forever] {
        let report = validate(
            &retail_bad,
            &index,
            &ValidateTarget {
                product,
                manifest: None,
                interface: None,
            },
            &ValidateOptions::default(),
        )
        .unwrap();
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.code == "api-deprecated" && i.detail.contains("GetSpellInfo")),
            "{product:?}: {:#?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.code == "api-deprecated" && i.detail.contains("UnitBuff")),
            "{product:?}: {:#?}",
            report.issues
        );
    }
}

#[test]
fn validate_satisfies_sibling_addons_and_exports_library_globals_without_polluting_primary() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "siblings",
        &[(
            "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitDocumentation.lua",
            r#"APIDocumentation:AddDocumentationTable({
                Functions = { { Name = "UnitName", Type = "Function" } },
            })"#,
        )],
    );

    let addons = dir.path().join("AddOns");
    let libstub = addons.join("LibStub");
    fs::create_dir_all(&libstub).unwrap();
    // Deliberately older interface in sibling to prove sibling interface mismatch doesn't fail primary!
    fs::write(
        libstub.join("LibStub.toc"),
        "## Interface: 100000\nLibStub.lua\n",
    )
    .unwrap();
    fs::write(
        libstub.join("LibStub.lua"),
        "LibStub = {}\nfunction LibStub:GetLibrary(name) return name end\n",
    )
    .unwrap();

    let sibling_only = addons.join("BigWigs_Core");
    fs::create_dir_all(&sibling_only).unwrap();
    fs::write(
        sibling_only.join("BigWigs_Core_Mainline.toc"),
        "## Interface: 120105\nCore.lua\n",
    )
    .unwrap();
    fs::write(
        sibling_only.join("Core.lua"),
        "BigWigs = {}\nfunction BigWigs:RegisterBoss(name) return name end\n",
    )
    .unwrap();

    fs::write(sibling_only.join("Unloaded.lua"), "OnlyInUnloadedFile = {}").unwrap();
    let primary = addons.join("MyBossMod");
    fs::create_dir_all(&primary).unwrap();
    fs::write(
        primary.join("MyBossMod.toc"),
        "## Interface: 120105\n## Dependencies: BigWigs_Core\n## OptionalDeps: LibStub\nBoss.lua\n",
    )
    .unwrap();
    fs::write(
        primary.join("Boss.lua"),
        "local lib = LibStub:GetLibrary('AceAddon-3.0')\nBigWigs:RegisterBoss(lib)\nlocal _ = UnitName('player')\nprint(OnlyInUnloadedFile)\n",
    )
    .unwrap();

    let tree = read_addon(&primary).unwrap();
    assert!(tree.sibling_addons.contains("libstub"));
    assert!(tree.sibling_addons.contains("bigwigs_core"));
    let report = validate(
        &tree,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: None,
        },
        &ValidateOptions::default(),
    )
    .unwrap();
    assert!(report.issues.is_empty(), "{:#?}", report.issues);
    assert_eq!(report.diagnostics.len(), 1, "{:#?}", report.diagnostics);
    assert_eq!(report.diagnostics[0].code, "undefined-global");
    assert!(report.diagnostics[0].message.contains("OnlyInUnloadedFile"));
}

#[test]
fn validation_uses_snapshot_and_addon_environment_without_masking_typos() {
    use lychee_source::ops::{ValidateDetail, validate_with_interfaces};
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "ptr",
        &[
            (
                "Interface/AddOns/Blizzard_Example/Blizzard_Example.toc",
                "## Interface: 130000\nExample.lua\nExample.xml",
            ),
            (
                "Interface/AddOns/Blizzard_Example/NotLoaded.lua",
                "UNEXPORTED_SYMBOL = 3",
            ),
            (
                "Interface/AddOns/Blizzard_Example/Example.lua",
                "local PRIVATE_CAPS='unused'\nfunction supportedApi() return LOCALIZED_LABEL end\nif SomeSiblingGlobal then SomeSiblingGlobal() end\nif optionalToggle then ConditionalTable = {} end",
            ),
            (
                "Interface/AddOns/Blizzard_Example/Example.xml",
                r#"<Ui><FontFamily name="SnapshotFont" virtual="true"/><Button name="SnapshotWidget" text="TOKEN_FROM_XML"/></Ui>"#,
            ),
        ],
    );
    let source = r#"local dict={COPIED_KEY="copied"}
for k,v in pairs(dict) do _G[k]=v end
for k,v in pairs(dict) do _G[string.format("GENERATED_%s",k)]=v end
CreateFrame("Button","NamedWidget")
print(SnapshotFont,SnapshotWidget,LOCALIZED_LABEL,TOKEN_FROM_XML,COPIED_KEY,GENERATED_LABEL)
NamedWidget:Click()
if supportedApi then supportedApi() else GetSpellInfo(133) end
local polyfill = MissingOptional or function() end
GetSpellInfo(133)
print(PRIVATE_CAPS,UNEXPORTED_SYMBOL)
do local supportedApi=nil; if supportedApi then print(1) else UnrelatedTypo() end end
do local api=supportedApi; if not api then GetSpellInfo(133) end end
if not SomeSiblingGlobal then GetSpellInfo(133) end
if not AddonFrame then GetSpellInfo(133) end
if not SnapshotWidget then GetSpellInfo(133) end
if not ConditionalTable then GetSpellInfo(133) end
"#;
    let addon=AddonTree{manifests:vec!["Probe/Probe.toc".into()],files:[
        ("Probe/Probe.toc".into(),b"## Interface: 130000\n## OptionalDeps: Embedded\nProbe.lua\nProbe.xml".to_vec()),
        ("Probe/Libs/Embedded/Embedded.toc".into(),b"Missing.lua".to_vec()),
        ("Probe/Probe.lua".into(),source.as_bytes().to_vec()),
        ("Peer/Peer.lua".into(),b"SomeSiblingGlobal = {}".to_vec()),
        ("Probe/Probe.xml".into(),br#"<Ui><Frame name="AddonFrame"/><Frame name="ChildTemplate" virtual="true"><Scripts><OnLoad method="ProvidedByChild"/><OnMouseDown>print(self,button,...) if supportedApi then supportedApi() else GetSpellInfo(133) end</OnMouseDown><OnSizeChanged>print(width,height)</OnSizeChanged></Scripts></Frame></Ui>"#.to_vec()),
    ].into(),..AddonTree::default()};
    let target = ValidateTarget {
        product: ProductId::Retail,
        manifest: None,
        interface: None,
    };
    let report =
        validate_with_interfaces(&addon, &index, &target, &ValidateDetail::default(), &[]).unwrap();
    let globals: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.code == "undefined-global")
        .map(|d| d.message.rsplit(' ').next().unwrap())
        .collect();
    for name in [
        "PRIVATE_CAPS",
        "UNEXPORTED_SYMBOL",
        "UnrelatedTypo",
        "GetSpellInfo",
    ] {
        assert!(globals.contains(&name), "{globals:?}");
    }
    for name in [
        "COPIED_KEY",
        "GENERATED_LABEL",
        "LOCALIZED_LABEL",
        "TOKEN_FROM_XML",
        "MissingOptional",
    ] {
        assert!(globals.contains(&name), "{globals:?}");
    }
    for name in [
        "SnapshotFont",
        "SnapshotWidget",
        "NamedWidget",
        "supportedApi",
    ] {
        assert!(!globals.contains(&name), "{globals:?}");
    }
    let removed_calls: Vec<_> = report
        .issues
        .iter()
        .map(|i| (i.code.as_str(), i.line))
        .collect();
    assert_eq!(
        removed_calls,
        [
            ("api-deprecated", 7),
            ("api-deprecated", 9),
            ("api-deprecated", 12),
            ("api-deprecated", 13),
            ("api-deprecated", 14),
            ("api-deprecated", 15),
            ("api-deprecated", 16),
            ("api-deprecated", 1)
        ]
    );
    assert!(
        !report
            .closure
            .files
            .iter()
            .any(|p| p.contains("/Embedded/"))
    );
}

#[test]
fn optional_frames_do_not_publish_virtual_children_or_dynamic_prefixes() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "optional",
        &[
            (
                "Interface/AddOns/Blizzard_AuctionHouseUI/Blizzard_AuctionHouseUI.toc",
                "## LoadOnDemand: 1\nFrames.xml\nInit.lua",
            ),
            (
                "Interface/AddOns/Blizzard_AuctionHouseUI/Init.lua",
                "AuctionHelper = {}",
            ),
            (
                "Interface/AddOns/Blizzard_AuctionHouseUI/Frames.xml",
                r#"<Ui><Frame name="AuctionHouseFrame"/><Frame name="MyTemplate" virtual="true"><Frames><Button name="$parentCloseButton"/></Frames><Font name="TemplateFont"/></Frame></Ui>"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SpellDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({Namespace="C_Spell",Functions={{Name="Known",Type="Function"},{Name="Old",Type="Function",Deprecated=true}}})"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/Blizzard_APIDocumentationGenerated.toc",
                "SpellDocumentation.lua",
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/Unused.lua",
                r#"APIDocumentation:AddDocumentationTable({Namespace="C_Spell",Functions={{Name="Inactive",Type="Function"}}})"#,
            ),
        ],
    );
    let lua = r#"if AuctionHouseFrame then print(1) else BrokenCall() end
if AuctionHelper then print(1) else MissingHelperFallback() end
if MyTemplateCloseButton then print(1) else MissingVirtualFallback() end
print(MyTemplateCloseButton,TemplateFont)
local k='TEST'
_G["A"..k]=1
_G["C_"..k]=1
_G["MYADDON_L_"..k]=1
print(AbsolutelyMissing,C_Fake,MYADDON_L_HELLO)
if type(C_Spell.Missing)=="nil" then C_Spell.Missing() end
local f=MissingNamespace.Run or math.abs
local x=GetSpellInfo or nil
do local function CreateFrame() end; CreateFrame("Button","ShadowWidget") end
print(ShadowWidget)
if TypoGlobal or InCombatLockdown() then print(1) end
local alias=C_Spell.Known
function alias() end
if alias then print(1) else MissingAfterOverwrite() end
local holder={}
if AuctionHouseFrame then holder.optional=C_Spell.Known end
local broken=VisibleTypo or holder.optional
holder.good=C_Spell.Known
local ok=CompatibilityName or holder.good
if C_Spell.Old then print(1) else MissingDeprecatedFallback() end
if C_Spell.Inactive then print(1) else MissingInactiveFallback() end"#;
    let tree = AddonTree {
        manifests: vec!["Probe/Probe.toc".into()],
        files: [
            ("Probe/Probe.toc".into(), b"Probe.lua".to_vec()),
            ("Probe/Probe.lua".into(), lua.as_bytes().to_vec()),
        ]
        .into(),
        ..AddonTree::default()
    };
    let report = validate(
        &tree,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: None,
        },
        &ValidateOptions::default(),
    )
    .unwrap();
    let undefined: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.code == "undefined-global")
        .map(|d| d.message.as_str())
        .collect();
    for name in [
        "BrokenCall",
        "MissingHelperFallback",
        "MissingVirtualFallback",
        "MyTemplateCloseButton",
        "AbsolutelyMissing",
        "C_Fake",
        "MissingNamespace",
        "GetSpellInfo",
        "ShadowWidget",
        "TypoGlobal",
        "MissingAfterOverwrite",
        "MYADDON_L_HELLO",
        "CompatibilityName",
        "VisibleTypo",
        "MissingDeprecatedFallback",
        "MissingInactiveFallback",
    ] {
        assert!(
            undefined.iter().any(|message| message.contains(name)),
            "{name}: {undefined:?}"
        );
    }
    for name in ["AuctionHouseFrame", "AuctionHelper", "TemplateFont"] {
        assert!(
            !undefined.iter().any(|message| message.contains(name)),
            "{undefined:?}"
        );
    }
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "api-unavailable" && i.line == 10),
        "{:?}",
        report.issues
    );
}

#[test]
fn oversized_enum_parts_parse_independently_and_indivisible_lines_fail_before_write() {
    let dir = tempfile::tempdir().unwrap();
    let fields = (0..100)
        .map(|i| format!("{{Name='EnumValueNumber{i}',EnumValue={i}}}"))
        .collect::<Vec<_>>()
        .join(",");
    let doc = format!(
        "APIDocumentation:AddDocumentationTable({{ Tables={{{{Name='HugeEnum',Type='Enumeration',Fields={{{fields}}}}}}} }})"
    );
    let index = snapshot(dir.path(), "huge", &[("Doc.lua", &doc)]);
    let parts = export_defs_files(&index, 1024).unwrap();
    assert!(
        parts
            .iter()
            .any(|(_, body)| body.contains("Enum.HugeEnum.EnumValueNumber99 = 99"))
    );
    for (_, body) in parts {
        assert!(body.len() <= 1024);
        let facts = lychee_wow_lua::analyzer::scan_lua(
            "defs.lua",
            &lychee_wow_lua::encoding::Document::new(body.into_bytes()),
        );
        assert!(
            !facts.diagnostics.iter().any(|d| d.code == "syntax-error"),
            "{:?}",
            facts.diagnostics
        );
    }
    let doc = format!(
        "APIDocumentation:AddDocumentationTable({{Functions={{{{Name='Long',Type='Function',Documentation={{'{}'}}}}}} }})",
        "X".repeat(1500)
    );
    let index = snapshot(dir.path(), "long", &[("Doc.lua", &doc)]);
    let output = dir.path().join("absent");
    assert!(export_defs_to_dir(&index, &output, 1024).is_err());
    assert!(!output.exists());
}

#[test]
fn mists_uses_base_before_family_and_accepts_lone_cata_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(dir.path(), "ui", &[("Blizzard.lua", "print(1)")]);
    let primary = "Primary/Primary.toc";
    let mut tree = AddonTree {
        manifests: vec![primary.into()],
        files: [
            (primary.into(), b"## Dependencies: Peer".to_vec()),
            (
                "Primary/Primary_Cata.toc".into(),
                b"## Interface: 50500".to_vec(),
            ),
            ("Peer/Peer.toc".into(), Vec::new()),
            ("Peer/Peer_Classic.toc".into(), Vec::new()),
            ("Peer/Peer_Cata.toc".into(), Vec::new()),
        ]
        .into(),
        ..AddonTree::default()
    };
    tree.manifests.push("Primary/Primary_Cata.toc".into());
    let validate_tree = |tree: &AddonTree| {
        validate(
            tree,
            &index,
            &ValidateTarget {
                product: ProductId::Classic,
                interface: Some(50500),
                manifest: None,
            },
            &ValidateOptions::default(),
        )
        .unwrap()
    };
    let result = validate_tree(&tree);
    assert_eq!(result.manifest, primary);
    assert!(result.closure.files.iter().any(|f| f == "Peer/Peer.toc"));
    assert!(
        !result
            .closure
            .files
            .iter()
            .any(|f| f == "Peer/Peer_Classic.toc")
    );
    tree.manifests.remove(0);
    assert_eq!(validate_tree(&tree).manifest, "Primary/Primary_Cata.toc");
}

#[test]
fn diff_matches_security_to_the_declaration_signature() {
    let dir = tempfile::tempdir().unwrap();
    let build = |revision: &str, swap: bool| {
        let decl = |ty: &str, flag: bool| {
            format!(
                "APIDocumentation:AddDocumentationTable({{Functions={{{{Name='Overloaded',Type='Function',Arguments={{{{Name='arg',Type='{ty}'}}}},SecretReturns={flag}}}}} }})"
            )
        };
        snapshot(
            dir.path(),
            revision,
            &[
                ("Blizzard_Deprecated/API.lua", &decl("string", swap)),
                ("Z_API.lua", &decl("number", !swap)),
            ],
        )
    };
    let result = diff(&build("a", false), &build("b", true), 0, None).unwrap();
    let change = result
        .changes
        .items
        .iter()
        .find(|c| c.name == "Overloaded")
        .unwrap();
    assert!(change.security_changed);
    assert_eq!(change.before_location.as_ref().unwrap().path, "Z_API.lua");
}

#[test]
fn compatibility_issues_require_an_exact_unguarded_call() {
    let report = validate_fixture(
        r#"
        do local GetSpellInfo = function() end; GetSpellInfo() end
        if GetSpellInfo then GetSpellInfo() end
        GetSpellInfo()
        if C_Test and C_Test.Optional then C_Test.Optional() end
        C_Test.Missing()
        C_Unlisted.Unknown()
        C_ClassColor.GetClassColor(classFile):GenerateHexColor()
        C_Test.Available():GenerateHexColor()
    "#,
    );
    let issues: Vec<_> = report
        .issues
        .iter()
        .map(|i| (i.code.as_str(), i.line))
        .collect();
    assert_eq!(issues, [("api-deprecated", 4), ("api-unavailable", 6)]);
}

#[test]
fn inactive_snapshot_mixin_edges_do_not_supply_xml_handlers() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "active",
        &[
            (
                "Interface/AddOns/Blizzard_Test/Blizzard_Test.toc",
                "Test.lua",
            ),
            (
                "Interface/AddOns/Blizzard_Test/Test.lua",
                "Child = {}\nfunction Child:Present() end\nBase = {}\nfunction Base:Hidden() end",
            ),
            (
                "Interface/AddOns/Blizzard_Test/Inactive.lua",
                "Child = CreateFromMixins(Base)",
            ),
        ],
    );
    let tree = AddonTree {
        manifests: vec!["Probe/Probe.toc".into()],
        files: [
            ("Probe/Probe.toc".into(), b"## Interface: 120105\nFrame.xml".to_vec()),
            ("Probe/Frame.xml".into(), br#"<Ui><Frame name="ProbeFrame" mixin="Child"><Scripts><OnLoad method="Present"/><OnShow method="Hidden"/></Scripts></Frame></Ui>"#.to_vec()),
        ].into(),
        ..Default::default()
    };
    let target = ValidateTarget {
        product: ProductId::Retail,
        manifest: None,
        interface: Some(120105),
    };
    let report = validate(&tree, &index, &target, &ValidateOptions::default()).unwrap();
    let missing: Vec<_> = report
        .issues
        .iter()
        .map(|issue| (issue.code.as_str(), issue.detail.as_str()))
        .collect();
    assert_eq!(
        missing,
        [("handler-method-unavailable", "ProbeFrame.Hidden")]
    );
}

#[test]
fn validate_detail_text_locale_loads_matching_allow_load_text_locale_files() {
    use lychee_source::ops::{ValidateDetail, validate_with};
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "locale",
        &[(
            "Interface/AddOns/Blizzard_Test/Blizzard_Test.toc",
            "## Interface: 120105\n",
        )],
    );
    let tree = AddonTree {
        manifests: vec!["LocaleProbe/LocaleProbe.toc".into()],
        files: [(
            "LocaleProbe/LocaleProbe.toc".into(),
            b"## Interface: 120105\nLocale/zhCN.lua [AllowLoadTextLocale zhCN]".to_vec(),
        )]
        .into(),
        ..Default::default()
    };
    let target = ValidateTarget {
        product: ProductId::Retail,
        manifest: None,
        interface: Some(120105),
    };
    let default_en = validate_with(&tree, &index, &target, &ValidateDetail::default()).unwrap();
    assert!(
        default_en.issues.is_empty(),
        "default enUS locale skips zhCN-only file: {default_en:#?}"
    );
    let zh = validate_with(
        &tree,
        &index,
        &target,
        &ValidateDetail {
            text_locale: Some("zhCN".into()),
            ..ValidateDetail::default()
        },
    )
    .unwrap();
    assert!(
        zh.issues.iter().any(|i| i.code == "missing-load"),
        "zhCN locale must load and validate zhCN-only file: {zh:#?}"
    );
}

#[test]
fn snapshot_locale_and_product_select_the_available_api_and_events() {
    use lychee_source::ops::{ValidateDetail, validate_with};
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "languages",
        &[
            (
                "Blizzard_APIDocumentationGenerated/Blizzard_APIDocumentationGenerated_Mainline.toc",
                "[TextLocale].lua",
            ),
            (
                "Blizzard_APIDocumentationGenerated/Blizzard_APIDocumentationGenerated_Vanilla.toc",
                "Era.lua",
            ),
            (
                "Blizzard_APIDocumentationGenerated/frFR.lua",
                r#"APIDocumentation:AddDocumentationTable({ Namespace="C_Probe", Functions={{Name="French"}}, Events={{Name="FR_EVENT"}} })"#,
            ),
            (
                "Blizzard_APIDocumentationGenerated/enUS.lua",
                r#"APIDocumentation:AddDocumentationTable({ Namespace="C_Probe", Functions={{Name="English"}}, Events={{Name="EN_EVENT"}} })"#,
            ),
            (
                "Blizzard_APIDocumentationGenerated/Era.lua",
                r#"APIDocumentation:AddDocumentationTable({ Namespace="C_Era", Functions={{Name="Era"}} })"#,
            ),
        ],
    );
    let addon=AddonTree{
        manifests:vec!["Addon/Addon.toc".into()],
        files:[("Addon/Addon.toc".into(),b"Main.lua".to_vec()),("Addon/Main.lua".into(),b"C_Probe.French(); C_Probe.English(); C_Era.Era(); f:RegisterEvent('FR_EVENT'); f:RegisterEvent('EN_EVENT')".to_vec())].into(),
        ..Default::default()
    };
    let target = ValidateTarget {
        product: ProductId::Retail,
        manifest: None,
        interface: Some(120105),
    };
    let r = validate_with(
        &addon,
        &index,
        &target,
        &ValidateDetail {
            text_locale: Some("frFR".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let missing: std::collections::BTreeSet<_> = r
        .issues
        .iter()
        .filter(|i| matches!(i.code.as_str(), "event-unavailable" | "api-unavailable"))
        .map(|i| i.detail.as_str())
        .collect();
    assert_eq!(
        missing,
        ["C_Era.Era", "C_Probe.English", "EN_EVENT"].into(),
        "{r:#?}"
    );
}

#[test]
fn event_availability_requires_active_event_docs() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "flavors",
        &[
            ("Blizzard_Docs/Blizzard_Docs_Mainline.toc", "Retail.lua"),
            ("Blizzard_Docs/Blizzard_Docs_Vanilla.toc", "Era.lua"),
            ("Blizzard_Docs/Retail.lua", ""),
            (
                "Blizzard_Docs/Era.lua",
                r#"APIDocumentation:AddDocumentationTable({Events={{Name="ERA_EVENT"}}})"#,
            ),
        ],
    );
    let tree = AddonTree {
        manifests: vec!["Addon/Addon.toc".into()],
        files: [
            ("Addon/Addon.toc".into(), b"Main.lua".to_vec()),
            (
                "Addon/Main.lua".into(),
                b"f:RegisterEvent('PLAYER_LOGIN')".to_vec(),
            ),
        ]
        .into(),
        ..Default::default()
    };
    for (product, expected) in [
        (ProductId::Retail, vec![]),
        (ProductId::ClassicEra, vec!["PLAYER_LOGIN"]),
    ] {
        let target = ValidateTarget {
            product,
            interface: Some(120105),
            manifest: None,
        };
        let report = validate(&tree, &index, &target, &ValidateOptions::default()).unwrap();
        let missing: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.code == "event-unavailable")
            .map(|i| i.detail.as_str())
            .collect();
        assert_eq!(missing, expected, "{product:?}: {report:#?}");
    }
}

#[test]
fn per_file_example_limit_reports_omitted_matches() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "sample",
        &[(
            "Addon/A.lua",
            "function Example() end\nExample()\nExample()\nExample()",
        )],
    );
    let r = context(
        &index,
        &ContextQuery {
            name: "Example".into(),
            examples: Some(10),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r.examples.len(), 2);
    assert!(
        r.truncated && r.truncated_sections.iter().any(|s| s == "examples"),
        "{r:#?}"
    );
}

#[test]
fn changing_only_slot_documentation_has_no_semantic_diff() {
    let dir = tempfile::tempdir().unwrap();
    let base = r#"APIDocumentation:AddDocumentationTable({Functions={{Name="Fn",Arguments={{Name="x",Documentation={"old"}}},Returns={{Name="r",Documentation={"old"}}}}},Events={{Name="Ev",Payload={{Name="p",Documentation={"old"}}}}},Tables={{Name="Struct",Type="Structure",Fields={{Name="f",Documentation={"old"}}}}}})"#;
    let before = snapshot(dir.path(), "before", &[("Api.lua", base)]);
    let after = snapshot(
        dir.path(),
        "after",
        &[("Api.lua", &base.replace("old", "new"))],
    );
    assert_eq!(before.api().unwrap().len(), 3);
    assert!(
        diff(&before, &after, 0, None)
            .unwrap()
            .changes
            .items
            .is_empty()
    );
}

#[test]
fn top_level_xml_script_shares_namespace_before_the_next_lua_file() {
    use lychee_source::ops::{ValidateDetail, validate_with};
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "inline",
        &[(
            "Api.lua",
            r#"APIDocumentation:AddDocumentationTable({Functions={{Name="Source",SecretReturns=true},{Name="Sink",SecretArguments="NotAllowed"}}})"#,
        )],
    );
    let tree = AddonTree {
        manifests: vec!["Probe/Probe.toc".into()],
        files: [
            ("Probe/Probe.toc".into(), b"Ui.xml\nAfter.lua".to_vec()),
            (
                "Probe/Ui.xml".into(),
                b"<Ui><Script>local _, ns=...; ns.value=Source()</Script></Ui>".to_vec(),
            ),
            (
                "Probe/After.lua".into(),
                b"local _, ns=...; Sink(ns.value)".to_vec(),
            ),
        ]
        .into(),
        ..Default::default()
    };
    let r = validate_with(
        &tree,
        &index,
        &ValidateTarget {
            product: ProductId::Retail,
            manifest: None,
            interface: Some(120105),
        },
        &ValidateDetail {
            flow: true,
            ..Default::default()
        },
    )
    .unwrap();
    let report = r.flow.unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.subject == "Sink argument 1" && f.location.path == "Probe/After.lua"),
        "{report:?}"
    );
}

#[test]
fn annotated_tag_oid_resolves_to_the_commit_in_the_published_archive() {
    use lychee_source::git_store::{GitSelection, GitStore};
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(dir.path())
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "tag.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    fs::write(dir.path().join("Test.lua"), "return 1").unwrap();
    git(&["add", "Test.lua"]);
    git(&["commit", "-qm", "fixture"]);
    git(&["tag", "-am", "fixture", "v1"]);
    let commit = git(&["rev-parse", "HEAD"]);
    let tag = git(&["rev-parse", "v1"]);
    assert_ne!(tag, commit);
    let store = GitStore::new(dir.path().join(".git"));
    let selection = GitSelection::Commit(tag);
    assert_eq!(store.resolve(&selection).unwrap().0, commit);
    let archive = dir.path().join("tag.index");
    Snapshot::from_tree(store.read(&selection).unwrap())
        .unwrap()
        .publish(&archive)
        .unwrap();
    assert_eq!(SnapshotFile::open(&archive).unwrap().commit(), commit);
}

#[test]
fn source_aci_lookup_resolution_aliases_and_metamorphic_round_trips() {
    use lychee_source::ops::{ContextResolution, MatchLayer, inspect};
    use lychee_wow_lua::builtins;

    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "aci-retail",
        &[
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitAuraDocumentation.lua",
                r#"local UnitAura = {
                    Name = "UnitAuras",
                    Type = "System",
                    Namespace = "C_UnitAuras",
                    Functions = {
                        {
                            Name = "GetAuraDataByIndex",
                            Type = "Function",
                            Arguments = {
                                { Name = "unit", Type = "UnitTokenRestrictedForAddOns", Nilable = false },
                                { Name = "index", Type = "luaIndex", Nilable = false },
                                { Name = "filter", Type = "AuraFilters", Nilable = true },
                            },
                            Returns = {
                                { Name = "aura", Type = "AuraData", Nilable = true },
                            },
                        },
                    },
                    Events = {
                        {
                            Name = "UnitAura",
                            Type = "Event",
                            LiteralName = "UNIT_AURA",
                            Payload = {
                                { Name = "unitTarget", Type = "UnitTokenVariant", Nilable = false },
                                { Name = "updateInfo", Type = "UnitAuraUpdateInfo", Nilable = false },
                            },
                        },
                    },
                }
                APIDocumentation:AddDocumentationTable(UnitAura)"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitConstantsDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Tables = {
                        {
                            Name = "UnitAuraUpdateInfo",
                            Type = "Structure",
                            Fields = {
                                { Name = "isFullUpdate", Type = "bool", Nilable = false },
                                { Name = "addedAuras", Type = "table", InnerType = "AuraData", Nilable = true },
                            },
                        },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/BagIndexConstantsDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Tables = {
                        {
                            Name = "BagIndex",
                            Type = "Enumeration",
                            Fields = {
                                { Name = "Backpack", Type = "BagIndex", EnumValue = 0 },
                            },
                        },
                        {
                            Name = "InventoryConstants",
                            Type = "Constants",
                            Fields = {
                                { Name = "NumBagSlots", Type = "number", Value = 4 },
                            },
                        },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SimpleStatusBarAPIDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Name = "SimpleStatusBarAPI",
                    Type = "ScriptObject",
                    Functions = {
                        { Name = "SetValue", Type = "Function", Arguments = { { Name = "value", Type = "number" } } },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SimpleFrameAPIDocumentation.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Name = "SimpleFrameAPI",
                    Type = "ScriptObject",
                    Functions = {
                        { Name = "Show", Type = "Function" },
                    },
                })"#,
            ),
            (
                "Interface/AddOns/Blizzard_FrameXMLUtil/EditModeAuraDataProvider.lua",
                "local editModeAuraDataProvider = {\n  GetAuraDataBySlot = function() return nil end,\n}\n",
            ),
            (
                "Interface/AddOns/Blizzard_AuraContainer/Blizzard_AuraContainerShared.lua",
                "AuraContainerAuraDataType = {\n  Aura = 0,\n}\n",
            ),
            (
                "Interface/AddOns/Blizzard_FrameXMLUtil/AuraUtil.lua",
                "AuraUtil = {}\nAuraUtil.AuraFilters = {\n  Helpful = 'HELPFUL',\n}\n",
            ),
            (
                "Interface/AddOns/Blizzard_Menu/MenuTemplates.lua",
                "MenuTemplates = {}\nfunction MenuTemplates.CreateCheckbox() end\n",
            ),
            (
                "Interface/AddOns/Blizzard_Menu/MenuUtil.lua",
                "MenuUtil = {}\nfunction MenuUtil.CreateCheckbox() end\n",
            ),
            (
                "Interface/AddOns/Blizzard_GarrisonTemplates/Mission.lua",
                "GarrisonMission = {}\nfunction GarrisonMission:SetEnemies(enemies)\n  local Frame = enemies[1]\n  return Frame\nend\n",
            ),
            (
                "Interface/AddOns/Blizzard_Deprecated/Classic/Deprecated_1_15_8.lua",
                "function UnitBuff() end\nfunction UnitAura() end\n",
            ),
        ],
    );

    // 1. Primary repro + MR1: every type emitted by `context(F)` resolves identically as Exact.
    for entry in [
        "C_UnitAuras.GetAuraDataByIndex",
        "UNIT_AURA",
        "UnitAuraUpdateInfo",
    ] {
        let parent = context(
            &index,
            &ContextQuery {
                name: entry.into(),
                product: Some(ProductId::Retail),
                examples: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(parent.resolution, ContextResolution::Exact, "{entry}");
        for ty in &parent.types {
            let child = context(
                &index,
                &ContextQuery {
                    name: ty.name.clone(),
                    product: Some(ProductId::Retail),
                    examples: Some(0),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                child.resolution,
                ContextResolution::Exact,
                "type {} from {entry} fell into {:?}",
                ty.name,
                child.resolution
            );
            assert_eq!(child.name, ty.name);
            assert!(child.candidates.is_empty());
            assert!(
                child.signatures.iter().any(|sig| sig == ty),
                "type {} from {entry} did not return identical ApiRecord: {child:#?}",
                ty.name
            );
        }
    }

    // 2. Shared builtin typedef lookup in `source query` + MR2 (Exact query hit -> Exact context).
    for needle in [
        "AuraData",
        "UnitTokenRestrictedForAddOns",
        "UnitAuraUpdateInfo",
    ] {
        let page = query(
            &index,
            &Query {
                text: needle.into(),
                topic: Some(Topic::Api),
                limit: Some(5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page.items[0].name, needle, "{page:#?}");
        assert_eq!(page.items[0].layer, MatchLayer::Exact, "{page:#?}");
        let ctx = context(
            &index,
            &ContextQuery {
                name: page.items[0].name.clone(),
                product: Some(ProductId::Retail),
                examples: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ctx.resolution, ContextResolution::Exact, "{needle}");
    }

    // 3. Valid vs invalid aliases (Enum, Constants, Widget class/method, indented local noise).
    let enum_ok = context(
        &index,
        &ContextQuery {
            name: "Enum.BagIndex.Backpack".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(enum_ok.resolution, ContextResolution::Alias);
    assert_eq!(enum_ok.name, "BagIndex");
    assert_eq!(enum_ok.signatures.len(), 1);

    let enum_missing_field = context(
        &index,
        &ContextQuery {
            name: "Enum.BagIndex.NoSuchField".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(enum_missing_field.resolution, ContextResolution::NotFound);
    assert_eq!(enum_missing_field.name, "Enum.BagIndex.NoSuchField");
    assert!(enum_missing_field.signatures.is_empty());

    for invalid_alias in [
        "Enum.UnitAuraUpdateInfo",
        "Constants.UnitAuraUpdateInfo",
        "Enum.NonExistent999",
    ] {
        let bad = context(
            &index,
            &ContextQuery {
                name: invalid_alias.into(),
                product: Some(ProductId::Retail),
                examples: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            bad.resolution,
            ContextResolution::NotFound,
            "{invalid_alias}"
        );
        assert_eq!(bad.name, invalid_alias);
        assert!(bad.signatures.is_empty() && bad.declarations.is_empty());
        let q = query(
            &index,
            &Query {
                text: invalid_alias.into(),
                topic: Some(Topic::Api),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            q.items.iter().all(|h| h.layer != MatchLayer::Exact),
            "invalid alias {invalid_alias} must not yield exact query hit: {q:#?}"
        );
    }

    // Indented `local Frame = ...` must not hijack `Frame` -> `SimpleFrameAPI`.
    let frame_ctx = context(
        &index,
        &ContextQuery {
            name: "Frame".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(frame_ctx.resolution, ContextResolution::Alias);
    assert_eq!(frame_ctx.name, "SimpleFrameAPI");

    let sb_ctx = context(
        &index,
        &ContextQuery {
            name: "StatusBar".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(sb_ctx.resolution, ContextResolution::Alias);
    assert_eq!(sb_ctx.name, "SimpleStatusBarAPI");

    // 4. Flavor filtering + API doc wrapper suppression for removed Retail globals.
    for removed in ["UnitBuff", "UnitAura"] {
        let retail_ctx = context(
            &index,
            &ContextQuery {
                name: removed.into(),
                product: Some(ProductId::Retail),
                examples: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            retail_ctx.resolution,
            ContextResolution::NotFound,
            "{removed}"
        );
        assert!(
            retail_ctx
                .notes
                .iter()
                .any(|n| n.contains("was removed in modern clients")),
            "{retail_ctx:#?}"
        );
    }
    let classic_buff = context(
        &index,
        &ContextQuery {
            name: "UnitBuff".into(),
            product: Some(ProductId::ClassicEra),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(classic_buff.resolution, ContextResolution::Exact);

    // 5. MR4: Ambiguous and fuzzy fallbacks never masquerade as exact hits.
    let amb = context(
        &index,
        &ContextQuery {
            name: "CreateCheckbox".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(amb.resolution, ContextResolution::Ambiguous);
    assert_eq!(amb.name, "CreateCheckbox");
    assert_eq!(amb.candidates.len(), 2);
    assert!(
        amb.declarations
            .iter()
            .all(|d| d.layer == MatchLayer::Declaration)
    );

    let single_member = context(
        &index,
        &ContextQuery {
            name: "AuraFilters".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(single_member.resolution, ContextResolution::Fuzzy);
    assert_eq!(single_member.name, "AuraFilters");
    assert_eq!(single_member.candidates, ["AuraUtil.AuraFilters"]);
    assert!(
        single_member
            .declarations
            .iter()
            .all(|d| d.layer == MatchLayer::Declaration)
    );

    let fuzzy = context(
        &index,
        &ContextQuery {
            name: "Aura".into(),
            product: Some(ProductId::Retail),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fuzzy.resolution, ContextResolution::Fuzzy);
    assert_eq!(fuzzy.name, "Aura");
    assert!(!fuzzy.candidates.is_empty());
    assert!(
        fuzzy
            .declarations
            .iter()
            .all(|d| d.layer == MatchLayer::Declaration)
    );

    // 6. MR3: Virtual `<builtin>` inspect rejects cleanly; real paths round-trip into `inspect`.
    let builtin_err = inspect(&index, builtins::BUILTIN_PATH, 1, 1).unwrap_err();
    assert_eq!(builtin_err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(builtin_err.to_string().contains("source context"));
    for decl in &fuzzy.declarations {
        let view = inspect(&index, &decl.path, decl.line, decl.line).unwrap();
        assert_eq!(view.first_line, decl.line);
        assert_eq!(view.lines.len(), 1);
    }

    // 7. MR6: Open-world coverage notes on empty `refs`.
    let aura_refs = refs(
        &index,
        &RefQuery {
            name: "AuraData".into(),
            product: Some(ProductId::Retail),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(aura_refs.items.is_empty());
    assert!(
        aura_refs
            .notes
            .iter()
            .any(|n| n.contains("builtin structure") && n.contains("source query")),
        "{aura_refs:#?}"
    );
    let enum_refs = refs(
        &index,
        &RefQuery {
            name: "Enum.BagIndex".into(),
            product: Some(ProductId::Retail),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(enum_refs.items.is_empty());
    assert!(
        enum_refs
            .notes
            .iter()
            .any(|n| n.contains("enumeration") && n.contains("source query")),
        "{enum_refs:#?}"
    );
    let missing_refs = refs(
        &index,
        &RefQuery {
            name: "CompletelyMissing999".into(),
            product: Some(ProductId::Retail),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(missing_refs.items.is_empty());
    assert!(
        missing_refs.notes.iter().any(|n| n.contains("No symbol")),
        "{missing_refs:#?}"
    );

    // 8. Snapshot API declaration always takes precedence over builtin typedef of the same name.
    let override_index = snapshot(
        dir.path(),
        "override-auradata",
        &[(
            "Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitAuraDocumentation.lua",
            r#"APIDocumentation:AddDocumentationTable({
                Tables = {
                    {
                        Name = "AuraData",
                        Type = "Structure",
                        Fields = { { Name = "spellId", Type = "number", Nilable = false } },
                    },
                },
            })"#,
        )],
    );
    let overridden = context(
        &override_index,
        &ContextQuery {
            name: "AuraData".into(),
            examples: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(overridden.resolution, ContextResolution::Exact);
    assert_eq!(overridden.signatures.len(), 1);
    assert_ne!(overridden.signatures[0].path, builtins::BUILTIN_PATH);
    assert_eq!(overridden.signatures[0].fields.len(), 1);
    assert_eq!(overridden.signatures[0].fields[0].name, "spellId");
}

#[test]
fn validate_accepts_retail_120107_and_newer_snapshot_interfaces() {
    let dir = tempfile::tempdir().unwrap();
    let index = snapshot(
        dir.path(),
        "retail-120108",
        &[
            (
                "Interface/AddOns/Blizzard_SharedXML/Blizzard_SharedXML_Mainline.toc",
                "## Interface: 120108\n",
            ),
            (
                "Interface/AddOns/Blizzard_APIDocumentationGenerated/SpellDoc.lua",
                r#"APIDocumentation:AddDocumentationTable({
                    Namespace = "C_Spell",
                    Functions = { { Name = "GetSpellInfo", Type = "Function" } },
                })"#,
            ),
        ],
    );
    let check_interface = |declared: u32| {
        let addon = AddonTree {
            manifests: vec!["Sample/Sample.toc".into()],
            files: [
                (
                    "Sample/Sample.toc".into(),
                    format!("## Interface: {declared}\nCore.lua\n").into_bytes(),
                ),
                (
                    "Sample/Core.lua".into(),
                    b"local _ = C_Spell.GetSpellInfo\n".to_vec(),
                ),
            ]
            .into(),
            ..AddonTree::default()
        };
        validate(
            &addon,
            &index,
            &ValidateTarget {
                product: ProductId::Retail,
                manifest: None,
                interface: None,
            },
            &ValidateOptions::default(),
        )
        .unwrap()
    };

    for ok_interface in [120107, 120108] {
        let report = check_interface(ok_interface);
        assert!(
            !report.issues.iter().any(|i| i.code == "interface-mismatch"),
            "Retail interface {ok_interface} should be accepted: {:#?}",
            report.issues
        );
    }

    let classic_on_retail = check_interface(11509);
    assert!(
        classic_on_retail
            .issues
            .iter()
            .any(|i| i.code == "interface-mismatch"),
        "Classic interface 11509 must still be rejected on Retail: {:#?}",
        classic_on_retail.issues
    );
}
