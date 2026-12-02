use lychee_source::{
    index::{Snapshot, SnapshotFile, Topic},
    ops::{MatchLayer, Query, diff, export_defs, inspect, query},
};

#[test]
fn pages_keep_layer_order_and_regex_anchors_match_physical_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("query.index");
    let files = vec![
        ("fixture.lua".into(), b"function Rose() end\nfunction Rosebud() end\nfunction OldRose() end\n-- Rose body\n-- marker  \n-- \xff\n".to_vec()),
        ("Icon/Rosewood.blp".into(), vec![1, 2, 3]),
    ];
    Snapshot::build("query", files)
        .unwrap()
        .publish(&path)
        .unwrap();
    let file = SnapshotFile::open(&path).unwrap();
    let first = Query {
        text: "Rose".into(),
        limit: Some(2),
        topic: Some(Topic::Lua),
        ..Query::default()
    };
    let page = query(&file, &first).unwrap();
    assert_eq!(page.commit, "query");
    assert_eq!(
        page.items.iter().map(|hit| hit.layer).collect::<Vec<_>>(),
        [MatchLayer::Exact, MatchLayer::Prefix]
    );
    let page = query(
        &file,
        &Query {
            offset: page.next_offset.unwrap(),
            ..first
        },
    )
    .unwrap();
    assert_eq!(
        page.items.iter().map(|hit| hit.layer).collect::<Vec<_>>(),
        [MatchLayer::Declaration, MatchLayer::Body]
    );
    assert!(!page.truncated);
    let regex = query(
        &file,
        &Query {
            text: "^-- marker {2}$".into(),
            regex: true,
            ..Query::default()
        },
    )
    .unwrap();
    assert_eq!(regex.items[0].line, 5);
    let view = inspect(&file, "fixture.lua", 6, 6).unwrap();
    assert_eq!(view.lines, ["-- \u{fffd}"]);
    assert_eq!(view.encoding.unwrap().line, 6);
    let assets = query(
        &file,
        &Query {
            text: "Rose".into(),
            topic: Some(Topic::Asset),
            ..Query::default()
        },
    )
    .unwrap();
    assert_eq!(assets.items[0].path, "Icon/Rosewood.blp");
}

#[test]
fn diff_ignores_location_and_reports_security_template_and_mixin_changes() {
    let dir = tempfile::tempdir().unwrap();
    let build = |revision: &str, secret: bool, base: &str, method: &str| {
        let path = dir.path().join(format!("{revision}.index"));
        let meta = format!(
            r#"APIDocumentation:AddDocumentationTable({{
            Namespace = "C_Test", Functions = {{
                {{ Name = "Entry", Type = "Function", SecretReturns = {secret}, Returns = {{ {{ Name = "r", Type = "number" }} }} }},
                {{ Name = "Unchanged", Type = "Function" }},
            }},
            Tables = {{{{ Name = "Mode", Type = "Enumeration", Fields = {{{{ Name = "On", Type = "Mode", EnumValue = 2 }}}} }}}},
        }})"#
        );
        Snapshot::build(
            revision,
            vec![
                (
                    "api.lua".into(),
                    format!("{}{meta}", if secret { "\n" } else { "" }).into_bytes(),
                ),
                (
                    "layout.xml".into(),
                    format!(
                        r#"<Ui><Frame name="DemoTemplate" virtual="true" inherits="{base}"/></Ui>"#
                    )
                    .into_bytes(),
                ),
                (
                    "mixin.lua".into(),
                    format!("DemoMixin = {{}}\nfunction DemoMixin:{method}() end").into_bytes(),
                ),
            ],
        )
        .unwrap()
        .publish(&path)
        .unwrap();
        SnapshotFile::open(&path).unwrap()
    };
    let before = build("old", false, "OldTemplate", "Start");
    let after = build("new", true, "NewTemplate", "Stop");
    let changes = diff(&before, &after, 0, None).unwrap().changes.items;
    assert_eq!(changes.len(), 3, "{changes:#?}");
    assert!(
        changes
            .iter()
            .any(|change| change.name == "C_Test.Entry" && change.security_changed)
    );
    assert!(
        changes
            .iter()
            .any(|change| change.name == "DemoTemplate" && change.category == "xml_template")
    );
    assert!(
        changes
            .iter()
            .any(|change| change.name == "DemoMixin" && change.category == "mixin")
    );
    let template = changes
        .iter()
        .find(|c| c.category == "xml_template")
        .unwrap();
    assert_eq!(template.before.as_ref().unwrap()[0]["line"], 1);
    assert_eq!(template.after.as_ref().unwrap()[0]["end_line"], 1);
    let api = changes
        .iter()
        .find(|change| change.name == "C_Test.Entry")
        .unwrap();
    assert_eq!(api.before.as_ref().unwrap()["declarations"][0]["line"], 3);
    assert_eq!(api.after.as_ref().unwrap()["declarations"][0]["line"], 4);
    let defs = export_defs(&after).unwrap();
    assert!(defs.contains("---@enum Mode\nEnum.Mode = {"));
}
