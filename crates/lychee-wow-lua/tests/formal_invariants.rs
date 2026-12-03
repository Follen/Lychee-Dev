use std::collections::{BTreeMap, BTreeSet};

use lychee_wow_lua::{
    analyzer::{LuaUnit, scan_lua},
    api_doc::extract_api,
    builtins,
    encoding::Document,
    flow::{FindingKind, FlowOptions, FlowReport, ValueState, analyze_flow_with},
    toc::{LoadContext, LoadStatus, load_closure, parse_toc, relative_path},
    widgets,
    xml::parse_xml,
};
use proptest::{collection::vec, prelude::*, test_runner::RngSeed};

fn document_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        vec(any::<u8>(), 0..320),
        vec(any::<char>(), 0..80)
            .prop_map(|chars| chars.into_iter().collect::<String>().into_bytes()),
        vec(
            prop_oneof![any::<u8>(), Just(b'\r'), Just(b'\n'), Just(0xff)],
            0..96
        ),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0x4c75_6144),
        ..ProptestConfig::with_cases(96)
    })]

    #[test]
    fn document_preserves_bytes_and_maps_every_line(input in document_bytes()) {
        for prefix in [b"".as_slice(), b"\xef\xbb\xbf"] {
            let bytes = [prefix, &input].concat();
            let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let doc = Document::new(bytes.clone());
            prop_assert_eq!(doc.raw(), bytes.as_slice());
            prop_assert_eq!(doc.text(), String::from_utf8_lossy(body));
            let normalized = doc.text().replace("\r\n", "\n").replace('\r', "\n");
            prop_assert!(doc.lines().eq(normalized.split('\n')));

            // Walk the original bytes, so lossy decoding cannot shift the expected raw starts.
            let bom = bytes.len() - body.len();
            let mut raw_starts = vec![bom];
            let mut i = bom;
            while i < bytes.len() {
                match bytes[i] {
                    b'\r' if bytes.get(i + 1) == Some(&b'\n') => i += 2,
                    b'\r' | b'\n' => i += 1,
                    _ => { i += 1; continue; }
                }
                raw_starts.push(i);
            }
            prop_assert_eq!(doc.line_start(0), None);
            for (index, &raw_start) in raw_starts.iter().enumerate() {
                let line = index + 1;
                let start = doc.line_start(line).expect("every logical line has a start");
                prop_assert!(start <= doc.text().len());
                prop_assert_eq!(doc.raw_offset(start), raw_start);
                prop_assert_eq!(doc.line(start), line);
                if line > 1 {
                    prop_assert!(doc.line_start(line - 1).unwrap() < start);
                    prop_assert_eq!(doc.line(start - 1), line - 1);
                }
            }
            prop_assert_eq!(doc.line(doc.text().len()), raw_starts.len());
            prop_assert_eq!(doc.line_start(raw_starts.len() + 1), None);
            prop_assert_eq!(doc.raw_offset(doc.text().len()), bytes.len());
            prop_assert_eq!(doc.into_raw(), bytes);
        }
    }

    #[test]
    fn parsers_accept_arbitrary_bytes_without_panicking(input in document_bytes()) {
        let doc = Document::new(input);
        let lines = 1..=doc.lines().count();
        let toc = parse_toc(&doc);
        prop_assert!(toc.loads.iter().chain(&toc.dependencies).chain(&toc.optional_dependencies)
            .all(|load| lines.contains(&load.line)));
        let xml = parse_xml(&doc);
        prop_assert!(xml.errors.iter().all(|error| lines.contains(&error.line)));
        let lua = scan_lua("input.lua", &doc);
        prop_assert!(lua.diagnostics.iter().all(|message| lines.contains(&message.location.line)));
    }

    #[test]
    fn toc_and_xml_reject_paths_outside_the_input_tree(
        stem in "[a-zA-Z]{1,12}", drive in b'A'..=b'Z', depth in 1usize..5,
        separator in prop_oneof![Just("/"), Just("\\")],
    ) {
        let manifest = "Addon.toc";
        let directory = "sub/".repeat(depth);
        let xml = format!("{directory}Frame.xml");
        let leaf = format!("{stem}.lua");
        let escape = format!("{}{leaf}", format!("..{separator}").repeat(depth + 1));
        let paths = [
            format!("/{leaf}"), format!("\\{leaf}"), format!("\\\\server\\share\\{leaf}"),
            format!("{}:{separator}{leaf}", char::from(drive)),
            format!("{}:{leaf}", char::from(drive.to_ascii_lowercase())),
            format!("{stem}\0{leaf}"), escape,
        ];
        let mut toc_text = format!("{xml}\n");
        let mut xml_text = String::from("<Ui>");
        for path in &paths {
            prop_assert_eq!(relative_path(manifest, path), None);
            prop_assert_eq!(relative_path(&xml, path), None);
            toc_text.push_str(&format!("{path}\n"));
            xml_text.push_str(&format!("<Include file='{path}'/>"));
        }
        xml_text.push_str(&format!("<Script file='./{leaf}'/></Ui>"));
        let valid = format!("{directory}{leaf}");
        let docs = BTreeMap::from([
            (manifest.to_owned(), Document::new(toc_text.into_bytes())),
            (xml.clone(), Document::new(xml_text.into_bytes())),
            (valid.clone(), Document::new(Vec::new())),
        ]);
        let closure = load_closure(manifest, &docs, &LoadContext::default());
        prop_assert_eq!(closure.files, [manifest, &xml, &valid]);
        for owner in [manifest, &xml] {
            let rejected: Vec<_> = closure.trace.iter()
                .filter(|edge| edge.from == owner && edge.status == LoadStatus::Unresolved)
                .map(|edge| &edge.requested).collect();
            prop_assert_eq!(rejected, paths.iter().collect::<Vec<_>>());
        }
    }
}

#[test]
fn every_widget_has_one_finite_chain_to_object() {
    let hierarchy: BTreeMap<_, _> = widgets::hierarchy()
        .map(|(name, parent, classes)| (name, (parent, classes)))
        .collect();
    let mut names = BTreeSet::new();
    let mut owned_classes = BTreeSet::new();
    for (name, _, own_classes) in widgets::hierarchy() {
        assert!(names.insert(name.to_ascii_lowercase()), "{name}");
        assert_eq!(widgets::canonical_widget(name), Some(name));
        for &class in own_classes {
            assert!(owned_classes.insert(class), "{class} has multiple owners");
            assert_eq!(widgets::class_widget(class), Some(name));
        }
        let mut visited = BTreeSet::new();
        let mut expected = Vec::new();
        let mut current = name;
        loop {
            assert!(
                visited.insert(current),
                "cycle from {name} through {current}"
            );
            let (parent, classes) = hierarchy[current];
            expected.extend_from_slice(classes);
            let Some(parent) = parent else {
                assert_eq!(current, "Object", "root of {name}");
                break;
            };
            current = parent;
        }
        // Only call the unbounded public resolver after proving the chain terminates.
        assert_eq!(widgets::api_classes(name), expected, "{name}");
    }
    assert!(names.contains("object"));
}

#[test]
fn widget_aliases_resolve_to_one_canonical_widget() {
    // The public resolver accepts these spellings but does not enumerate aliases.
    for (alias, target) in [
        ("Checkbox", "CheckButton"),
        ("ItemButton", "Button"),
        ("DropdownButton", "Button"),
        ("EventButton", "Button"),
        ("ContainedAlertFrame", "Button"),
        ("EventFrame", "Frame"),
        ("EventEditBox", "EditBox"),
        ("ScrollingMessageFrame", "Frame"),
        ("WorldFrame", "Frame"),
        ("ModelSceneFrame", "ModelScene"),
        ("ArchaeologyDigSite", "ArchaeologyDigSiteFrame"),
    ] {
        assert_eq!(widgets::canonical_widget(target), Some(target));
        for spelling in [
            alias.to_owned(),
            alias.to_ascii_lowercase(),
            alias.to_ascii_uppercase(),
        ] {
            assert_eq!(widgets::canonical_widget(&spelling), Some(target));
        }
    }
}

#[test]
fn builtin_names_and_replacement_aliases_are_unambiguous() {
    let records = builtins::builtin_records();
    let mut names = BTreeSet::new();
    for record in &records {
        assert!(
            names.insert(record.name.as_str()),
            "duplicate {}",
            record.name
        );
    }
    for &(alias, replacement) in builtins::REMOVED_GLOBAL_REPLACEMENTS {
        assert!(
            names.insert(alias),
            "ambiguous builtin or replacement: {alias}"
        );
        assert!(!replacement.is_empty());
        assert_eq!(
            builtins::removed_global_replacement(alias),
            Some(replacement)
        );
    }
    for (alias, target) in [
        ("SpellIdentifier", "number|string"),
        ("UnitToken", "string"),
        ("UnitTokenOptional", "string?"),
        ("UnitTokenVariant", "string"),
        ("UnitTokenRestrictedForAddOns", "string"),
        ("AuraData", "table"),
        ("WOWGUID", "string"),
        ("FrameEvent", "string"),
        ("FramePoint", "string"),
        ("DrawLayer", "string"),
        ("FrameStrata", "string"),
        ("FileAsset", "string|number"),
        ("TextureAsset", "string|number"),
        ("TextureAssetDisk", "string|number"),
        ("uiUnit", "number"),
        ("luaIndex", "number"),
        ("normalizedValue", "number"),
    ] {
        let record = builtins::builtin_typedef(alias).unwrap();
        assert_eq!(record.name, alias);
        assert_eq!(record.attributes["AliasOf"], target, "{alias}");
    }
}

fn flow(units: &[(&str, &str)]) -> FlowReport {
    let docs = br#"APIDocumentation:AddDocumentationTable({
        Predicates = {{ Name = "SecretWhenInCombat", Type = "Secret" }},
        Functions = {
            { Name = "Source", Type = "Function", SecretReturns = true,
              Returns = {{ Name = "value", Type = "number" }} },
            { Name = "Sink", Type = "Function", SecretArguments = "NotAllowed",
              Arguments = {{ Name = "value", Type = "number" }} },
        },
    })"#;
    let api = extract_api("Docs.lua", &Document::new(docs.to_vec()));
    assert!(api.issues.is_empty(), "{:?}", api.issues);
    let units: Vec<_> = units
        .iter()
        .map(|&(path, code)| LuaUnit {
            namespace: Some("Addon".into()),
            ..LuaUnit::file(path.into(), code.as_bytes().to_vec())
        })
        .collect();
    let report = analyze_flow_with(
        &units,
        &api.records,
        &FlowOptions {
            include_unknown: true,
            ..FlowOptions::default()
        },
    );
    assert!(!report.limited, "{report:#?}");
    report
}

#[test]
fn secret_returns_reach_direct_local_and_closure_sinks() {
    let lua = "Sink(Source())\n\
               local value = Source()\n\
               local alias = value\n\
               Sink(alias)\n\
               local function captured() return alias end\n\
               local read = captured\n\
               Sink(read())\n\
               Sink(42)";
    let report = flow(&[("Test.lua", lua)]);
    let lines: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret)
        .map(|f| f.location.line)
        .collect();
    assert_eq!(lines, [1, 4, 7], "{report:#?}");
}

#[test]
fn shared_namespace_preserves_secret_origin_across_files() {
    let report = flow(&[
        ("Writer.lua", "local _, ns = ...\nns.value = Source()"),
        ("Reader.lua", "local _, ns = ...\nSink(ns.value)"),
    ]);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.kind == FindingKind::SecretArgument
                && f.state == ValueState::Secret
                && f.location.path == "Reader.lua"
                && f.location.line == 2
                && f.chain
                    .iter()
                    .any(|step| step.location.path == "Writer.lua" && step.location.line == 2)),
        "{report:#?}"
    );
}

#[test]
fn early_return_narrows_only_the_guarded_value_on_fallthrough() {
    let lua = "local x = Source()\n\
               Sink(x)\n\
               if issecretvalue(x) then return end\n\
               Sink(x)\n\
               Sink(Source())";
    let report = flow(&[("Guard.lua", lua)]);
    let sinks: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::SecretArgument)
        .map(|f| (f.location.line, f.state))
        .collect();
    assert_eq!(
        sinks,
        [(2, ValueState::Secret), (5, ValueState::Secret)],
        "{report:#?}"
    );
}

#[test]
fn comparisons_and_arithmetic_detect_either_secret_operand() {
    for operator in [
        "==", "~=", "<", "<=", ">", ">=", "+", "-", "*", "/", "%", "^",
    ] {
        let lua = format!(
            "local a = Source() {operator} 2\nlocal b = 2 {operator} Source()\nlocal c = 2 {operator} 3"
        );
        let report = flow(&[("Operands.lua", &lua)]);
        let operations: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::SecretOperation)
            .map(|f| (f.location.line, f.subject.as_str(), f.state))
            .collect();
        assert_eq!(
            operations,
            [
                (1, operator, ValueState::Secret),
                (2, operator, ValueState::Secret)
            ],
            "{report:#?}"
        );
    }
}
