use lychee_core::ProductId;
use lychee_source::{
    git_store::AddonTree,
    index::{Snapshot, SnapshotFile, Topic},
    ops::{Query, ValidateOptions, ValidateTarget, diff, export_defs, query, validate},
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
    let undefined: Vec<_> = report.analysis.facts[0]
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
    assert_eq!(
        unavailable,
        ["C_Test.Missing", "C_Unknown.Run"],
        "{report:#?}"
    );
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
