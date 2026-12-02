use lychee_wow_lua::{
    analyzer::scan_lua, api_doc::extract_api, encoding::Document, toc::parse_toc, xml::parse_xml,
};
use proptest::prelude::*;

proptest! {
    #[test]
    fn arbitrary_input_preserves_offsets(raw in proptest::collection::vec(any::<u8>(), 0..512)) {
        let document = Document::new(raw.clone());
        let offsets: Vec<_> = (0..=document.text().len()).map(|i| document.raw_offset(i)).collect();
        prop_assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
        prop_assert_eq!(offsets.last(), Some(&raw.len()));
        parse_toc(&document);
        parse_xml(&document);
        scan_lua("random.lua", &document);
        extract_api("random.lua", &document);
    }
}

#[test]
fn excessive_lua_nesting_becomes_explicit_coverage() {
    let raw = format!("return {}1{}", "(".repeat(2048), ")".repeat(2048));
    let facts = scan_lua("deep.lua", &Document::new(raw.into_bytes()));
    assert_eq!(facts.diagnostics[0].code, "syntax-limit");
    assert_eq!(facts.diagnostics[0].location.line, 1);
}

#[test]
fn load_closure_keeps_dependency_order_conditions_and_cycles() {
    use lychee_wow_lua::toc::{LoadContext, LoadStatus, LoadStep, load_closure};
    let documents: std::collections::BTreeMap<String, Document> = [
        ("Addon/Addon.toc", "## Interface: 120105, 120100\n## Dependencies: Library\n## OptionalDeps: Unavailable\n[Family]\\View.xml\n[Game]\\Extra.lua\nOmit.lua [AllowLoadGameType classic]\nMissing.lua\n"),
        ("Library/Library.toc", "Library.lua\n"),
        ("Library/Library.lua", ""),
        ("Addon/Mainline/View.xml", r#"<Ui><sCriPt FiLE="Nested.lua"/><Include file="View.xml"/><Include file="Nested.lua"/></Ui>"#),
        ("Addon/Mainline/Nested.lua", ""),
        ("Addon/Standard/Extra.lua", ""),
    ].into_iter().map(|(path, raw)| (path.into(), Document::new(raw.as_bytes().to_vec()))).collect();
    let toc = parse_toc(&documents["Addon/Addon.toc"]);
    assert_eq!(toc.interfaces, [120105, 120100]);
    let closure = load_closure(
        "Addon/Addon.toc",
        &documents,
        &LoadContext {
            family: "Mainline".into(),
            game: "Standard".into(),
            text_locale: "enUS".into(),
        },
    );
    assert_eq!(
        closure.steps,
        [
            LoadStep::Lua("Library/Library.lua".into()),
            LoadStep::Lua("Addon/Mainline/Nested.lua".into()),
            LoadStep::Lua("Addon/Standard/Extra.lua".into()),
        ]
    );
    for status in [
        LoadStatus::OptionalMissing,
        LoadStatus::Cycle,
        LoadStatus::Duplicate,
        LoadStatus::Excluded,
        LoadStatus::Missing,
    ] {
        assert!(
            closure.trace.iter().any(|entry| entry.status == status),
            "{status:?}"
        );
    }
}

#[test]
fn xml_inline_and_encoding_keep_original_locations() {
    let xml = Document::new(b"\xef\xbb\xbf<Ui>\n<Frame name=\"Widget\"><Scripts>\n<OnLoad><![CDATA[\nself:Show()\n]]></OnLoad></Scripts></Frame>\n<!--\xff--></Ui>".to_vec());
    let result = parse_xml(&xml);
    assert_eq!(xml.raw_offset(0), 3);
    assert_eq!(xml.warning().unwrap().line, 6);
    assert!(result.scripts.iter().any(|script| {
        script.line
            + script.code[..script.code.find("self").unwrap()]
                .matches('\n')
                .count()
            == 4
    }));
}

#[test]
fn nested_calls_keep_decoded_offsets_when_display_locations_are_remapped() {
    use lychee_wow_lua::analyzer::{LuaUnit, RelationshipKind, WowLuaAnalyzer};
    let text = "if Outer then Outer(Inner()) else Legacy() end";
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend(text.as_bytes());
    let mut unit = LuaUnit::file("Example.xml".into(), bytes);
    unit.inline_lines = vec![17];
    unit.handler = Some("OnLoad".into());
    let analyzer = WowLuaAnalyzer::new(Vec::new(), Vec::new());
    let report = analyzer.analyze(&[unit]);
    let facts = &report.facts[0];
    let mut calls = 0;
    for edge in facts
        .relationships
        .iter()
        .filter(|e| e.kind == RelationshipKind::Call)
    {
        let offset = edge.parser_offset.unwrap();
        assert_eq!(Some(offset), text.rfind(&edge.to));
        assert_eq!((edge.location.line, edge.location.byte), (17, None));
        assert_eq!(
            facts.guards.is_guarded(offset, &edge.to),
            edge.to == "Outer"
        );
        calls += 1;
    }
    assert_eq!(calls, 3);
}

#[test]
fn locale_filters_and_xml_paths_follow_the_owning_manifest() {
    use lychee_core::ProductId;
    use lychee_wow_lua::toc::{LoadContext, LoadStatus, load_closure};
    let context = LoadContext::from(ProductId::Retail);
    let docs = [
        ("Main/Main.toc", "## Dependencies: Dep"),
        ("Dep/Dep.toc", "Libs/embeds.xml\n[TextLocale].lua [AllowLoadTextLocale ENus, zhCN]\nNotHere.lua [AllowLoadTextLocale deDE esES]"),
        ("Dep/enUS.lua", ""),
        ("Dep/Libs/embeds.xml", r#"<Ui><Include file="Core\View.xml"/><Script file="Shared.lua"/></Ui>"#),
        ("Dep/Core/View.xml", r#"<Ui><Script file="Libs\LibStub.lua"/></Ui>"#),
        ("Dep/Libs/LibStub.lua", ""),
        ("Dep/Libs/Shared.lua", ""),
        ("Dep/Shared.lua", ""),
    ].into_iter().map(|(p, s)| (p.into(), Document::new(s.into()))).collect();
    let result = load_closure("Main/Main.toc", &docs, &context);
    assert_eq!(
        result.files,
        [
            "Main/Main.toc",
            "Dep/Dep.toc",
            "Dep/Libs/embeds.xml",
            "Dep/Core/View.xml",
            "Dep/Libs/LibStub.lua",
            "Dep/Libs/Shared.lua",
            "Dep/enUS.lua"
        ]
    );
    assert_eq!(result.trace.last().unwrap().status, LoadStatus::Excluded);
    assert_eq!(
        context.resolve_load("[AudioLocale].ogg"),
        ("enUS.ogg".into(), LoadStatus::Loaded)
    );
}

#[test]
fn reading_a_namespace_field_to_check_absence_does_not_require_an_earlier_write() {
    use lychee_wow_lua::analyzer::{LuaUnit, check_load_order};
    let code =
        "local _, ns = ...\nif not ns.FONT and type(font) == 'string' then ns.FONT = font end";
    let mut unit = LuaUnit::file("Init.lua".into(), code.into());
    unit.namespace = Some("Probe".into());
    assert!(check_load_order(&[unit]).is_empty());
}
