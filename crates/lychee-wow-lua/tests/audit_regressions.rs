use std::collections::BTreeMap;

use lychee_core::ProductId;
use lychee_wow_lua::{
    analyzer::{Confidence, LuaUnit, RelationshipKind, WowLuaAnalyzer, scan_lua},
    api_doc::{export_api_definitions, extract_api},
    encoding::Document,
    flow::{FindingKind, ValueState, analyze_flow},
    toc::{LoadContext, LoadStatus, load_closure, parse_toc},
    xml::parse_xml,
};

fn document(text: &str) -> Document {
    Document::new(text.as_bytes().to_vec())
}

fn xml(text: &str) -> lychee_wow_lua::xml::XmlDocument {
    parse_xml(&document(text))
}

fn flow(text: &str) -> lychee_wow_lua::flow::FlowReport {
    let metadata = document(
        r#"APIDocumentation:AddDocumentationTable({
            Functions = {
                { Name = "Source", Type = "Function", SecretReturns = true,
                    Returns = { { Name = "value", Type = "number" } } },
                { Name = "Sink", Type = "Function", SecretArguments = "AllowedWhenUntainted",
                    Arguments = { { Name = "value", Type = "number" } } },
            },
        })"#,
    );
    analyze_flow(
        &[LuaUnit::file("addon.lua".into(), text.as_bytes().to_vec())],
        &extract_api("api.lua", &metadata).records,
    )
}

#[test]
fn parallel_assignment_captures_table_before_changing_binding() {
    let report =
        flow("local x = Source()\nlocal old = {v=0}\nlocal t = old\nt, t.v = {}, x\nSink(old.v)");
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == FindingKind::SecretArgument
                && finding.state == ValueState::Secret
                && finding.location.line == 5
        }),
        "{report:#?}"
    );
}

#[test]
fn dep_alias_preserves_account_store_load_conditions() {
    // Blizzard_AccountStore.toc on the Forever branch.
    let toc = document(
        "## Dep: Blizzard_SharedXML\n## Dep: Blizzard_StaticPopup\n\
         ## Dep: Blizzard_UIParentPanelManager [AllowLoad game]\n\
         ## Dep: GlueOnly [AllowLoad glue], GameTypes [AllowLoadGameType vanilla, tbc]",
    );
    let deps = parse_toc(&toc).dependencies;
    assert_eq!(
        deps.iter()
            .map(|load| load.path.as_str())
            .collect::<Vec<_>>(),
        [
            "Blizzard_SharedXML",
            "Blizzard_StaticPopup",
            "Blizzard_UIParentPanelManager [AllowLoad game]",
            "GlueOnly [AllowLoad glue]",
            "GameTypes [AllowLoadGameType vanilla, tbc]",
        ],
    );
    let documents = BTreeMap::from([
        ("Blizzard_AccountStore.toc".into(), toc),
        ("Blizzard_SharedXML.toc".into(), document("")),
        ("Blizzard_StaticPopup.toc".into(), document("")),
        ("Blizzard_UIParentPanelManager.toc".into(), document("")),
        ("GameTypes.toc".into(), document("")),
    ]);
    let closure = load_closure(
        "Blizzard_AccountStore.toc",
        &documents,
        &LoadContext::from(ProductId::Forever),
    );
    assert_eq!(closure.trace[3].requested, deps[2].path);
    assert_eq!(closure.trace[3].target, "Blizzard_UIParentPanelManager.toc");
    assert_eq!(closure.trace[3].status, LoadStatus::Loaded);
    assert_eq!(closure.trace[4].status, LoadStatus::Excluded);
    assert_eq!(closure.trace[5].status, LoadStatus::Loaded);
}

#[test]
fn xml_frame_mixes_in_methods_from_each_declared_mixin() {
    let layout = xml(r#"<Ui><Frame name="Widget" mixin="WidgetMixin, OtherMixin"/></Ui>"#);
    assert!(layout.errors.is_empty());
    let lua = b"WidgetMixin = {}\nfunction WidgetMixin:Refresh() end\n\
                OtherMixin = {}\nfunction OtherMixin:Reset() end\n\
                Widget:Refresh()\nWidget:Reset()\nWidget:Missing()";
    let report = WowLuaAnalyzer::new(Vec::new(), layout.frames)
        .analyze(&[LuaUnit::file("widget.lua".into(), lua.to_vec())]);
    let fields: Vec<_> = report.facts[0]
        .diagnostics
        .iter()
        .filter(|diag| diag.code == "undefined-field")
        .map(|diag| diag.location.line)
        .collect();
    assert_eq!(fields, [7], "{report:#?}");
    for (name, definition_line) in [("Widget.Refresh", 2), ("Widget.Reset", 4)] {
        assert!(
            report.symbols.iter().any(|symbol| {
                symbol.name == name
                    && symbol
                        .definition
                        .as_ref()
                        .is_some_and(|at| at.line == definition_line)
            }),
            "{report:#?}"
        );
    }
}

#[test]
fn conjunction_narrows_secret_only_in_true_branch() {
    let report = flow(
        "local x = Source()\nlocal ready = true\n\
         if not issecretvalue(x) and ready then\nSink(x)\nend\nSink(x)",
    );
    let lines: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::SecretArgument)
        .map(|finding| finding.location.line)
        .collect();
    assert_eq!(lines, [6], "{report:#?}");
}

#[test]
fn conjunction_keeps_secret_when_rhs_reassigns_the_guarded_binding() {
    let report = flow(
        "local x = 1\nlocal function replace() x = Source(); return true end\n\
         if not issecretvalue(x) and replace() then\nSink(x)\nend",
    );
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == FindingKind::SecretArgument && finding.state == ValueState::Secret
        }),
        "{report:#?}"
    );
}

#[test]
fn assignment_evaluates_nested_target_keys_before_rhs() {
    let report = flow(
        "local x = Source()\nlocal captured = 0\nlocal t = {value={}}\n\
         local function key() captured = x; return 'value' end\n\
         local function observe() Sink(captured) end\n\
         local saved\nt[key()].field, saved = 1, observe()",
    );
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == FindingKind::SecretArgument && finding.state == ValueState::Secret
        }),
        "{report:#?}"
    );
}

#[test]
fn false_and_nil_do_not_evaluate_or_propagate_secret_rhs() {
    let report = flow(
        "local x = Source()\nSink(false and x)\nSink((nil) and x)\n\
         local _ = false and Sink(x)\nSink(true and x)",
    );
    let lines: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::SecretArgument)
        .map(|finding| finding.location.line)
        .collect();
    assert_eq!(lines, [5], "{report:#?}");
}

#[test]
fn calls_through_parameters_and_loop_bindings_are_not_exact_refs() {
    let lua = document(
        "function callback() end\nfunction run(callback)\ncallback()\nend\n\
         for _, callback in ipairs(handlers) do callback() end\n\
         local receiver = Pick()\nreceiver.callback()\ncallback()",
    );
    let facts = scan_lua("callbacks.lua", &lua);
    let confidence = |line, callee| {
        facts
            .relationships
            .iter()
            .find(|edge| {
                edge.kind == RelationshipKind::Call
                    && edge.location.line == line
                    && edge.to == callee
            })
            .unwrap()
            .confidence
    };
    for (line, target) in [(3, "callback"), (5, "callback"), (7, "receiver.callback")] {
        assert_ne!(
            confidence(line, target),
            Confidence::Exact,
            "{line}: {target}"
        );
    }
    assert_eq!(confidence(8, "callback"), Confidence::Exact);
}

#[test]
fn xml_inline_comments_preserve_every_following_lua_line() {
    let layout = xml(
        "<Ui><Frame name=\"Widget\"><Scripts><OnLoad>First()<!-- comment\n\
         second line\n-->Second()\nThird()</OnLoad></Scripts></Frame></Ui>",
    );
    let script = &layout.scripts[0];
    let facts = scan_lua("layout.xml", &document(&script.code));
    let locations: Vec<_> = facts
        .relationships
        .iter()
        .map(|edge| (edge.to.as_str(), script.line_map[edge.location.line - 1]))
        .collect();
    assert_eq!(locations, [("First", 1), ("Second", 3), ("Third", 4)]);
}

#[test]
fn xml_rejects_multiple_roots_and_trailing_text() {
    for invalid in ["<Ui/><Ui/>", "<Ui></Ui>oops", "<Ui/>oops"] {
        assert!(!xml(invalid).errors.is_empty(), "{invalid}");
    }
    assert!(xml("<!--before--><Ui/><!--after--> \n").errors.is_empty());
}

#[test]
fn duplicate_api_registrations_report_a_gap_and_withhold_callable() {
    for duplicate_type in ["number", "string"] {
        let doc = document(&format!(
            r#"APIDocumentation:AddDocumentationTable({{
                Namespace = "C_Test", Functions = {{
                    {{ Name = "Duplicate", Type = "Function", Returns = {{{{ Name = "value", Type = "number" }}}} }},
                    {{ Name = "Unique", Type = "Function" }},
                }},
            }})
            APIDocumentation:AddDocumentationTable({{
                Namespace = "C_Test", Functions = {{
                    {{ Name = "Duplicate", Type = "Function", Returns = {{{{ Name = "value", Type = "{duplicate_type}" }}}} }},
                }},
            }})"#,
        ));
        let api = extract_api("api.lua", &doc);
        let defs = export_api_definitions(&api.records);
        assert!(defs.contains("function C_Test.Unique"));
        assert!(!defs.contains("function C_Test.Duplicate"), "{defs}");
        assert!(
            api.issues.iter().any(|issue| {
                issue.message.contains("duplicate") && issue.message.contains("C_Test.Duplicate")
            }),
            "{api:#?}"
        );
    }
}
