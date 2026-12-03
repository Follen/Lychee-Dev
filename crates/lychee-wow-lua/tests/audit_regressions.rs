use std::collections::BTreeMap;

use lychee_core::ProductId;
use lychee_wow_lua::{
    analyzer::{Confidence, LuaUnit, RelationshipKind, WowLuaAnalyzer, scan_lua},
    api_doc::{export_api_definitions, extract_api},
    encoding::Document,
    flow::{FindingKind, FlowOptions, FlowReport, ValueState, analyze_flow, analyze_flow_with},
    toc::{LoadContext, LoadStatus, load_closure, parse_toc},
    xml::parse_xml,
};

fn document(text: &str) -> Document {
    Document::new(text.as_bytes().to_vec())
}

fn xml(text: &str) -> lychee_wow_lua::xml::XmlDocument {
    parse_xml(&document(text))
}

fn flow(text: &str) -> FlowReport {
    flow_with(text, &FlowOptions::default())
}

fn flow_with(text: &str, options: &FlowOptions) -> FlowReport {
    let metadata = document(
        r#"APIDocumentation:AddDocumentationTable({
            Predicates = {{ Name="SecretWhenInCombat", Type="Secret" }},
            Functions = {
                { Name = "Source", Type = "Function", SecretReturns = true,
                    Returns = { { Name = "value", Type = "number" } } },
                { Name = "Sink", Type = "Function", SecretArguments = "AllowedWhenUntainted",
                    Arguments = { { Name = "value", Type = "number" } } },
            },
        })"#,
    );
    analyze_flow_with(
        &[LuaUnit::file("addon.lua".into(), text.as_bytes().to_vec())],
        &extract_api("api.lua", &metadata).records,
        options,
    )
}

fn finding_lines(report: &FlowReport, kind: FindingKind, state: ValueState) -> Vec<usize> {
    report
        .findings
        .iter()
        .filter(|finding| finding.kind == kind && finding.state == state)
        .map(|finding| finding.location.line)
        .collect()
}

#[test]
fn positional_insert_shifts_integer_slots() {
    let report = flow(
        "local t = {0, Source(), 0}
table.insert(t, 1, 7)
Sink(t[1])
Sink(t[2])
Sink(t[3])
Sink(t[4])",
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Secret),
        [5],
        "{report:#?}"
    );
}

#[test]
fn positional_insert_at_parameter_preserves_a_shifted_secret() {
    let report = flow(
        "local t = {0, Source()}
local function insert(pos) tinsert(t, pos, 7) end
insert(index)
Sink(t[2])
Sink(t[3])
Sink(t.label)",
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Secret),
        [4, 5],
        "{report:#?}"
    );
}

#[test]
fn sort_checks_default_comparisons_and_permutes_elements_with_either_comparator() {
    let report = flow_with(
        "local t = {0, Source(), label=0}
table.sort(t)
Sink(t[1])
Sink(t.label)
local u = {Source(), 0}
sort(u, function(a, b) return false end)
Sink(u[2])
local v = {0, 1, label=Source()}
sort(v)
local w = {0, (External())}
table.sort(w)
Sink(w[1])
local x = {0}
tinsert(x, Source())
sort(x)",
        &FlowOptions {
            include_unknown: true,
            ..Default::default()
        },
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretOperation, ValueState::Secret),
        [2, 15],
        "{report:#?}"
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretOperation, ValueState::Unknown),
        [11],
        "{report:#?}"
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Secret),
        [3, 7],
        "{report:#?}"
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Unknown),
        [12],
        "{report:#?}"
    );
}

#[test]
fn aliased_metatable_marks_each_possible_table_opaque() {
    let report = flow_with(
        "local a, b, other = {}, {}, {}
local t = cond and a or b
setmetatable(t, {})
Sink(a.field)
Sink(b.field)
Sink(other.field)",
        &FlowOptions {
            include_unknown: true,
            ..Default::default()
        },
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Unknown),
        [4, 5],
        "{report:#?}"
    );
}

#[test]
fn dynamic_global_index_reports_boundary_and_propagates_unknown() {
    let report = flow_with(
        "local globals = _G
Sink(globals[k])
Sink(globals.known)
globals.hidden = Source()
Sink(globals[k])",
        &FlowOptions {
            include_unknown: true,
            ..Default::default()
        },
    );
    assert_eq!(
        finding_lines(&report, FindingKind::Boundary, ValueState::Unknown),
        [2, 5],
        "{report:#?}"
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Unknown),
        [2],
        "{report:#?}"
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretArgument, ValueState::Secret),
        [5],
        "{report:#?}"
    );
}

#[test]
fn secret_index_operands_and_numeric_for_bounds_are_restricted() {
    let report = flow(
        "local t, secret = {}, secretwrap({})
secret[1] = 'clean'
local v = t[Source()]
t[Source()] = 'clean'
for i = 1, Source() do end
for i = Source(), 10 do end
for i = 1, 10, Source() do end
t[1] = Source()
for i = 1, 10, 2 do end",
    );
    assert_eq!(
        finding_lines(&report, FindingKind::SecretOperation, ValueState::Secret),
        [2, 3, 4, 5, 6, 7],
        "{report:#?}"
    );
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
    // Verify `## Dep:` aliases and `[AllowLoad*]` conditions across all 6 WoW products.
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
    let era_closure = load_closure(
        "Blizzard_AccountStore.toc",
        &documents,
        &LoadContext::from(ProductId::ClassicEra),
    );
    assert_eq!(era_closure.trace[3].requested, deps[2].path);
    assert_eq!(
        era_closure.trace[3].target,
        "Blizzard_UIParentPanelManager.toc"
    );
    assert_eq!(era_closure.trace[3].status, LoadStatus::Loaded);
    assert_eq!(era_closure.trace[4].status, LoadStatus::Excluded);
    assert_eq!(era_closure.trace[5].status, LoadStatus::Loaded);

    // Forever uses Mainline family + Camelot game type, while Titan uses Classic + Wrath.
    let forever_ctx = LoadContext::from(ProductId::Forever);
    assert_eq!(
        (forever_ctx.family.as_str(), forever_ctx.game.as_str()),
        ("Mainline", "Camelot")
    );
    let titan_ctx = LoadContext::from(ProductId::Titan);
    assert_eq!(
        (titan_ctx.family.as_str(), titan_ctx.game.as_str()),
        ("Classic", "Wrath")
    );
    assert_eq!(
        forever_ctx.resolve_load("[Game]\\ActionButtonOverrides.lua [AllowLoadGameType camelot]"),
        (
            "Camelot\\ActionButtonOverrides.lua".into(),
            LoadStatus::Loaded
        )
    );
    assert_eq!(
        forever_ctx
            .resolve_load("[Family]\\MainMenuBarEndCaps.xml [ExcludeLoadGameType camelot, classic]")
            .1,
        LoadStatus::Excluded
    );
    assert_eq!(
        forever_ctx
            .resolve_load("ExternalDefensivesFrame.lua [AllowLoadGameType standard]")
            .1,
        LoadStatus::Excluded
    );
    assert_eq!(
        LoadContext::from(ProductId::Retail)
            .resolve_load("ExternalDefensivesFrame.lua [AllowLoadGameType standard]")
            .1,
        LoadStatus::Loaded
    );
    assert_eq!(
        titan_ctx
            .resolve_load("Wrath\\CharacterFrame.lua [AllowLoadGameType wrath]")
            .1,
        LoadStatus::Loaded
    );
    assert_eq!(
        titan_ctx
            .resolve_load("ExternalDefensivesFrame.lua [AllowLoadGameType standard]")
            .1,
        LoadStatus::Excluded
    );
    // Adjacent condition brackets without whitespace (used in real BugSack / Auctionator TOCs)
    // and locale load directives (`[AllowLoadTextLocale enUS]`).
    assert_eq!(
        LoadContext::from(ProductId::Retail).resolve_load(
            "forever.lua [ExcludeLoadGameType standard, classic][AllowLoadGameType camelot]"
        ),
        ("forever.lua".into(), LoadStatus::Excluded)
    );
    assert_eq!(
        forever_ctx.resolve_load(
            "forever.lua [ExcludeLoadGameType standard, classic][AllowLoadGameType camelot]"
        ),
        ("forever.lua".into(), LoadStatus::Loaded)
    );
    assert_eq!(
        forever_ctx.resolve_load("Locales\\enUS.lua [AllowLoadTextLocale enUS]"),
        ("Locales\\enUS.lua".into(), LoadStatus::Loaded)
    );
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
    assert!(report.facts[0].diagnostics.is_empty(), "{report:#?}");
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

#[test]
fn secret_allowed_when_tainted_predicates_and_widget_receivers() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleStatusBarAPI", Type = "ScriptObject",
            Functions = {
                {
                    Name = "SetValue", Type = "Function",
                    SecretArguments = "AllowedWhenTainted",
                    SecretArgumentsAddAspect = { Enum.SecretAspect.BarValue },
                    Arguments = {
                        { Name = "value", Type = "number", Documentation = { "Target bar value." } },
                    },
                },
            },
        })
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleSliderAPI", Type = "ScriptObject",
            Functions = {
                {
                    Name = "SetValue", Type = "Function",
                    SecretArguments = "AllowedWhenUntainted",
                    Arguments = { { Name = "value", Type = "number" } },
                },
            },
        })
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleFontStringAPI", Type = "ScriptObject",
            Functions = {
                {
                    Name = "SetText", Type = "Function",
                    SecretArguments = "AllowedWhenTainted",
                    Arguments = { { Name = "text", Type = "string" } },
                },
            },
        })
        APIDocumentation:AddDocumentationTable({
            Predicates = {{ Name="SecretWhenInCombat", Type="Secret" }},
            Namespace = "C_Demo",
            Functions = {
                {
                    Name = "GetInfo", Type = "Function", SecretReturns = true,
                    Returns = { { Name = "info", Type = "DemoInfo" } },
                },
                {
                    Name = "Send", Type = "Function", SecretArguments = "AllowedWhenUntainted",
                    Arguments = { { Name = "msg", Type = "string" } },
                },
            },
            Events = {
                {
                    Name = "UnitDemo", Type = "Event", LiteralName = "UNIT_DEMO", SecretPayloads = true,
                    Payload = {
                        { Name = "unitTarget", Type = "UnitToken" },
                        { Name = "secretVal", Type = "number" },
                    },
                },
            },
            Tables = {
                {
                    Name = "DemoInfo", Type = "Structure",
                    Fields = {
                        { Name = "duration", Type = "number", NeverSecret = true },
                        { Name = "secretName", Type = "string" },
                    },
                },
            },
        })
        "#,
    );
    let extracted = extract_api("demo.doc.lua", &doc);
    assert!(extracted.issues.is_empty(), "{:?}", extracted.issues);
    let set_val = extracted
        .records
        .iter()
        .find(|r| r.name == "SimpleStatusBarAPI.SetValue")
        .unwrap();
    assert_eq!(
        set_val.security["SecretArgumentsAddAspect"],
        serde_json::json!(["Enum.SecretAspect.BarValue"])
    );
    assert_eq!(set_val.arguments[0].documentation, ["Target bar value."]);

    let clean_lua = r#"
        local bar = CreateFrame("StatusBar")
        local label = bar:CreateFontString()
        bar:RegisterUnitEvent("UNIT_DEMO", "target")
        bar:RegisterEvent("PLAYER_TARGET_CHANGED")
        bar:SetScript("OnEvent", function(self, event, unit, val)
            if event == "PLAYER_TARGET_CHANGED" then
                return
            end
            C_Demo.Send(unit)
            bar:SetValue(val)
            label:SetText(tostring(val))
            local info = C_Demo.GetInfo()
            if info.duration > 0 then
                label:SetText(info.secretName)
            end
            if not issecretvalue(info.secretName) and canaccessvalue(val) and canaccesstable(info) and canaccessallvalues(val) and not issecrettable(info) and not hasanysecretvalues(val) then
                C_Demo.Send(info.secretName)
            end
        end)
    "#;
    let clean_report = analyze_flow(
        &[LuaUnit::file(
            "clean.lua".into(),
            clean_lua.as_bytes().to_vec(),
        )],
        &extracted.records,
    );
    assert!(clean_report.findings.is_empty(), "{clean_report:#?}");

    let buggy_lua = r#"
        local info = C_Demo.GetInfo()
        local formatted = string.format("Name: %s", info.secretName)
        C_Demo.Send(formatted)
    "#;
    let buggy_report = analyze_flow(
        &[LuaUnit::file(
            "buggy.lua".into(),
            buggy_lua.as_bytes().to_vec(),
        )],
        &extracted.records,
    );
    assert!(
        buggy_report.findings.iter().any(|f| {
            f.kind == FindingKind::SecretArgument
                && f.state == ValueState::Secret
                && f.subject.contains("C_Demo.Send")
        }),
        "{buggy_report:#?}"
    );
}

#[test]
fn combat_lockdown_tracks_protected_frames_only() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleFrameAPI", Type = "ScriptObject",
            Functions = {
                { Name = "Show", Type = "Function", IsProtectedFunction = true },
                { Name = "Hide", Type = "Function", IsProtectedFunction = true },
                { Name = "SetAttribute", Type = "Function" },
            },
        })
        "#,
    );
    let api = extract_api("frame.doc.lua", &doc).records;
    let lua = r#"
        local plain = CreateFrame("Frame")
        plain:Show()
        local secure = CreateFrame("Button", "MySecureBtn", UIParent, "SecureActionButtonTemplate")
        secure:SetAttribute("type", "macro")
        local driver = CreateFrame("Frame")
        driver:RegisterEvent("PLAYER_TARGET_CHANGED")
        driver:RegisterEvent("PLAYER_REGEN_ENABLED")
        driver:SetScript("OnEvent", function(self, event)
            plain:Show()
            if event == "PLAYER_REGEN_ENABLED" then
                secure:SetAttribute("macrotext", "/cast Fireball")
                return
            end
            secure:SetAttribute("macrotext", "/cast Frostbolt")
            if InCombatLockdown() then return end
            secure:Show()
        end)
    "#;
    let report = analyze_flow(
        &[LuaUnit::file("combat.lua".into(), lua.as_bytes().to_vec())],
        &api,
    );
    let combat_lines: Vec<usize> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Combat)
        .map(|f| f.location.line)
        .collect();
    assert_eq!(combat_lines, vec![15], "{report:#?}");
}

#[test]
fn create_from_mixins_allows_adding_methods_and_fields() {
    let units = [LuaUnit::file(
        "mixin.lua".into(),
        b"BaseMixin = {}\nfunction BaseMixin:BaseMethod() return 1 end\n\
          MyMixin = CreateFromMixins(BaseMixin)\n\
          function MyMixin:HandleEvent()\n  self.lastTarget = nil\n  return self:BaseMethod()\nend\n"
            .to_vec(),
    )];
    let analysis = WowLuaAnalyzer::new(Vec::new(), Vec::new()).analyze(&units);
    assert!(
        analysis.facts[0].diagnostics.is_empty(),
        "{:#?}",
        analysis.facts[0].diagnostics
    );
}

#[test]
fn fallback_reads_remain_visible_in_advisory_diagnostics() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Namespace = "C_PaperDollInfo",
            Functions = {
                { Name = "CanCursorCanGoInSlot", Type = "Function", Arguments = { { Name = "slot", Type = "number" } } },
            },
        })
        APIDocumentation:AddDocumentationTable({
            Namespace = "C_PetInfo",
            Functions = {},
        })
        "#,
    );
    let api = extract_api("compat.doc.lua", &doc).records;
    let lua = r#"
        local function check(slot)
            local fn = C_PaperDollInfo.CanCursorCanGoInSlot or C_PaperDollInfo.CursorCanGoInSlot
            fn(slot)
            if C_PaperDollInfo then
                C_PaperDollInfo.CanCursorCanGoInSlot(slot)
            else
                LegacyCursorSlot(slot)
            end
            if C_PetInfo.GetPetHappiness then
                return C_PetInfo.GetPetHappiness()
            end
            if UnitUsesAmmo then
                return UnitUsesAmmo("player")
            end
            return nil
        end
    "#;
    let analysis = WowLuaAnalyzer::new(api, Vec::new())
        .analyze(&[LuaUnit::file("compat.lua".into(), lua.as_bytes().to_vec())]);
    let diags = &analysis.facts[0].diagnostics;
    for name in ["LegacyCursorSlot", "C_PetInfo", "UnitUsesAmmo"] {
        assert!(diags.iter().any(|d| d.code == "undefined-global"
            && d.severity == Some(3)
            && d.message.contains(name)));
    }
    assert!(diags.iter().all(|d| d.code == "undefined-global"));
}

#[test]
fn combat_lockdown_preserves_protected_frame_across_register_unit_watch_script_self_and_helpers() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleFrameAPI", Type = "ScriptObject",
            Functions = {
                { Name = "Show", Type = "Function", IsProtectedFunction = true },
                { Name = "SetAttribute", Type = "Function" },
            },
        })
        "#,
    );
    let api = extract_api("frame.doc.lua", &doc).records;

    // 1. RegisterUnitWatch(btn) + SetScript("OnEvent", function(self, event) self:SetAttribute(...) end)
    let buggy_self = r#"
        local btn = CreateFrame("Button", "SecBtn1", UIParent, "SecureUnitButtonTemplate")
        btn:SetAttribute("unit", "target")
        RegisterUnitWatch(btn)
        btn:RegisterEvent("PLAYER_TARGET_CHANGED")
        btn:SetScript("OnEvent", function(self, event)
            if event == "PLAYER_TARGET_CHANGED" then
                self:SetAttribute("unit", "target")
            end
        end)
    "#;
    let r1 = analyze_flow(
        &[LuaUnit::file(
            "buggy1.lua".into(),
            buggy_self.as_bytes().to_vec(),
        )],
        &api,
    );
    assert!(
        r1.findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.line == 8),
        "expected Combat finding on self:SetAttribute after RegisterUnitWatch: {r1:#?}"
    );

    // 2. SetScript("OnClick" / "OnShow" / "OnUpdate", function(self, ...) self:SetAttribute(...) end)
    let buggy_scripts = r#"
        local btn = CreateFrame("Button", "SecBtn2", UIParent, "SecureActionButtonTemplate")
        btn:SetScript("OnClick", function(self)
            self:SetAttribute("unit", "focus")
        end)
        btn:SetScript("OnShow", function(self)
            self:SetAttribute("type1", "target")
        end)
        btn:SetScript("OnUpdate", function(self, elapsed)
            self:Show()
        end)
    "#;
    let r2 = analyze_flow(
        &[LuaUnit::file(
            "buggy2.lua".into(),
            buggy_scripts.as_bytes().to_vec(),
        )],
        &api,
    );
    let r2_lines: Vec<usize> = r2
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Combat)
        .map(|f| f.location.line)
        .collect();
    assert_eq!(
        r2_lines,
        vec![4, 7, 10],
        "expected Combat on OnClick/OnShow/OnUpdate self: {r2:#?}"
    );

    // 3. Unguarded event handler calling local helper mutating protected frame vs guarded helper
    let buggy_helper = r#"
        local btn = CreateFrame("Button", "SecBtn3", UIParent, "SecureUnitButtonTemplate")
        RegisterUnitWatch(btn)
        local function ApplyUnit(unit)
            btn:SetAttribute("unit", unit)
        end
        btn:RegisterEvent("PLAYER_TARGET_CHANGED")
        btn:SetScript("OnEvent", function(_, event)
            if event == "PLAYER_TARGET_CHANGED" then
                ApplyUnit("target")
            end
        end)
    "#;
    let r3 = analyze_flow(
        &[LuaUnit::file(
            "buggy3.lua".into(),
            buggy_helper.as_bytes().to_vec(),
        )],
        &api,
    );
    assert!(
        r3.findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.line == 5),
        "expected Combat finding inside helper called from unguarded event: {r3:#?}"
    );

    let clean_helper = r#"
        local btn = CreateFrame("Button", "SecBtn4", UIParent, "SecureUnitButtonTemplate")
        RegisterUnitWatch(btn)
        local function ApplyUnit(unit)
            if InCombatLockdown() then
                return
            end
            btn:SetAttribute("unit", unit)
        end
        btn:RegisterEvent("PLAYER_TARGET_CHANGED")
        btn:SetScript("OnEvent", function(_, event)
            if event == "PLAYER_TARGET_CHANGED" then
                ApplyUnit("target")
            end
        end)
    "#;
    let r4 = analyze_flow(
        &[LuaUnit::file(
            "clean4.lua".into(),
            clean_helper.as_bytes().to_vec(),
        )],
        &api,
    );
    assert!(
        !r4.findings.iter().any(|f| f.kind == FindingKind::Combat),
        "guarded helper should have no Combat finding: {r4:#?}"
    );
}

#[test]
fn compound_elseif_and_logical_expr_narrow_secret_values() {
    let report = flow(
        r#"
        local a = Source()
        local b = Source()
        if issecretvalue(a) or issecretvalue(b) then
            return
        elseif a > b then
            Sink(a)
            Sink(b)
        else
            Sink(a)
        end
        local c = Source()
        local d = Source()
        local ok = not issecretvalue(c) and not issecretvalue(d) and c > d
        local _ = ok
        "#,
    );
    assert!(
        report.findings.is_empty(),
        "compound elseif and logical expr should narrow secrets cleanly: {report:#?}"
    );
}

#[test]
fn enum_comparison_and_export_defs_optional_param_have_no_spurious_diagnostics() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Namespace = "C_QuestLog",
            Functions = {
                {
                    Name = "GetInfo", Type = "Function",
                    Arguments = { { Name = "questIndex", Type = "number", Nilable = true } },
                    Returns = { { Name = "info", Type = "QuestInfo", Nilable = true } },
                },
            },
            Tables = {
                {
                    Name = "PvpTierInfo", Type = "Structure",
                    Fields = {
                        { Name = "tierIconID", Type = "number" },
                    },
                },
                {
                    Name = "QuestClassification", Type = "Enumeration",
                    Fields = {
                        { Name = "Normal", Type = "QuestClassification", EnumValue = 7 },
                        { Name = "WorldQuest", Type = "QuestClassification", EnumValue = 10 },
                    },
                },
                {
                    Name = "QuestInfo", Type = "Structure",
                    Fields = {
                        { Name = "questClassification", Type = "QuestClassification" },
                    },
                },
            },
        })
        "#,
    );
    let api = extract_api("quest.doc.lua", &doc).records;
    let defs = export_api_definitions(&api);
    assert!(
        defs.contains("---@param questIndex? number\n"),
        "optional param must not have double '?': {defs}"
    );
    assert!(
        !defs.contains("---@param questIndex? number?"),
        "found double '?' on optional param: {defs}"
    );

    let lua = r#"
        local info = C_QuestLog.GetInfo(1)
        if info and info.questClassification == Enum.QuestClassification.WorldQuest then
            print("world quest")
        end
    "#;
    let analysis = WowLuaAnalyzer::new(api, Vec::new())
        .analyze(&[LuaUnit::file("quest.lua".into(), lua.as_bytes().to_vec())]);
    assert!(
        analysis.facts[0].diagnostics.is_empty(),
        "enum comparison must not emit enum-value-mismatch: {:#?}",
        analysis.facts[0].diagnostics
    );
}

#[test]
fn unit_identity_restricted_is_clean_for_player_controlled_literals_only() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Functions = {
                {
                    Name = "UnitIsGroupLeader", Type = "Function",
                    SecretArguments = "AllowedWhenUntainted",
                    SecretWhenUnitIdentityRestricted = true,
                    Arguments = { { Name = "unit", Type = "UnitToken" } },
                    Returns = { { Name = "isLeader", Type = "bool" } },
                },
                {
                    Name = "UnitName", Type = "Function",
                    SecretArguments = "AllowedWhenTainted",
                    SecretWhenUnitNameIdentityRestricted = true,
                    Arguments = { { Name = "unit", Type = "UnitToken" } },
                    Returns = {
                        { Name = "unitName", Type = "cstring" },
                        { Name = "unitServer", Type = "cstring" },
                    },
                },
            },
        })
        "#,
    );
    let api = extract_api("unit.doc.lua", &doc).records;

    let clean_lua = r#"
        if UnitIsGroupLeader("player") then
            print("leader")
        end
        if UnitName("player") == "Test" then
            print("match")
        end
        if UnitName("PET") == "Buddy" or UnitIsGroupLeader("vehicle") then
            print("controlled")
        end
    "#;
    let clean = analyze_flow(
        &[LuaUnit::file(
            "clean.lua".into(),
            clean_lua.as_bytes().to_vec(),
        )],
        &api,
    );
    assert!(
        clean.findings.is_empty(),
        "player-controlled literals must be clean for unit identity predicates: {clean:#?}"
    );

    let restricted_lua = r#"
        if UnitName("target") == "Boss" then
            print("target")
        end
        if UnitIsGroupLeader("focus") then
            print("focus")
        end
        local function check(dynamicUnit)
            if UnitName(dynamicUnit) == "X" then
                print("dyn")
            end
        end
        check(UnknownUnit)
        if UnitName("playerpet") == "P" then print("not a player token") end
    "#;
    let restricted = analyze_flow(
        &[LuaUnit::file(
            "restricted.lua".into(),
            restricted_lua.as_bytes().to_vec(),
        )],
        &api,
    );
    let op_lines: Vec<usize> = restricted
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::SecretOperation && f.state == ValueState::Secret)
        .map(|f| f.location.line)
        .collect();
    assert!(
        op_lines.contains(&14),
        "playerpet should stay restricted: {restricted:#?}"
    );
    assert!(
        op_lines.contains(&2),
        "UnitName(\"target\") == \"Boss\" must remain a confirmed SecretOperation: {restricted:#?}"
    );
    assert!(
        op_lines.contains(&5),
        "UnitIsGroupLeader(\"focus\") must remain a confirmed SecretOperation: {restricted:#?}"
    );
    assert!(
        op_lines.contains(&9),
        "dynamic unit token must remain a confirmed SecretOperation: {restricted:#?}"
    );
}

#[test]
fn existence_prefixed_compound_secret_guard_narrows_elseif_and_else() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Predicates = {{ Name="SecretWhenInCombat", Type="Secret" }},
            Functions = {
                {
                    Name = "UnitAttackSpeed", Type = "Function",
                    SecretArguments = "AllowedWhenUntainted",
                    SecretWhenUnitStatsRestricted = true,
                    Arguments = { { Name = "unit", Type = "UnitToken" } },
                    Returns = {
                        { Name = "attackSpeed", Type = "number" },
                        { Name = "offhandAttackSpeed", Type = "number", Nilable = true },
                    },
                },
            },
        })
        "#,
    );
    let api = extract_api("attack.doc.lua", &doc).records;
    let lua = r#"
        local function ReadUnitAttackInfo(unit)
            local mainSpeed, offhandSpeed = UnitAttackSpeed(unit)
            if issecretvalue and (issecretvalue(mainSpeed) or issecretvalue(offhandSpeed)) then
                return nil, nil
            elseif offhandSpeed and offhandSpeed > 0 then
                return mainSpeed, offhandSpeed
            end
            return mainSpeed, nil
        end
        local m, o = ReadUnitAttackInfo("player")
        if m and m > 0 then
            print(m, o or 0)
        end
    "#;
    let report = analyze_flow(
        &[LuaUnit::file("dual.lua".into(), lua.as_bytes().to_vec())],
        &api,
    );
    assert!(
        report.findings.is_empty(),
        "existence-prefixed compound secret guard must narrow in elseif/else: {report:#?}"
    );
}

#[test]
fn mixin_on_created_frame_preserves_widget_methods() {
    let doc = document(
        r#"
        APIDocumentation:AddDocumentationTable({
            Name = "SimpleFrameAPI", Type = "ScriptObject",
            Functions = {
                { Name = "RegisterEvent", Type = "Function", Arguments = { { Name = "event", Type = "string" } } },
                { Name = "SetScript", Type = "Function", Arguments = { { Name = "scriptType", Type = "string" }, { Name = "handler", Type = "function", Nilable = true } } },
            },
        })
        "#,
    );
    let api = extract_api("frame.doc.lua", &doc).records;

    let clean_lua = r#"
        local PanelMixin = {}
        function PanelMixin:MyMethod()
            return 1
        end
        local f = CreateFrame("Frame")
        Mixin(f, PanelMixin)
        f:RegisterEvent("PLAYER_LOGIN")
        f:SetScript("OnEvent", function()
            f:MyMethod()
        end)
    "#;
    let clean = WowLuaAnalyzer::new(api, Vec::new()).analyze(&[LuaUnit::file(
        "clean.lua".into(),
        clean_lua.as_bytes().to_vec(),
    )]);
    assert!(
        clean.facts[0].diagnostics.is_empty(),
        "Mixin(frame, PanelMixin) must preserve Frame widget methods: {:#?}",
        clean.facts[0].diagnostics
    );

    assert!(
        clean
            .symbols
            .iter()
            .any(|symbol| symbol.name == "f.MyMethod")
    );
}

#[test]
fn recursion_in_one_unit_leaves_budget_for_later_callbacks() {
    let recursive = LuaUnit::file(
        "tree.lua".into(),
        b"local function tree(t) for _,node in pairs(t) do tree(node) end end; tree(InputTree)"
            .to_vec(),
    );
    let callback = LuaUnit::file("click.lua".into(), b"local b=CreateFrame('Button',nil,UIParent,'SecureActionButtonTemplate'); b:SetScript('OnClick',function(self) self:SetAttribute('unit','target') end)".to_vec());
    let report = analyze_flow(&[recursive, callback], &[]);
    assert!(report.limited);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.path == "click.lua")
    );
}

#[test]
fn secret_paths_survive_unknown_joins_and_value_guards() {
    let report = flow(
        r#"local x
if ready then x = Source() else x = Unmodeled() end
Sink(x)
local y = Source() and Unmodeled()
Sink(y)
local t = { x = Source() }
if not issecretvalue(t) then Sink(t.x) end
if not issecretvalue(t, x) then Sink(x) end
local read = Source
Sink(read())
local values = {}
table.insert(values, Source())
Sink(values[2])
repeat local value = Source() until value > 0"#,
    );
    for line in [3, 5, 7, 8, 10, 13, 14] {
        assert!(
            report.findings.iter().any(|f| f.location.line == line
                && f.state == ValueState::Secret
                && f.chain.iter().any(|step| step.detail.contains("Source"))),
            "line {line}: {report:#?}"
        );
    }
}

#[test]
fn array_contents_unit_arguments_and_repeated_slots_keep_secrets() {
    let api = extract_api("test.lua", &document(r#"APIDocumentation:AddDocumentationTable({
            Predicates = {{ Name="SecretWhenInCombat", Type="Secret" }},
        Functions={
            {Name="GetAuras",Type="Function", Returns={{Name="auras",Type="table",InnerType="Aura",ConditionalSecretContents=true}}},
            {Name="UnitIsUnit",Type="Function", SecretWhenUnitIdentityRestricted=true,Arguments={{Name="a",Type="UnitToken"},{Name="b",Type="UnitToken"}}},
            {Name="UnitCanAttack",Type="Function",SecretWhenUnitNameIdentityRestricted=true,Arguments={{Name="a",Type="UnitToken"},{Name="b",Type="UnitTokenRestrictedForAddOns"}}},
            {Name="Checked",Type="Function",Arguments={{Name="val",Type="number",StrideIndex=1,NeverSecret=true}}}
        },
        Tables={{Name="Aura",Type="Structure",Fields={{Name="auraInstanceID",Type="number"}}}}
    })"#)).records;
    let lua = "local a=GetAuras()\nprint(a[2].auraInstanceID > 0)\nprint(a[n].auraInstanceID > 0)\nif UnitIsUnit('player','target') then print(1) end\nif UnitIsUnit('player','pet') then print(2) end\nChecked(1,secretwrap(1))\nif UnitCanAttack('player','nameplate1') then print(3) end";
    let report = analyze_flow(
        &[LuaUnit::file("probe.lua".into(), lua.as_bytes().to_vec())],
        &api,
    );
    let lines: std::collections::BTreeSet<_> = report
        .findings
        .iter()
        .filter(|f| f.is_confirmed())
        .map(|f| f.location.line)
        .collect();
    assert_eq!(lines, [2, 3, 4, 6, 7].into(), "{report:#?}");
}

#[test]
fn regen_guard_requires_dispatched_event_and_regions_follow_parent_protection() {
    let report = flow(
        r#"local b=CreateFrame("Button",nil,nil,"SecureActionButtonTemplate")
b:SetScript("OnClick",function()
 if "PLAYER_REGEN_ENABLED"=="PLAYER_REGEN_ENABLED" then b:SetAttribute("a",1) end
 b.SetAttribute(b,"a",1)
 local other=CreateFrame("Button")
 local chosen = flag and b or other
 chosen:SetAttribute("a",1)
 local region=b:CreateTexture()
 region:SetPoint("CENTER")
end)
b:SetScript("OnEvent",function(self,actual)
 if actual=="PLAYER_REGEN_ENABLED" then self:SetAttribute("a",1) end
end)
local safe=CreateFrame("Button",nil,nil,"SecureActionButtonTemplate")
safe:RegisterEvent("PLAYER_REGEN_ENABLED")
safe:SetScript("OnEvent",function(self) self:SetAttribute("unit","player") end)"#,
    );
    let lines: std::collections::BTreeSet<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Combat)
        .map(|f| f.location.line)
        .collect();
    assert_eq!(lines, [3, 4, 7, 9].into(), "{report:#?}");
}

#[test]
fn guards_cover_direct_tests_only() {
    for (condition, guarded) in [
        ("if X then X() end", true),
        ("if not X then return end X()", true),
        ("if type(X) == 'function' then X() end", true),
        ("local v = X and X()", true),
        ("if Other or X then X() end", false),
        ("if not X then X() end", false),
        ("if Other then return end X()", false),
    ] {
        let report = WowLuaAnalyzer::default()
            .analyze(&[LuaUnit::file("test.lua".into(), condition.into())]);
        assert_eq!(
            report.facts[0]
                .guards
                .is_guarded(condition.rfind("X()").unwrap(), "X"),
            guarded,
            "{condition}"
        );
    }
}

#[test]
fn xml_declared_protection_and_event_owner_share_runtime_identity() {
    use lychee_wow_lua::flow::{FlowOptions, analyze_flow_with};
    let frames=xml(r#"<Ui><Button name="Owner" protected="1"/><Frame name="Template" virtual="true"><Frames><Button name="$parentChild" protected="true"/></Frames></Frame></Ui>"#).frames;
    assert!(
        frames
            .iter()
            .any(|f| f.name.as_deref() == Some("TemplateChild")
                && f.virtual_template
                && f.protected)
    );
    let api = extract_api("demo.doc.lua",&document(r#"APIDocumentation:AddDocumentationTable({
        Events={{Name="Tick",Type="Event",LiteralName="TEST_TICK",SecretPayloads=true,Payload={{Name="n",Type="number"}}}}
    })"#)).records;
    let lua = LuaUnit::file(
        "before.lua".into(),
        b"Owner:RegisterEvent('TEST_TICK')".to_vec(),
    );
    let mut handler = LuaUnit::file(
        "handle.xml".into(),
        b"local n=...\nprint(n+1)\nself:SetAttribute('a',1)".to_vec(),
    );
    handler.owner = Some("Owner".into());
    handler.handler = Some("Owner.OnEvent".into());
    let report = analyze_flow_with(
        &[lua, handler],
        &api,
        &FlowOptions {
            frames,
            include_unknown: false,
        },
    );
    for (line, kind) in [(2, FindingKind::SecretOperation), (3, FindingKind::Combat)] {
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.location.line == line && f.kind == kind),
            "{report:#?}"
        );
    }
}

#[test]
fn limited_reports_distinguish_completed_repeat_from_capped_exploration() {
    assert!(flow("while flag do print(0) end").limited);
    assert!(!flow("repeat local done=true until done").limited);
    let api = extract_api(
        "deep.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({
        Functions={{Name="GetNode",Type="Function",Returns={{Name="node",Type="Node"}}}},
        Tables={{Name="Node",Type="Structure",Fields={{Name="next",Type="Node"}}}}
    })"#,
        ),
    )
    .records;
    assert!(
        analyze_flow(
            &[LuaUnit::file(
                "test.lua".into(),
                b"local node=GetNode()".to_vec()
            )],
            &api
        )
        .limited
    );
}

#[test]
fn conditional_secret_unit_class_uses_the_documented_unit_predicate() {
    let api = extract_api(
        "unit.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({
        Functions={{Name="UnitClass",Type="Function",SecretWhenUnitIdentityRestricted=true,
            Arguments={{Name="unit",Type="UnitToken"}},
            Returns={{Name="className",Type="cstring",ConditionalSecret=true}}}}
    })"#,
        ),
    )
    .records;
    let unit = LuaUnit::file("unit.lua".into(), b"local player = UnitClass('player') == 'Mage'\nlocal target = UnitClass('target') == 'Mage'".to_vec());
    let report = analyze_flow(&[unit], &api);
    let findings: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.location.line, f.kind, f.state))
        .collect();
    assert_eq!(
        findings,
        [(2, FindingKind::SecretOperation, ValueState::Secret)]
    );
}

#[test]
fn global_tinsert_taints_array_elements_and_respects_local_shadowing() {
    let report = flow(
        "local t={}\ntinsert(t,Source())\nSink(t[1])\nlocal u={}\nlocal function tinsert() end\ntinsert(u,Source())\nSink(u[1])",
    );
    let findings: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.location.line, f.kind, f.state))
        .collect();
    assert_eq!(
        findings,
        [(3, FindingKind::SecretArgument, ValueState::Secret)]
    );
}

#[test]
fn nested_script_registration_reaches_xml_parent_key_after_global_reassignment() {
    use lychee_wow_lua::flow::{FlowOptions, analyze_flow_with};
    let frames = xml(r#"<Ui><Frame name="Panel"><Frames><Button name="$parentButton" parentKey="action" protected="true"/></Frames></Frame></Ui>"#).frames;
    let mut handler = LuaUnit::file("Panel.xml".into(),
        b"local button = self.action\nbutton:HookScript('OnClick',function() button:SetAttribute('unit','target') end)".to_vec());
    handler.owner = Some("Panel".into());
    handler.handler = Some("Panel.OnShow".into());
    let reassign = LuaUnit::file("Panel.lua".into(), b"PanelButton = {}\nPanel = {}".to_vec());
    let report = analyze_flow_with(
        &[handler, reassign],
        &[],
        &FlowOptions {
            frames,
            ..Default::default()
        },
    );
    assert_eq!(report.findings.len(), 1, "{report:#?}");
    assert_eq!(
        (report.findings[0].kind, report.findings[0].location.line),
        (FindingKind::Combat, 2)
    );
}

#[test]
fn unknown_method_receiver_does_not_borrow_blizzard_widget_rules() {
    let api = extract_api(
        "widget.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({
        Name="SimpleSliderAPI", Type="ScriptObject",
        Functions={{Name="SetValue",Type="Function",SecretArguments="NotAllowed"}}
    })"#,
        ),
    )
    .records;
    let code = "local value=secretwrap(5)\nThirdParty:SetValue(value)\nCreateFrame('Slider'):SetValue(value)";
    let mut with_predicate = api;
    with_predicate.extend(extract_api("pred.lua",&document(r#"APIDocumentation:AddDocumentationTable({Predicates={{Name="SecretWhenInCombat",Type="Secret"}}})"#)).records);
    let report = analyze_flow(
        &[LuaUnit::file("addon.lua".into(), code.as_bytes().to_vec())],
        &with_predicate,
    );
    let findings: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.location.line, f.kind))
        .collect();
    assert_eq!(findings, [(3, FindingKind::SecretArgument)]);
}

#[test]
fn player_controlled_unit_predicates_match_documented_unit_scopes() {
    let api = extract_api(
        "predicates.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({
        Functions={
            {
                Name="UnitCastingInfo", Type="Function",
                SecretWhenUnitSpellCastRestricted=true,
                Arguments={{Name="unit", Type="UnitTokenPvPRestrictedForAddOns"}},
                Returns={{Name="name", Type="cstring"}, {Name="spellID", Type="number"}}
            },
            {
                Name="GetLossOfControl", Type="Function",
                SecretWhenLossOfControlInfoRestricted=true,
                Arguments={{Name="unitToken", Type="UnitToken"}},
                Returns={{Name="duration", Type="number"}}
            },
            {
                Name="UnitHealthMax", Type="Function",
                SecretWhenUnitHealthMaxRestricted=true,
                Arguments={{Name="unit", Type="UnitToken"}},
                Returns={{Name="max", Type="number"}}
            }
        }
    })"#,
        ),
    )
    .records;

    let clean = r#"
        local _, pSpell = UnitCastingInfo("player")
        local _, petSpell = UnitCastingInfo("pet")
        local pLoc = GetLossOfControl("player")
        local vHp = UnitHealthMax("vehicle")
        if pSpell == 1 and petSpell == 2 and pLoc > 0 and vHp > 0 then
            print("clean")
        end
    "#;
    let clean_report = analyze_flow(
        &[LuaUnit::file("clean.lua".into(), clean.as_bytes().to_vec())],
        &api,
    );
    assert!(
        clean_report.findings.is_empty(),
        "documented player-controlled unit scopes must have no confirmed findings: {clean_report:#?}"
    );
    assert!(
        clean_report.unknown_count > 0,
        "spell cast predicate on player/pet should remain Unknown due to individual spell overrides: {clean_report:#?}"
    );

    let secret_code = r#"
        local _, vSpell = UnitCastingInfo("vehicle")
        local _ = vSpell == 1
        local _, tSpell = UnitCastingInfo("target")
        local _ = tSpell == 1
        local petLoc = GetLossOfControl("pet")
        local _ = petLoc > 0
        local tHp = UnitHealthMax("target")
        local _ = tHp > 0
    "#;
    let secret_report = analyze_flow(
        &[LuaUnit::file(
            "secret.lua".into(),
            secret_code.as_bytes().to_vec(),
        )],
        &api,
    );
    let lines: Vec<usize> = secret_report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::SecretOperation && f.state == ValueState::Secret)
        .map(|f| f.location.line)
        .collect();
    assert_eq!(lines, [3, 5, 7, 9], "{secret_report:#?}");
}

#[test]
fn deferred_player_regen_enabled_registration_clears_combat_unless_other_or_dynamic_event_exists() {
    let deferred_only = r#"
        local frame = CreateFrame("Button", "DeferredKeybindFrame")
        local function UpdateWidgets()
            if not InCombatLockdown() then
                ClearOverrideBindings(frame)
            else
                frame:RegisterEvent("PLAYER_REGEN_ENABLED")
            end
        end
        frame:SetScript("OnEvent", function(self, event)
            self:UnregisterEvent(event)
            ClearOverrideBindings(self)
        end)
    "#;
    let clean = analyze_flow(
        &[LuaUnit::file(
            "clean.lua".into(),
            deferred_only.as_bytes().to_vec(),
        )],
        &[],
    );
    assert!(
        clean.findings.is_empty(),
        "PLAYER_REGEN_ENABLED-only deferred registration must not flag Combat: {clean:#?}"
    );

    let with_other_event = r#"
        local frame = CreateFrame("Button", "MixedKeybindFrame")
        local function UpdateWidgets()
            frame:RegisterEvent("PLAYER_REGEN_ENABLED")
            frame:RegisterEvent("PLAYER_ENTERING_WORLD")
        end
        frame:SetScript("OnEvent", function(self)
            ClearOverrideBindings(self)
        end)
    "#;
    let mixed = analyze_flow(
        &[LuaUnit::file(
            "mixed.lua".into(),
            with_other_event.as_bytes().to_vec(),
        )],
        &[],
    );
    assert!(
        mixed
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.line == 8),
        "mixed events must still flag Combat: {mixed:#?}"
    );

    let with_dynamic_event = r#"
        local frame = CreateFrame("Button", "DynamicKeybindFrame")
        frame:RegisterEvent("PLAYER_REGEN_ENABLED")
        local function RegisterDynamic(ev)
            frame:RegisterEvent(ev)
        end
        frame:SetScript("OnEvent", function(self)
            ClearOverrideBindings(self)
        end)
    "#;
    let dynamic = analyze_flow(
        &[LuaUnit::file(
            "dynamic.lua".into(),
            with_dynamic_event.as_bytes().to_vec(),
        )],
        &[],
    );
    assert!(
        dynamic
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.line == 8),
        "dynamic event registration alongside PLAYER_REGEN_ENABLED must still flag Combat: {dynamic:#?}"
    );
}

#[test]
fn empty_api_snapshot_omits_secret_builtins() {
    use lychee_wow_lua::builtins::{builtin_records, builtin_records_for_api};

    assert!(
        builtin_records().iter().any(|r| r.name == "secretwrap"),
        "unscoped builtin_records() should include secret builtins"
    );
    assert!(
        !builtin_records_for_api(&[])
            .iter()
            .any(|r| r.name == "secretwrap"),
        "empty API snapshot must not enable 12.x secret builtins"
    );
    let report = analyze_flow(
        &[LuaUnit::file(
            "classic.lua".into(),
            b"local v = secretwrap(1)\nlocal n = v + 1".to_vec(),
        )],
        &[],
    );
    assert!(
        report.findings.is_empty(),
        "empty API snapshot must not flag secretwrap on non-secret flavors: {report:#?}"
    );
}

#[test]
fn timer_callbacks_and_deferred_local_alias_registrations_are_analyzed() {
    let report = flow(
        r#"
        C_Timer.After(0, function()
            local v = Source()
            local n = v + 1
            local _ = n
        end)
        local frame = CreateFrame("Frame")
        frame:RegisterEvent("PLAYER_REGEN_ENABLED")
        local function RegisterDeferred(event)
            local target = frame
            target:RegisterUnitEvent(event, "player")
        end
        frame:SetScript("OnEvent", function(self)
            ClearOverrideBindings(self)
        end)
        "#,
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::SecretOperation
                && f.state == ValueState::Secret
                && f.location.line == 4),
        "C_Timer.After callback must propagate secrets: {report:#?}"
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::Combat && f.location.line == 14),
        "deferred local alias registration must keep combat_possible true: {report:#?}"
    );
}

#[test]
fn large_event_registrations_isolate_secret_and_regen_events_from_clean_events() {
    let mut docs = String::from(
        "APIDocumentation:AddDocumentationTable({ Tables={{ Name='SecretPayload', Type='Structure', Fields={{ Name='amount', Type='number', SecretValue=true }} }}, Events={",
    );
    let mut reg = String::from("local frame = CreateFrame('Frame')\n");
    for i in 1..=15 {
        reg.push_str(&format!("frame:RegisterEvent('EVENT_{i}')\n"));
        if i == 1 {
            docs.push_str(
                "{Name='EVENT_1', LiteralName='EVENT_1', Type='Event', SecretPayloads=true, Payload={{Name='value', Type='number'}}},",
            );
        } else if i == 2 {
            docs.push_str(
                "{Name='EVENT_2', LiteralName='EVENT_2', Type='Event', Payload={{Name='info', Type='SecretPayload'}}},",
            );
        } else {
            docs.push_str(&format!(
                "{{Name='EVENT_{i}', LiteralName='EVENT_{i}', Type='Event', Payload={{{{Name='value', Type='number'}}}}}},"
            ));
        }
    }
    docs.push_str("}})");
    let api = extract_api("events.lua", &document(&docs)).records;

    let guarded = format!(
        "{reg}frame:SetScript('OnEvent', function(self, event, value)\n  if event == 'EVENT_1' or event == 'EVENT_2' then return end\n  local n = value + 1\n  local _ = n\nend)\n"
    );
    let clean_report = analyze_flow(
        &[LuaUnit::file("guarded.lua".into(), guarded.into_bytes())],
        &api,
    );
    assert!(
        clean_report.findings.is_empty(),
        "isolated secret events should let clean events pass without false positives: {clean_report:#?}"
    );

    let unguarded = format!(
        "{reg}frame:SetScript('OnEvent', function(self, event, value)\n  if event == 'EVENT_2' then return end\n  local n = value + 1\n  local _ = n\nend)\n"
    );
    let bad_report = analyze_flow(
        &[LuaUnit::file(
            "unguarded.lua".into(),
            unguarded.into_bytes(),
        )],
        &api,
    );
    assert!(
        bad_report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::SecretOperation && f.state == ValueState::Secret),
        "unguarded secret event among >12 registrations must still emit SecretOperation: {bad_report:#?}"
    );
}

#[test]
fn alternative_tables_and_key_types_preserve_secrets() {
    for lua in [
        "local t; if flag then t={v=Source()} else t={v=0} end; Sink(t.v)",
        "local t={}; if flag then t.ready=true end; if not t.ready then Sink(Source()) end",
        "if flag then ready=true end; if not ready then Sink(Source()) end",
        "local function f() if flag then return true end end; if not f() then Sink(Source()) end",
        "local t={ [1]=Source(), ['1']=0 }; Sink(t[1])",
        "local x; local function key() x=Source(); return 'v' end; local t={[key()]=0}; Sink(x)",
        "local t={v=0}; t[unknown]=Source(); Sink(t.v)",
        "local t={v=Source()}; Sink(t[unknown])",
        "local t={}; t.v=Source(); Sink(scrubsecretvalues(t).v)",
        "_G.x=Source(); Sink(x)",
        "x=Source(); local x=0; Sink(_G.x)",
        "local Source=function() return 0 end; local f=_G.Source; Sink(f())",
        "local t={['1']=Source(),[1]=0}; if not issecretvalue(t[1]) then Sink(t['1']) end",
        "local x; repeat x=Source(); do break end; x=0 until true; Sink(x)",
        "local x; repeat if flag then x=Source(); break end; x=0 until true; Sink(x)",
        "local x=0; local function change() x=Source(); return true end; if canaccessallvalues(x, change()) then Sink(x) end",
        "local x=0; local function change() x=Source(); return true end; local y=(not issecretvalue(x) and change()) and Sink(x)",
    ] {
        let report = flow(lua);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret),
            "{lua}: {report:#?}"
        );
    }
}

#[test]
fn unrelated_fields_slots_and_unreachable_sinks_remain_clean() {
    for code in [
        "local t={['1']=Source(),[1]=0}; Sink(t[1])",
        "local t={a=Source(), b=0}; t[unknown]=0; Sink(t.b)",
        "local x=Source(); while true do x=0; do break end; Sink(Source()) end; Sink(x)",
        "local t={Source(), 0}; Sink(table.remove(t))",
        "local x,y=tostringall(0,Source()); Sink(x)",
        "local x,y=unpack({0,Source()}); Sink(x)",
        "local t={Source()}; local key=next(t); Sink(key)",
        "local _G={}; _G.x=Source(); Sink(x)",
    ] {
        let report = flow(code);
        assert!(report.findings.is_empty(), "{code}: {report:#?}");
    }
}

#[test]
fn builtin_results_keep_lua_slot_positions() {
    for lua in [
        "local x=select(2,0,Source()); Sink(x)",
        "local x=select(-1,0,Source()); Sink(x)",
        "local x=select(k,0,Source()); Sink(x)",
        "local t={Source()}; Sink(table.remove(t))",
        "local t={Source(), 0}; table.remove(t); Sink(table.remove(t))",
        "local t; if flag then t={Source()} else t={0,0} end; Sink(table.remove(t))",
        "local t={v=Source()}; local _,x=next(t); Sink(x)",
        "local t={}; table.insert(t,Source()); local _,_,_,_,x=unpack(t); Sink(x)",
        "local _,x=tostringall(0,Source()); Sink(x)",
    ] {
        let report = flow(lua);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret),
            "{lua}: {report:#?}"
        );
    }
}

#[test]
fn deferred_callbacks_share_captures_globals_and_namespace_in_either_order() {
    let metadata = extract_api(
        "api.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({Functions={{Name="Sink",Type="Function",SecretArguments="NotAllowed"},{Name="Source",Type="Function",SecretReturns=true}}})"#,
        ),
    );
    for root in ["x", "Global", "ns.x"] {
        for read_first in [false, true] {
            let write = format!("C_Timer.After(1,function() {root}=Source() end)");
            let read = format!("C_Timer.After(1,function() Sink({root}) end)");
            let pair = if read_first {
                [read, write]
            } else {
                [write, read]
            };
            let mut unit = LuaUnit::file(
                "Addon.lua".into(),
                format!("local _,ns=...; local x; {}", pair.join(";")).into_bytes(),
            );
            unit.namespace = Some("Addon".into());
            let report = analyze_flow(&[unit], &metadata.records);
            assert!(report.findings.iter().any(|f| f.kind==FindingKind::SecretArgument && f.state==ValueState::Secret), "{root}, read_first={read_first}: {report:#?}");
        }
    }
}

#[test]
fn opaque_calls_fill_every_requested_slot_and_record_the_boundary() {
    use lychee_wow_lua::flow::{FlowOptions, analyze_flow_with};
    let metadata = extract_api(
        "api.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({Functions={{Name="Check",Type="Function",SecretArguments="NotAllowed"},{Name="Cast",Type="Function",SecretWhenUnitSpellCastRestricted=true,Arguments={{Name="unit",Type="UnitToken"}}}}})"#,
        ),
    );
    for call in ["external:Read()", "pcall(S)"] {
        let unit = LuaUnit::file(
            "probe.lua".into(),
            format!("local a,b,c,d,e={call}; Check(a,b,c,d,e)").into_bytes(),
        );
        let r = analyze_flow_with(
            &[unit],
            &metadata.records,
            &FlowOptions {
                include_unknown: true,
                ..Default::default()
            },
        );
        assert!(
            r.findings.iter().any(|f| f.kind == FindingKind::Boundary),
            "{call}: {r:#?}"
        );
        assert_eq!(
            r.findings
                .iter()
                .filter(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Unknown)
                .count(),
            5,
            "{call}: {r:#?}"
        );
    }
    let r = analyze_flow_with(
        &[LuaUnit::file(
            "probe.lua".into(),
            b"Cast('player')".to_vec(),
        )],
        &metadata.records,
        &FlowOptions {
            include_unknown: true,
            ..Default::default()
        },
    );
    assert!(
        r.findings.iter().any(|f| f.kind == FindingKind::Boundary
            && f.subject.contains("SecretWhenUnitSpellCastRestricted")),
        "{r:#?}"
    );
    assert!(flow("local =").limited);
}

#[test]
fn game_loads_skip_glue_manifests_at_every_depth() {
    let docs = BTreeMap::from([
        (
            "Glue/Glue.toc".into(),
            document("## AllowLoad: Glue\ncode.lua"),
        ),
        ("Glue/code.lua".into(), document("error()")),
        ("Game/Game.toc".into(), document("## Dependencies: Glue")),
    ]);
    let ctx = LoadContext::from(ProductId::Retail);
    for root in ["Glue/Glue.toc", "Game/Game.toc"] {
        let closure = load_closure(root, &docs, &ctx);
        assert!(closure.steps.is_empty());
        assert!(!closure.files.iter().any(|f| f.starts_with("Glue/")));
        assert!(
            closure
                .trace
                .iter()
                .any(|e| e.target == "Glue/Glue.toc" && e.status == LoadStatus::Excluded)
        );
    }
}

#[test]
fn inline_script_order_and_decoded_carriage_returns_preserve_source_lines() {
    let parsed = xml(
        "<Ui>\n<Script file='a.lua'/><Script>x()&#13;y()&#13;&#10;z()\nq()</Script><Script file='b.lua'/>\n</Ui>",
    );
    use lychee_wow_lua::xml::XmlStep;
    assert!(parsed.errors.is_empty());
    assert_eq!(
        parsed.order,
        [XmlStep::Load(0), XmlStep::Inline(0), XmlStep::Load(1)]
    );
    assert_eq!(parsed.scripts[0].code, "x()\ry()\r\nz()\nq()");
    assert_eq!(parsed.scripts[0].line_map, [2, 2, 2, 3]);
    assert!(
        xml("<?xml version='1.0'?>\n<?xml version='1.0'?>\n<Ui/>")
            .errors
            .iter()
            .any(|err| err.line == 2)
    );
}

#[test]
fn explicit_sequence_indices_keep_record_and_variadic_parameter_order() {
    let api = extract_api(
        "Api.lua",
        &document(
            r#"APIDocumentation:AddDocumentationTable({Functions={
        [2]={Name="Last",Type="Function"},[1]={Name="Variadic",Type="Function",
            Arguments={[2]={Name="...",Type="string"}, {Name="first",Type="number"}},
            Documentation={[1]="description"}}
    }})"#,
        ),
    );
    assert!(api.issues.is_empty(), "{api:?}");
    assert_eq!(
        api.records
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["Variadic", "Last"]
    );
    assert_eq!(api.records[0].documentation, ["description"]);
    let defs = export_api_definitions(&api.records);
    assert!(
        defs.contains("function Variadic(first, ...) end") && defs.contains("---@param ... string"),
        "{defs}"
    );
}

#[test]
fn load_order_tracks_same_line_and_both_for_loop_forms() {
    use lychee_wow_lua::analyzer::check_load_order;
    for code in [
        "F(); function F() end",
        "F=F()",
        "for i=1,F() do end; function F() end",
        "for i=1,2 do F() end; function F() end",
        "for k in F() do end; function F() end",
        "for k in pairs({}) do F() end; function F() end",
    ] {
        let issues =
            check_load_order(&[LuaUnit::file("test.lua".into(), code.as_bytes().to_vec())]);
        assert_eq!(issues.len(), 1, "{code}: {issues:?}");
        assert!(issues[0].detail.contains("F called before definition"));
    }
    assert!(
        check_load_order(&[LuaUnit::file(
            "test.lua".into(),
            b"function F() end; F()".to_vec()
        )])
        .is_empty()
    );
}

#[test]
fn load_order_checks_loop_bodies_and_only_keeps_definite_writes() {
    use lychee_wow_lua::analyzer::check_load_order;
    for (code, expected) in [
        (
            "for i = 1, 0 do\n use(ns.x)\n ns.x = 1\n use(ns.x)\nend\nuse(ns.x)",
            vec![3, 7],
        ),
        (
            "for k in pairs({}) do\n ns.x = k\n use(ns.x)\nend\nuse(ns.x)",
            vec![6],
        ),
        (
            "while ns.x do\n use(ns.x)\n ns.x = 1\n use(ns.x)\nend\nuse(ns.x)",
            vec![2, 3, 7],
        ),
        ("while true do\n use(ns.x)\n break\nend\nns.x = 1", vec![3]),
        (
            "repeat\n use(ns.x)\n ns.x = 1\nuntil ns.x\nuse(ns.x)",
            vec![3],
        ),
        ("ns.x = 1\nwhile flag do use(ns.x) end\nuse(ns.x)", vec![]),
        (
            "repeat\n for k in pairs({}) do ns.x = k end\nuntil ns.x\nns.x = 1",
            vec![4],
        ),
    ] {
        let mut unit = LuaUnit::file(
            "main.lua".into(),
            format!("local _, ns = ...\n{code}").into_bytes(),
        );
        unit.namespace = Some("Addon".into());
        let issues = check_load_order(&[unit]);
        assert_eq!(
            issues.iter().map(|issue| issue.line).collect::<Vec<_>>(),
            expected,
            "{code}: {issues:?}"
        );
    }
}
