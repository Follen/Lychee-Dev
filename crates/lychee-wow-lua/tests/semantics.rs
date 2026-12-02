use lychee_wow_lua::{
    analyzer::{LuaUnit, RelationshipKind, WowLuaAnalyzer},
    api_doc::{ApiKind, extract_api},
    encoding::Document,
    flow::{FindingKind, FlowOptions, ValueState, analyze_flow, analyze_flow_with},
};
use proptest::prelude::*;

const API: &str = r#"
local test = {
    Name = "Testing", Namespace = "C_Test",
    Functions = {
        { Type = "Function", Name = "Source", SecretReturns = true, Returns = {
            { Name = "public", Type = "number", NeverSecret = true },
            { Name = "secret", Type = "number" },
        } },
        { Type = "Function", Name = "Sink", SecretArguments = "AllowedWhenUntainted",
            Arguments = { { Name = "value", Type = "number" } } },
        { Type = "Function", Name = "Fight", IsProtectedFunction = true },
    },
    Events = { { Type = "Event", Name = "Testing", LiteralName = "TEST_EVENT", SecretPayloads = true,
        Payload = { { Name = "value", Type = "number" } } } },
}
APIDocumentation:AddDocumentationTable(test)
"#;

fn api() -> Vec<lychee_wow_lua::api_doc::ApiRecord> {
    let result = extract_api("test.doc.lua", &Document::new(API.as_bytes().to_vec()));
    assert!(result.issues.is_empty(), "{:?}", result.issues);
    assert_eq!(result.records.len(), 4);
    result.records
}

fn unit(path: &str, data: &str) -> LuaUnit {
    LuaUnit {
        namespace: Some("A".into()),
        ..LuaUnit::file(path.into(), data.as_bytes().to_vec())
    }
}

proptest! {
    #[test]
    fn copies_stay_secret_and_dynamic_boundaries_stay_visible(fields in 0usize..8, guarded in any::<bool>()) {
        let mut lua = "local _, input = C_Test.Source()\nlocal t = {}\nt.v0 = input\n".to_owned();
        for offset in 0..fields { lua.push_str(&format!("t.v{} = t.v{offset}\n", offset + 1)); }
        lua.push_str(&format!("local value = t.v{fields}\n"));
        if guarded { lua.push_str("if issecretvalue(value) then return end\n"); }
        lua.push_str("C_Test.Sink(value)\nlocal f = loadstring('')\nC_Test.Sink(f())\n");
        let unit_a = unit("a.lua", &lua);
        let confirmed = analyze_flow(std::slice::from_ref(&unit_a), &api());
        let direct_line = lua.lines().position(|line| line == "C_Test.Sink(value)").unwrap() + 1;
        let direct = confirmed.findings.iter().find(|f| f.kind == FindingKind::SecretArgument && f.location.line == direct_line);
        prop_assert_eq!(direct.map(|f| f.state), (!guarded).then_some(ValueState::Secret));
        prop_assert!(confirmed.unknown_count >= 2);
        prop_assert!(confirmed.findings.iter().all(|f| f.kind != FindingKind::Boundary));
        let report = analyze_flow_with(
            &[unit_a],
            &api(),
            &FlowOptions {
                include_unknown: true,
                ..FlowOptions::default()
            },
        );
        prop_assert!(report.findings.iter().any(|f| f.kind == FindingKind::Boundary && f.subject.contains("loadstring")));
        prop_assert!(report.findings.iter().any(|f| f.kind == FindingKind::SecretArgument && f.location.line == direct_line + 2 && f.state == ValueState::Unknown));
    }
}

#[test]
fn events_namespace_calls_and_guarded_combat() {
    let records = api();
    assert!(
        records
            .iter()
            .any(|item| item.kind == ApiKind::Event && item.name == "TEST_EVENT")
    );
    let units = [
        unit(
            "one.lua",
            "local _, ns = ...\nfunction ns.Forward(v) return v end\nlocal _, private = C_Test.Source()\nns.private = private",
        ),
        unit(
            "two.lua",
            "local _, ns = ...\nlocal frame = CreateFrame('Frame')\nframe:RegisterEvent('TEST_EVENT')\nframe:SetScript('OnEvent', function(self, event, value)\nC_Test.Sink(ns.Forward(value))\nend)\nC_Test.Sink(ns.private)\nC_Test.Fight()\nif InCombatLockdown() then return end\nC_Test.Fight()",
        ),
    ];
    let report = analyze_flow(&units, &records);
    let finding = |line: usize, kind| {
        report
            .findings
            .iter()
            .find(|f| f.kind == kind && f.location.path == "two.lua" && f.location.line == line)
    };
    assert!(
        finding(5, FindingKind::SecretArgument)
            .unwrap()
            .chain
            .iter()
            .any(|step| step.detail.contains("TEST_EVENT payload"))
    );
    assert!(
        finding(7, FindingKind::SecretArgument)
            .unwrap()
            .chain
            .iter()
            .any(|step| step.location.path == "one.lua")
    );
    assert!(finding(8, FindingKind::Combat).is_some());
    assert!(finding(10, FindingKind::Combat).is_none());
}

#[test]
fn analyzer_reports_errors_and_resolves_namespace_and_mixin_methods() {
    let units = [
        unit(
            "one.lua",
            "local _, ns = ...\nns.count = 3\nA = {}\nfunction A:GetA() return 1 end\nB = {}\nfunction B:GetB() return 2 end",
        ),
        unit(
            "two.lua",
            "local _, ns = ...\nlocal mix = CreateFromMixins(A, B)\nlocal _a = mix:GetA()\nlocal _b = mix:GetB()\nC_Test.Sink(ns.count)\nC_Test.Sink('wrong')\nCallNotHere()",
        ),
    ];
    let report = WowLuaAnalyzer::new(api(), Vec::new()).analyze(&units);
    let calls = &report.facts[1].relationships;
    assert!(
        calls
            .iter()
            .any(|edge| edge.kind == RelationshipKind::Mixin && edge.to == "B")
    );
    let diags = &report.facts[1].diagnostics;
    assert!(
        diags
            .iter()
            .any(|d| d.location.line == 6 && (d.code.contains("type") || d.code.contains("param"))),
        "{diags:#?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.location.line == 7 && d.code == "undefined-global"),
        "{diags:#?}"
    );
    assert!(
        diags.iter().all(|d| !matches!(d.location.line, 3..=5)),
        "{diags:#?}"
    );
    assert!(
        report
            .symbols
            .iter()
            .any(|symbol| symbol.name == "ns.count" && symbol.type_display.contains(['3', 'n']))
    );
    for (name, line) in [("mix.GetA", 4), ("mix.GetB", 6)] {
        assert!(
            report.symbols.iter().any(|symbol| symbol.name == name
                && symbol
                    .definition
                    .as_ref()
                    .is_some_and(|position| position.path == "one.lua" && position.line == line)),
            "{:#?}",
            report.symbols
        );
    }
}

#[test]
fn mutated_or_escaped_documentation_is_reported_as_ambiguous() {
    let input = Document::new(format!("{API}\nlocal alias = test\nalias.Functions = {{}}\nAPIDocumentation:AddDocumentationTable(test)").into_bytes());
    let result = extract_api("ambiguous.lua", &input);
    assert_eq!(result.records.len(), 4);
    assert!(
        result
            .issues
            .iter()
            .any(|issue| issue.message.contains("ambiguous"))
    );
}

#[test]
fn returning_branch_keeps_side_effects_without_narrowing_the_caller() {
    let unit = unit(
        "branch.lua",
        "\
local t = {}
local function paint(condition)
    if condition then
        local _, v = C_Test.Source()
        t.next = v
        return
    end
end
paint(UnknownCondition)
C_Test.Sink(t.next)
",
    );
    let report = analyze_flow(&[unit], &api());
    let sink = report
        .findings
        .iter()
        .find(|f| f.kind == FindingKind::SecretArgument && f.location.line == 10);
    assert!(
        sink.unwrap()
            .chain
            .iter()
            .any(|step| step.detail == "C_Test.Source return 2")
    );
}

#[test]
fn captures_and_mixin_self_follow_runtime_bindings_across_files() {
    let units = [
        unit(
            "a.lua",
            "\
local _, ns = ...
local input
function ns.Get() return input end
local mix = {}
function mix:Set(value) self.current = value end
ns.mix = mix
local _, secret = C_Test.Source()
input = secret
",
        ),
        unit(
            "b.lua",
            "\
local _, ns = ...
local target = CreateFromMixins(ns.mix)
target:Set(ns.Get())
C_Test.Sink(target.current)
",
        ),
    ];
    let report = analyze_flow(&units, &api());
    let found = report
        .findings
        .iter()
        .find(|f| {
            f.kind == FindingKind::SecretArgument
                && f.location.line == 4
                && f.location.path == "b.lua"
        })
        .unwrap();
    assert_eq!(found.state, ValueState::Secret);
    assert!(
        found
            .chain
            .iter()
            .any(|step| step.detail == "assign self.current")
    );
}

#[test]
fn inline_event_payload_reaches_xml_sink_at_original_line() {
    let source = |handler: &str, code: &str, line| LuaUnit {
        owner: Some("Widget".into()),
        handler: Some(format!("Widget.{handler}")),
        inline_lines: vec![line],
        ..LuaUnit::file("ui.xml".into(), code.as_bytes().to_vec())
    };
    let report = analyze_flow(
        &[
            source("OnLoad", "self:RegisterEvent('TEST_EVENT')", 9),
            source("OnEvent", "C_Test.Sink(...)", 16),
        ],
        &api(),
    );
    let sink = report
        .findings
        .iter()
        .find(|f| f.kind == FindingKind::SecretArgument)
        .unwrap();
    assert_eq!(sink.location.line, 16);
    assert!(
        sink.chain
            .iter()
            .any(|step| step.detail.contains("TEST_EVENT payload"))
    );
}

#[test]
fn final_table_expression_preserves_secondary_secret_returns() {
    let input = unit(
        "returns.lua",
        "local values = { 7, C_Test.Source() }\nC_Test.Sink(values[3])",
    );
    let report = analyze_flow(&[input], &api());
    assert!(
        report.findings.iter().any(|finding| {
            finding.kind == FindingKind::SecretArgument
                && finding.state == ValueState::Secret
                && finding
                    .chain
                    .iter()
                    .any(|step| step.detail == "C_Test.Source return 2")
        }),
        "{report:#?}"
    );
}

#[test]
fn analysis_inherits_through_qualified_and_derived_mixins() {
    let units = [
        unit(
            "a.lua",
            "local _, ns = ...\nns.First = {}\nfunction ns.First:GetA() return 1 end\nBase = {}\nfunction Base:GetB() return 2 end\nns.Combined = CreateFromMixins(ns.First, Base)",
        ),
        unit(
            "b.lua",
            "local _, ns = ...\nlocal target = CreateFromMixins(ns.Combined)\nlocal _a = target:GetA()\nlocal _b = target:GetB()",
        ),
    ];
    let report = WowLuaAnalyzer::new(api(), Vec::new()).analyze(&units);
    for method in ["target.GetA", "target.GetB"] {
        assert!(
            report.symbols.iter().any(|symbol| symbol.name == method
                && symbol
                    .definition
                    .as_ref()
                    .is_some_and(|location| location.path == "a.lua")),
            "{:#?}",
            report.symbols
        );
    }
}
