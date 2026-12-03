use std::{collections::BTreeSet, fmt::Write as _, fs, io, sync::Barrier, thread};

use lychee_core::ProductId;
use lychee_source::{
    git_store::AddonTree,
    index::{Snapshot, SnapshotFile, Topic},
    ops::{
        Hit, MatchLayer, Query, ValidateDetail, ValidateTarget, query, validate_with_interfaces,
    },
};
use proptest::{collection::vec, prelude::*, sample::Index, test_runner::RngSeed};
use tempfile::tempdir;

#[derive(Clone, Debug)]
struct SourceFile {
    path: String,
    text: String,
    // Names and lines recorded when generating the source, independently of the index.
    symbols: Vec<(String, usize)>,
}

fn source_files() -> impl Strategy<Value = Vec<SourceFile>> {
    let declarations = vec((0u8..8, any::<i16>()), 0..4);
    (
        vec(declarations, 0..5),
        0usize..=2,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(modules, manifests, crlf, bom)| {
            let mut files = Vec::new();
            let mut toc = String::from("## Interface: 120000\n");
            for (i, declarations) in modules.into_iter().enumerate() {
                let leaf = format!("Module{i}.lua");
                writeln!(toc, "{leaf}").unwrap();
                let mut text = String::new();
                let mut symbols = Vec::new();
                for (i, (id, number)) in declarations.into_iter().enumerate() {
                    let name = format!("ProbeFn{id}");
                    writeln!(text, "function {name}() return {number} end").unwrap();
                    symbols.push((name, i + 1));
                }
                files.push(SourceFile {
                    path: format!("Addon/{leaf}"),
                    text,
                    symbols,
                });
            }
            for i in 0..manifests {
                let name = format!("ProbeManifest{i}.toc");
                files.push(SourceFile {
                    path: format!("Addon/{name}"),
                    text: toc.clone(),
                    symbols: vec![(name, 1)],
                });
            }
            for file in &mut files {
                if crlf {
                    file.text = file.text.replace('\n', "\r\n");
                }
                if bom {
                    file.text.insert(0, '\u{feff}');
                }
            }
            files
        })
        .prop_shuffle()
}

fn snapshot(files: &[SourceFile]) -> Snapshot {
    let inputs = files
        .iter()
        .map(|file| (file.path.clone(), file.text.as_bytes().to_vec()))
        .collect();
    Snapshot::build("revision", inputs).unwrap()
}

fn expected_hits(files: &[SourceFile], needle: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for file in files {
        let (topic, kind) = if file.path.ends_with(".lua") {
            (Topic::Lua, "function")
        } else {
            (Topic::Toc, "assignment")
        };
        for (name, line) in &file.symbols {
            if name.starts_with(needle) {
                hits.push(Hit {
                    name: name.clone(),
                    path: file.path.clone(),
                    line: *line,
                    end_line: *line,
                    kind: kind.into(),
                    topic,
                    layer: if name == needle {
                        MatchLayer::Exact
                    } else {
                        MatchLayer::Prefix
                    },
                });
            }
        }
    }
    hits
}

fn sort_hits(hits: &mut [Hit]) {
    hits.sort_by(|a, b| (&a.name, &a.path, a.line).cmp(&(&b.name, &b.path, b.line)));
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(0x536e_6170),
        ..ProptestConfig::with_cases(64)
    })]

    #[test]
    fn permutations_publish_identical_archives_and_round_trip_all_files_and_symbols(mut files in source_files()) {
        let dir = tempdir().unwrap();
        let first = dir.path().join("first.index");
        let second = dir.path().join("second.index");
        snapshot(&files).publish(&first).unwrap();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        snapshot(&files).publish(&second).unwrap();
        prop_assert_eq!(fs::read(&first).unwrap(), fs::read(&second).unwrap());

        let index = SnapshotFile::open(&first).unwrap();
        prop_assert_eq!(index.commit(), "revision");
        prop_assert_eq!(index.coverage().files, files.len());
        prop_assert_eq!(index.coverage().syntax_issues, 0);
        prop_assert_eq!(index.file("absent.lua"), None);
        let mut needles = BTreeSet::from(["Probe", "ProbeFn", "ProbeManifest", "ProbeMissing"]);
        for file in &files {
            prop_assert_eq!(index.file(&file.path), Some(file.text.as_bytes()));
            needles.extend(file.symbols.iter().map(|(name, _)| name.as_str()));
        }
        for needle in needles {
            let request = Query { text: needle.into(), ..Query::default() };
            let mut page = query(&index, &request).unwrap();
            let mut expected = expected_hits(&files, needle);
            sort_hits(&mut page.items);
            sort_hits(&mut expected);
            prop_assert_eq!(page.items, expected, "query {:?}", needle);
            prop_assert_eq!(page.next_offset, None);
        }
    }

    #[test]
    fn a_single_payload_bit_flip_fails_digest_verification(files in source_files(), position in any::<Index>()) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("index");
        snapshot(&files).publish(&path).unwrap();
        let mut archive = fs::read(&path).unwrap();
        // LYCSRC01 has a 64-byte header; only the bytes after it are authenticated payload.
        let payload = &archive[64..];
        let digest = blake3::hash(payload);
        prop_assert_eq!(&archive[16..48], digest.as_bytes().as_slice());
        let bits = payload.len() * 8;
        for bit in [0, position.index(bits), bits - 1] {
            let byte = 64 + bit / 8;
            let mask = 1 << (bit % 8);
            archive[byte] ^= mask;
            fs::write(&path, &archive).unwrap();
            let error = SnapshotFile::open(&path).unwrap_err();
            prop_assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            prop_assert_eq!(error.to_string(), "index digest mismatch");
            archive[byte] ^= mask;
        }
    }

    #[test]
    fn concurrent_equal_writes_agree_and_conflicting_content_cannot_replace_them(n in any::<i32>()) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("winner.index");
        let build = |value| Snapshot::build("same-revision", vec![
            ("one.lua".into(), format!("return {value}").into_bytes()),
        ]).unwrap();
        let winner = build(n);
        let start = Barrier::new(2);
        thread::scope(|scope| {
            let publish = || { start.wait(); winner.publish(&path) };
            let other = scope.spawn(publish);
            publish().unwrap();
            other.join().unwrap().unwrap();
        });
        let original = fs::read(&path).unwrap();
        let error = build(!n).publish(&path).unwrap_err();
        prop_assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        prop_assert_eq!(fs::read(&path).unwrap(), original);
        let index = SnapshotFile::open(&path).unwrap();
        let expected = format!("return {n}");
        prop_assert_eq!(index.file("one.lua"), Some(expected.as_bytes()));
    }
}

#[test]
fn page_cursors_advance_exactly_to_the_next_available_hit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("pages.index");
    let total = 12;
    Snapshot::build(
        "pages",
        vec![(
            "page.lua".into(),
            "-- page_hit\n".repeat(total).into_bytes(),
        )],
    )
    .unwrap()
    .publish(&path)
    .unwrap();
    let index = SnapshotFile::open(&path).unwrap();

    for offset in 0..=total + 1 {
        for limit in 0..=total + 1 {
            let page = query(
                &index,
                &Query {
                    text: "page_hit".into(),
                    topic: Some(Topic::Lua),
                    offset,
                    limit: Some(limit),
                    regex: false,
                },
            )
            .unwrap();
            let end = (offset + limit.max(1)).min(total);
            let lines: Vec<_> = page.items.iter().map(|hit| hit.line).collect();
            assert_eq!(lines, (offset + 1..=end).collect::<Vec<_>>());
            assert_eq!(
                page.next_offset,
                (end < total).then_some(end),
                "offset={offset}, limit={limit}"
            );
            assert_eq!(page.truncated, end < total);
        }
    }
}

#[test]
fn an_empty_blizzard_toc_requires_an_explicit_interface() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("client.index");
    Snapshot::build(
        "client",
        vec![(
            "Interface/AddOns/Blizzard_Test/Blizzard_Test.toc".into(),
            Vec::new(),
        )],
    )
    .unwrap()
    .publish(&path)
    .unwrap();
    let index = SnapshotFile::open(&path).unwrap();
    let manifest = "Addon/Addon.toc";
    let addon = AddonTree {
        manifests: vec![manifest.into()],
        files: [(manifest.into(), b"## Interface: 120000\n".to_vec())].into(),
        ..AddonTree::default()
    };
    let mut target = ValidateTarget {
        product: ProductId::Retail,
        manifest: Some(manifest.into()),
        interface: None,
    };
    let options = ValidateDetail::default();
    let error = validate_with_interfaces(&addon, &index, &target, &options, &[]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("--interface"), "{error}");
    target.interface = Some(120000);
    let report = validate_with_interfaces(&addon, &index, &target, &options, &[]).unwrap();
    assert_eq!(report.manifest, manifest);
    assert!(report.issues.is_empty(), "{:?}", report.issues);
}
