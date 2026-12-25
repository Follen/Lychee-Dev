//! Frozen public-API workloads. Setup, result validation and digesting are outside the timer.
use std::{
    error::Error,
    fs,
    hint::black_box,
    io::{self, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Instant,
};

use arrow::array::{Array, Int64Array, RecordBatch, StringArray, UInt64Array};
use bytes::Bytes;
use clap::Parser;
use lychee_data::{db2, dbd, graph, hotfix, listfile, sql};
use lychee_source::{
    git_store::{GitSelection, GitStore, read_addon},
    index::{Snapshot, SnapshotFile},
    ops,
};
use lychee_wow_lua::{analyzer::LuaUnit, flow};
use serde::Serialize;
use tokio::runtime::Runtime;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Parser)]
struct Args {
    #[arg(long, default_value = "")]
    filter: String,
    #[arg(long, default_value = "7")]
    samples: NonZeroUsize,
    #[arg(long)]
    sensitivity: bool,
    /// Write the report here. Relative paths start at the workspace root.
    #[arg(long)]
    json: Option<PathBuf>,
    // Cargo appends this flag when launching a harness-free bench.
    #[arg(long, hide = true)]
    bench: bool,
}

#[derive(Serialize)]
struct Measurement {
    name: String,
    samples: Vec<f64>,
    median_us: f64,
    min_us: f64,
    max_us: f64,
    work_count: usize,
    work_unit: String,
    errors: usize,
    digest: String,
}

struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn json(value: &impl Serialize) -> Result<Self> {
        let mut digest = Self::new();
        serde_json::to_writer(&mut digest, value)?;
        Ok(digest)
    }
    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
}

impl Write for Digest {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Suite {
    args: Args,
    results: Vec<Measurement>,
}

impl Suite {
    fn selected(&self, name: &str) -> bool {
        name.contains(&self.args.filter)
    }

    fn measure<T>(
        &mut self,
        name: &str,
        unit: &str,
        mut run: impl FnMut() -> Result<T>,
        verify: impl Fn(&T) -> Result<(usize, Digest)>,
    ) -> Result<()> {
        eprintln!("Warming {name}");
        let warm = black_box(run()?);
        let (count, expected) = verify(&warm)?;
        drop(warm);
        let mut samples = Vec::with_capacity(self.args.samples.get());
        for _ in 0..self.args.samples.get() {
            let start = Instant::now();
            let output = black_box(run()?);
            let elapsed = start.elapsed();
            let (actual, digest) = verify(&output)?;
            assert_eq!(actual, count, "{name} work count changed");
            assert_eq!(digest.0, expected.0, "{name} output changed");
            samples.push(elapsed.as_secs_f64() * 1e6);
        }
        let mut sorted = samples.clone();
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        let median = (sorted[(n - 1) / 2] + sorted[n / 2]) / 2.0;
        let digest = format!("{:016x}", expected.0);
        println!(
            "{name:<36} {median:>12.1} {:>12.1} {:>12.1} {count:>9} {unit:<25} {:>6} {digest}",
            sorted[0],
            sorted[n - 1],
            0
        );
        self.results.push(Measurement {
            name: name.into(),
            samples,
            median_us: median,
            min_us: sorted[0],
            max_us: sorted[n - 1],
            work_count: count,
            work_unit: unit.into(),
            errors: 0,
            digest,
        });
        Ok(())
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let cache = root.join(".tmp/bench-cache");
    fs::create_dir_all(&cache)?;
    let git = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()?;
    if !git.status.success() {
        return Err("git rev-parse HEAD failed".into());
    }
    let git_head = std::str::from_utf8(&git.stdout)?.trim();
    let mut suite = Suite {
        args,
        results: Vec::new(),
    };
    println!(
        "{:<36} {:>12} {:>12} {:>12} {:>9} {:<25} {:>6} FNV-1a",
        "workload", "median µs", "min µs", "max µs", "work", "unit", "errors"
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    for small in [true, false] {
        if small && !suite.args.sensitivity {
            continue;
        }
        data_workloads(&mut suite, &rt, &cache, small)?;
        lua_workload(&mut suite, small)?;
    }
    source_workloads(&mut suite, &root, &cache)?;
    #[cfg(feature = "emulate")]
    emulate_and_vm_workloads(&mut suite)?;
    if suite.results.is_empty() {
        return Err(format!("no workload matches {:?}", suite.args.filter).into());
    }
    if let Some(path) = &suite.args.json {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let report = serde_json::json!({"git_head": git_head, "samples": suite.args.samples.get(), "results": suite.results});
        let bytes = serde_json::to_vec_pretty(&report)?;
        lychee_core::replace_output(&path, |w| w.write_all(&bytes))?;
    }
    Ok(())
}

fn put(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

const LAYOUT: usize = 0xaabbccdd;
const PAIR: &str = "COLUMNS\nuint ID\nuint Value\nLAYOUT AABBCCDD\n$id$ID<u32>\nValue<u32>";

fn bind(bytes: Vec<u8>, layout: &str) -> Result<db2::Table> {
    let db = db2::parse(Bytes::from(bytes))?;
    let doc = dbd::parse(layout)?;
    let def = doc.select(Some(db.metadata().layout_hash), None)?;
    Ok(db.bind(def.clone())?)
}

// One WDC5 section, inline ID and 32-bit uncompressed fields. String pointers
// are relative to the field in the virtual concatenated record/string areas.
fn fixed<const N: usize>(
    rows: usize,
    strings: &[u8],
    mut row: impl FnMut(u32) -> [u32; N],
) -> Vec<u8> {
    let start = 132 + 112 + N * 28;
    let mut bytes = vec![0; start];
    bytes[..4].copy_from_slice(b"WDC5");
    put(&mut bytes, 4, 5);
    for (offset, value) in [
        (4, rows),
        (8, N),
        (12, N * 4),
        (16, strings.len()),
        (24, LAYOUT),
        (28, 1),
        (32, rows),
        (44, N),
        (56, N * 24),
        (68, 1),
        (80, start),
        (84, rows),
        (88, strings.len()),
    ] {
        put(&mut bytes, 132 + offset, value);
    }
    for i in 0..N {
        put(&mut bytes, 132 + 112 + i * 4, (i * 4) << 16);
        put(
            &mut bytes,
            132 + 112 + N * 4 + i * 24,
            (32 << 16) | (i * 32),
        );
    }
    for id in 1..=rows as u32 {
        for value in row(id) {
            bytes.extend(value.to_le_bytes());
        }
    }
    bytes.extend(strings);
    bytes
}

fn engine(table: db2::Table) -> Result<sql::Engine> {
    let mut catalog = graph::Catalog::default();
    catalog.insert("Bench", table)?;
    Ok(sql::Engine::new(Arc::new(catalog)))
}

fn col<T: Array + 'static>(batch: &RecordBatch, i: usize) -> &T {
    let column = batch.column(i);
    assert_eq!(column.null_count(), 0, "unexpected null at column {i}");
    column.as_any().downcast_ref().expect("fixture Arrow type")
}

fn data_workloads(suite: &mut Suite, rt: &Runtime, cache: &Path, small: bool) -> Result<()> {
    let suffix = if small { "/small" } else { "" };
    let rows = if small { 2_000 } else { 500_000 };
    let narrow = format!("data_sql_narrow_range{suffix}");
    let count = format!("data_sql_count_star{suffix}");
    if suite.selected(&narrow) || suite.selected(&count) {
        let schema = "COLUMNS\nuint ID\nstring Name\nuint Flags\nLAYOUT AABBCCDD\n$id$ID<u32>\nName\nFlags<u32>";
        let names: Vec<_> = (0..256).map(|i| format!("Spell {i:03}")).collect();
        let pool = names
            .iter()
            .flat_map(|s| s.bytes().chain([0]))
            .collect::<Vec<_>>();
        let db = fixed(rows, &pool, |id| {
            [
                id,
                (rows as u32 + 1 - id) * 12 - 4 + (id % 256) * 10,
                id % 128,
            ]
        });
        let engine = engine(bind(db, schema)?)?;
        let low = rows - 100;
        if suite.selected(&narrow) {
            let query = sql::Query {
                text: format!(
                    "SELECT ID, Name FROM Bench WHERE ID >= {low} AND ID < {}",
                    low + 64
                ),
                ..Default::default()
            };
            suite.measure(
                &narrow,
                "rows_scanned",
                || Ok(rt.block_on(engine.query(&query))?),
                |out| {
                    let mut hits = Vec::new();
                    for batch in &out.batches {
                        assert_eq!(batch.num_columns(), 2);
                        let ids = col::<UInt64Array>(batch, 0);
                        let names = col::<StringArray>(batch, 1);
                        hits.extend((0..batch.num_rows()).map(|i| (ids.value(i), names.value(i))));
                    }
                    hits.sort_unstable();
                    assert_eq!(hits.len(), 64);
                    for (i, &(id, name)) in hits.iter().enumerate() {
                        assert_eq!(id as usize, low + i);
                        assert_eq!(name, names[id as usize % 256]);
                    }
                    Ok((out.scans.iter().map(|s| s.rows).sum(), Digest::json(&hits)?))
                },
            )?;
        }
        if suite.selected(&count) {
            let query = sql::Query {
                text: "SELECT COUNT(*) AS n FROM Bench".into(),
                ..Default::default()
            };
            suite.measure(
                &count,
                "rows_scanned",
                || Ok(rt.block_on(engine.query(&query))?),
                |out| {
                    let values: Vec<_> = out
                        .batches
                        .iter()
                        .flat_map(|b| col::<Int64Array>(b, 0).values().iter().copied())
                        .collect();
                    assert_eq!(values, [rows as i64]);
                    Ok((
                        out.scans.iter().map(|s| s.rows).sum(),
                        Digest::json(&values)?,
                    ))
                },
            )?;
        }
    }
    let name = format!("data_listfile_lookup{suffix}");
    if suite.selected(&name) {
        bench_listfile(suite, &name, cache, rows)?;
    }
    let name = format!("data_graph_reverse_fk{suffix}");
    if suite.selected(&name) {
        let (parents, children) = if small { (4, 2_000) } else { (32, 200_000) };
        bench_graph(suite, &name, parents, children)?;
    }
    let name = format!("data_db2_sparse_scan{suffix}");
    if suite.selected(&name) {
        bench_sparse(suite, rt, &name, if small { 500 } else { 20_000 })?;
    }
    let name = format!("data_hotfix_xfth_overlay{suffix}");
    if suite.selected(&name) {
        let (entries, tables) = if small { (1_000, 4) } else { (50_000, 32) };
        bench_hotfix(suite, &name, entries, tables)?;
    }
    Ok(())
}

fn bench_listfile(suite: &mut Suite, name: &str, cache: &Path, rows: usize) -> Result<()> {
    let path = cache.join(format!("listfile-{rows}.csv"));
    let target = rows as u32 - 50;
    lychee_core::replace_output(&path, |w| -> io::Result<()> {
        let mut w = io::BufWriter::new(w);
        for i in 1..=rows as u32 {
            let (id, leaf) = match i {
                n if n == target + 1 => (target, i),
                n if n == target + 2 => (i, target),
                n if n == target + 3 => (target, target),
                _ => (i, i),
            };
            writeln!(w, "{id};Interface\\ICONS\\Spell_{leaf}.BlP")?;
        }
        w.flush()
    })?;
    let by_id = listfile::Query {
        file_id: Some(target),
        ..Default::default()
    };
    let path_text = format!("interface/icons/spell_{target}.blp");
    let by_path = listfile::Query {
        path: Some(path_text.clone()),
        ..Default::default()
    };
    let bytes = path.metadata()?.len();
    suite.measure(
        name,
        &format!("rows_matched ({bytes} B)"),
        || {
            let csv = fs::read(&path)?;
            let list = listfile::Listfile::parse_text(
                listfile::Format::CommunityCsv,
                &csv,
                &Default::default(),
            )?;
            Ok((list.search(&by_id), list.search(&by_path), list.rejected))
        },
        |(ids, paths, rejected)| {
            assert_eq!(*rejected, 0);
            assert!(!ids.truncated && !paths.truncated);
            assert_eq!(ids.entries.len(), 2);
            assert_eq!(
                ids.entries[0],
                listfile::Entry {
                    id: target,
                    path: path_text.clone()
                }
            );
            assert_eq!(
                ids.entries[1],
                listfile::Entry {
                    id: target,
                    path: format!("interface/icons/spell_{}.blp", target + 1)
                }
            );
            assert_eq!(
                paths.entries,
                [
                    ids.entries[0].clone(),
                    listfile::Entry {
                        id: target + 2,
                        path: path_text.clone()
                    }
                ]
            );
            Ok((
                ids.entries.len() + paths.entries.len(),
                Digest::json(&(ids, paths))?,
            ))
        },
    )
}

fn bench_graph(suite: &mut Suite, name: &str, parents: usize, children: usize) -> Result<()> {
    let mut cat = graph::Catalog::default();
    cat.insert(
        "Parent",
        bind(fixed(parents, &[], |id| [id, id * 10]), PAIR)?,
    )?;
    let child_layout =
        "COLUMNS\nuint ID\nuint<Parent::ID> ParentID\nLAYOUT AABBCCDD\n$id$ID<u32>\nParentID<u32>";
    // Unassigned children have ParentID zero. Each parent owns two of the last rows.
    let first = (children - 2 * parents) as u32;
    let child = fixed(children, &[], |id| {
        [
            id,
            if id > first {
                (id - first - 1) / 2 + 1
            } else {
                0
            },
        ]
    });
    cat.insert("Child", bind(child, child_layout)?)?;
    let def = dbd::parse(PAIR)?.variants.remove(0).definition;
    for i in 0..64 {
        cat.register_definition(&format!("Unrelated{i}"), def.clone())?;
    }
    let opts = graph::ExpandOptions {
        direction: Some(graph::Direction::Incoming),
        ..Default::default()
    };
    suite.measure(
        name,
        "parent_expansions",
        || {
            (1..=parents as u64)
                .map(|id| {
                    Ok(cat.expand_entity_with_options(
                        "Parent",
                        &graph::EntityQuery::Id(id),
                        1,
                        false,
                        &opts,
                    )?)
                })
                .collect::<Result<Vec<_>>>()
        },
        |results| {
            assert_eq!(results.len(), parents);
            for (i, result) in results.iter().enumerate() {
                assert!(!result.truncated);
                assert_eq!(result.entities.len(), 1);
                let root = &result.entities[0];
                assert_eq!(root.id, i as u64 + 1);
                assert_eq!(root.links.len(), 1);
                let linked = &root.links[0].entities;
                assert_eq!(linked.len(), 2);
                for (j, c) in linked.iter().enumerate() {
                    assert_eq!(c.id, u64::from(first) + (2 * i + j + 1) as u64);
                    assert_eq!(c.fields["ParentID"], root.id);
                }
            }
            Ok((results.len(), Digest::json(results)?))
        },
    )
}

fn bench_sparse(suite: &mut Suite, rt: &Runtime, name: &str, rows: usize) -> Result<()> {
    const COLS: usize = 48;
    let mut columns = String::from("COLUMNS\nuint ID\nstring Label\nstring Kind\n");
    let mut layout = String::from("LAYOUT AABBCCDD\n$id$ID<u32>\nLabel\nKind\n");
    for i in 3..COLS {
        columns.push_str(&format!("uint V{i}\n"));
        layout.push_str(&format!("V{i}<u32>\n"));
    }
    let start = 112 + 4 * COLS;
    let mut bytes = vec![0; start];
    bytes[..4].copy_from_slice(b"WDC4");
    for (at, val) in [
        (4, rows),
        (8, COLS),
        (24, LAYOUT),
        (28, 1),
        (32, rows),
        (40, 1),
        (44, COLS),
        (68, 1),
        (80, start),
        (84, rows),
        (104, rows),
    ] {
        put(&mut bytes, at, val);
    }
    let mut offsets = Vec::with_capacity(rows * 6);
    for id in 1..=rows as u32 {
        let pos = bytes.len();
        bytes.extend(id.to_le_bytes());
        bytes.extend(format!("Spell {id}\0kind-{}\0", id % 17).bytes());
        for c in 3..COLS as u32 {
            bytes.extend((id * COLS as u32 + c).to_le_bytes());
        }
        offsets.extend((pos as u32).to_le_bytes());
        offsets.extend(((bytes.len() - pos) as u16).to_le_bytes());
    }
    let end = bytes.len();
    put(&mut bytes, 92, end);
    bytes.extend(offsets);
    bytes.extend((1..=rows as u32).flat_map(u32::to_le_bytes));
    let engine = engine(bind(bytes, &(columns + &layout))?)?;
    // ScanExec drives Table::batches, including its normal Arrow batch boundaries.
    let query = sql::Query {
        text: "SELECT * FROM static.Bench".into(),
        ..Default::default()
    };
    suite.measure(
        name,
        "cells",
        || Ok(rt.block_on(engine.query(&query))?),
        |out| {
            let mut digest = Digest::new();
            let mut seen = 0;
            for batch in &out.batches {
                assert_eq!(batch.num_columns(), COLS);
                let ids = col::<UInt64Array>(batch, 0);
                let labels = col::<StringArray>(batch, 1);
                let kinds = col::<StringArray>(batch, 2);
                let numbers: Vec<_> = (3..COLS).map(|i| col::<UInt64Array>(batch, i)).collect();
                for row in 0..batch.num_rows() {
                    seen += 1;
                    let id = ids.value(row);
                    assert_eq!(id, seen as u64);
                    digest.update(&id.to_le_bytes());
                    assert_eq!(labels.value(row), format!("Spell {id}"));
                    assert_eq!(kinds.value(row), format!("kind-{}", id % 17));
                    for s in [labels.value(row), kinds.value(row)] {
                        digest.update(&(s.len() as u64).to_le_bytes());
                        digest.update(s.as_bytes());
                    }
                    for (i, col) in numbers.iter().enumerate() {
                        let value = col.value(row);
                        assert_eq!(value, id * COLS as u64 + (3 + i) as u64);
                        digest.update(&value.to_le_bytes());
                    }
                }
            }
            assert_eq!(seen, rows);
            Ok((seen * COLS, digest))
        },
    )
}

fn bench_hotfix(suite: &mut Suite, name: &str, entries: usize, tables: usize) -> Result<()> {
    let mut raw = vec![0; 44];
    raw[..4].copy_from_slice(b"XFTH");
    put(&mut raw, 4, 7);
    put(&mut raw, 8, 12345);
    let mut expected = vec![std::collections::BTreeMap::new(); tables];
    for i in 0..entries {
        let table = i % tables;
        let ordinal = i / tables;
        let id = (ordinal / 3 + 1) as u32;
        // Two equal pushes followed by a superseding push or a tombstone.
        let push = ordinal / 3 * 2 + usize::from(ordinal % 3 == 2);
        let removed = ordinal % 9 == 8;
        let mut header = [0u8; 24];
        header[..4].copy_from_slice(b"XFTH");
        put(&mut header, 4, push);
        put(&mut header, 8, table + 1);
        put(&mut header, 12, id as usize);
        put(&mut header, 16, if removed { 0 } else { 8 });
        header[20] = if removed { 2 } else { 1 };
        raw.extend(header);
        if !removed {
            raw.extend(id.to_le_bytes());
            raw.extend((i as u32).to_le_bytes());
        }
        expected[table].insert(u64::from(id), (!removed).then_some(i));
    }
    let cache = hotfix::parse_dbcache(raw.into())?;
    let def = dbd::parse(PAIR)?.variants.remove(0).definition;
    assert_eq!(cache.entries.len(), entries);
    suite.measure(
        name,
        "xfth_entries",
        || {
            (1..=tables as u32)
                .map(|hash| Ok(cache.overlay(hash, &def)?))
                .collect::<Result<Vec<_>>>()
        },
        |overlays| {
            let mut digest = Digest::new();
            for (i, overlay) in overlays.iter().enumerate() {
                assert!(overlay.ids().eq(expected[i].keys().copied()));
                for id in overlay.ids() {
                    let patch = overlay.get(id).unwrap();
                    assert_eq!(
                        patch.map(|p| p["Value"].as_u64().unwrap() as usize),
                        expected[i][&id]
                    );
                    if let Some(row) = patch {
                        assert_eq!(row["ID"], id);
                    }
                    serde_json::to_writer(&mut digest, &(i, id, patch))?;
                }
            }
            Ok((cache.entries.len(), digest))
        },
    )
}

fn lua_workload(suite: &mut Suite, small: bool) -> Result<()> {
    let name = if small {
        "wow_lua_flow_callbacks/small"
    } else {
        "wow_lua_flow_callbacks"
    };
    if !suite.selected(name) {
        return Ok(());
    }
    let (regs, statements, fields, callbacks) = if small {
        (4, 50, 64, 2)
    } else {
        (64, 800, 1024, 16)
    };
    let mut lua = String::from(
        "local frame = CreateFrame('Button', nil, UIParent, 'SecureActionButtonTemplate')\nlocal shared = {\n",
    );
    for i in 0..fields {
        lua.push_str(&format!("field{i} = {i},\n"));
    }
    lua.push_str("}\nlocal function Initialize()\nlocal state = 0\n");
    for i in 0..statements {
        if i < regs {
            lua.push_str(&format!(
                "C_Timer.After(1, function() frame:RegisterEvent('BENCH_EVENT_{i}'); frame:SetAttribute('type', 'spell') end)\n"
            ));
        } else {
            lua.push_str(&format!("state = state + {}\n", i % 11));
        }
    }
    lua.push_str("end\nInitialize()\n");
    for i in 0..callbacks {
        lua.push_str(&format!("C_Timer.After(1, function() shared.field{i} = shared.field{}; frame:SetAttribute('unit', 'target') end)\n",fields-1-i));
    }
    let units = [LuaUnit::file("Bench.lua".into(), lua.into_bytes())];
    suite.measure(
        name,
        "deferred_callbacks",
        || Ok(flow::analyze_flow(&units, &[])),
        |report| {
            assert!(!report.limited, "flow budget exhausted");
            let confirmed = report
                .findings
                .iter()
                .filter(|f| f.kind == flow::FindingKind::Combat)
                .count();
            assert_eq!(
                confirmed,
                regs + callbacks,
                "every callback body must execute"
            );
            Ok((confirmed, Digest::json(report)?))
        },
    )
}

const A: &str = "18c6d677b605b312f3d813d498404631fb941977";
const B: &str = "297d7aaaa736f346b3e036f38ee088eaf7f8c07f";

fn synthetic_snapshot(pin: &str) -> Result<Snapshot> {
    let mut files = Vec::new();
    for i in 0..4032 {
        let method = if pin == B && i < 12 {
            "Refresh"
        } else {
            "Update"
        };
        files.push((format!("Interface/AddOns/Bench/View{i}.lua"),
                    format!("View{i}Mixin = {{}}\nfunction View{i}Mixin:{method}() AuraUtil.FindAuraByName('player') end").into_bytes()));
    }
    files.push(("Interface/AddOns/Bench/AuraUtil.lua".into(),b"AuraUtil = {}\nfunction AuraUtil.FindAuraByName(unit) return C_UnitAuras.GetAuraDataByIndex(unit, 1) end".to_vec()));
    let meta = format!(
        r#"APIDocumentation:AddDocumentationTable({{Name="UnitAuras", Type="System", Namespace="C_UnitAuras", Functions={{{{Name="GetAuraDataByIndex",Type="Function"}}}}}})
APIDocumentation:AddDocumentationTable({{Name="Roleset",Type="System",Namespace="C_Roleset",Functions={{{{Name="ApplyRolesetFilters",Type="Function",SecretReturns={}}}}}}})"#,
        pin == B
    );
    files.push((
        "Interface/AddOns/Blizzard_APIDocumentationGenerated/BenchDocumentation.lua".into(),
        meta.into_bytes(),
    ));
    Ok(Snapshot::build(&format!("synthetic-v1-{pin}"), files)?)
}

fn snapshot(cache: &Path, store: Option<&GitStore>, pin: &str) -> Result<SnapshotFile> {
    let identity = if store.is_some() {
        pin.to_owned()
    } else {
        format!("synthetic-v1-{pin}")
    };
    let path = cache.join(format!("snapshot-{identity}.lychee"));
    if let Ok(index) = SnapshotFile::open(&path)
        && index.commit() == identity
    {
        return Ok(index);
    }
    eprintln!("Building {} outside timer", path.display());
    let snap = if let Some(store) = store {
        let tree = store.read(&GitSelection::Commit(pin.into()))?;
        assert_eq!(tree.commit, pin);
        Snapshot::from_tree(tree)?
    } else {
        synthetic_snapshot(pin)?
    };
    snap.publish(&path)?;
    let index = SnapshotFile::open(&path)?;
    assert_eq!(index.commit(), identity);
    Ok(index)
}

fn source_workloads(suite: &mut Suite, root: &Path, cache: &Path) -> Result<()> {
    let workloads = [
        "source_diff_narrow",
        "source_diff_full",
        "source_validate_addon",
        "source_query_warm",
    ];
    if !workloads
        .iter()
        .any(|n| suite.selected(&format!("{n}/synthetic-v1")))
    {
        return Ok(());
    }
    let mirror = lychee_core::lycheedev_cache_root()?.join("mirrors/wow-ui-source.git");
    let store = mirror.is_dir().then(|| GitStore::new(mirror));
    if store.is_none() {
        eprintln!("Source mirror absent: using synthetic-v1 source snapshots");
    }
    let suffix = if store.is_some() { "" } else { "/synthetic-v1" };
    let workloads = workloads.map(|n| format!("{n}{suffix}"));
    let needs_b = workloads[..2].iter().any(|n| suite.selected(n));
    let a = snapshot(cache, store.as_ref(), A)?;
    if needs_b {
        let b = snapshot(cache, store.as_ref(), B)?;
        for (name, narrow) in [(&workloads[0], true), (&workloads[1], false)] {
            if !suite.selected(name) {
                continue;
            }
            let options = ops::DiffOptions {
                topic: narrow.then(|| "api".into()),
                filter: narrow.then(|| "Roleset".into()),
                ..Default::default()
            };
            suite.measure(
                name,
                "source_files",
                || Ok(ops::diff_with(&a, &b, &options)?),
                |diff| {
                    assert_eq!(diff.before, a.commit());
                    assert_eq!(diff.after, b.commit());
                    assert!(
                        !diff.changes.truncated,
                        "diff did not return the full change set"
                    );
                    assert!(
                        diff.changes
                            .items
                            .iter()
                            .any(|change| change.name.contains("ApplyRolesetFilters"))
                    );
                    if narrow {
                        assert!(
                            diff.changes
                                .items
                                .iter()
                                .all(|c| c.name.contains("Roleset"))
                        );
                    }
                    Ok((diff.before_coverage.files, Digest::json(diff)?))
                },
            )?;
        }
    }
    if suite.selected(&workloads[2]) {
        let addon = read_addon(&root.join("addon"))?;
        let channel = lychee_core::resolve_channel("retail")?;
        let target = ops::ValidateTarget {
            product: channel.source_family(),
            interface: None,
            manifest: None,
        };
        let detail = ops::ValidateDetail::default();
        let expected_lua = addon.files.keys().filter(|f| f.ends_with(".lua")).count();
        assert_eq!(expected_lua, 50, "checked-in addon fixture changed");
        suite.measure(
            &workloads[2],
            "lua_files",
            || {
                Ok(ops::validate_with_interfaces(
                    &addon,
                    &a,
                    &target,
                    &detail,
                    channel.interfaces,
                )?)
            },
            |validation| {
                assert_eq!(validation.commit, a.commit());
                assert!(validation.analysis.is_none() && validation.flow.is_none());
                assert!(
                    validation.issues.is_empty(),
                    "compatibility issues: {:?}",
                    validation.issues
                );
                assert!(
                    validation.diagnostics.iter().all(|d| d.severity != Some(1)),
                    "blocking addon diagnostics"
                );
                let files = validation
                    .closure
                    .files
                    .iter()
                    .filter(|p| p.ends_with(".lua"))
                    .count();
                assert_eq!(files, expected_lua);
                Ok((files, Digest::json(validation)?))
            },
        )?;
    }
    if suite.selected(&workloads[3]) {
        let queries = [
            "C_UnitAuras.GetAuraDataByIndex",
            "C_UnitAuras.GetAura",
            "AuraDataByIndex",
        ]
        .map(|text| ops::Query {
            text: text.into(),
            limit: Some(20),
            ..Default::default()
        });
        let refs = [
            (ops::Direction::Outgoing, "AuraUtil.FindAuraByName"),
            (ops::Direction::Both, "C_UnitAuras.GetAuraDataByIndex"),
        ]
        .map(|(direction, name)| ops::RefQuery {
            name: name.into(),
            direction,
            limit: Some(20),
            ..Default::default()
        });
        let contexts =
            ["C_UnitAuras", "C_UnitAuras.GetAuraDataByIndex"].map(|name| ops::ContextQuery {
                name: name.into(),
                examples: Some(4),
                ..Default::default()
            });
        suite.measure(
            &workloads[3],
            "requests",
            || {
                let query = queries
                    .iter()
                    .map(|q| ops::query(&a, q))
                    .collect::<io::Result<Vec<_>>>()?;
                let refs = refs
                    .iter()
                    .map(|q| ops::refs(&a, q))
                    .collect::<io::Result<Vec<_>>>()?;
                let ctx = contexts
                    .iter()
                    .map(|q| ops::context(&a, q))
                    .collect::<io::Result<Vec<_>>>()?;
                Ok((query, refs, ctx))
            },
            |out| {
                let (pages, refs, ctx) = out;
                for (page, layer) in pages.iter().zip([
                    ops::MatchLayer::Exact,
                    ops::MatchLayer::Prefix,
                    ops::MatchLayer::Declaration,
                ]) {
                    assert!(
                        page.items.iter().any(|hit| hit.layer == layer),
                        "missing {layer:?} query hit"
                    );
                    assert!(page.items.len() <= 20);
                }
                assert!(
                    refs.iter()
                        .all(|page| !page.items.is_empty() && page.items.len() <= 20)
                );
                assert!(ctx.iter().all(|c| !c.examples.is_empty()
                    || !c.signatures.is_empty()
                    || !c.declarations.is_empty()));
                Ok((pages.len() + refs.len() + ctx.len(), Digest::json(out)?))
            },
        )?;
    }
    Ok(())
}

#[cfg(feature = "emulate")]
fn emulate_and_vm_workloads(suite: &mut Suite) -> Result<()> {
    use lychee_emulate::{EmulateSession, SessionConfig};
    if suite.selected("emulate_session_boot") {
        suite.measure(
            "emulate_session_boot",
            "frames",
            || {
                let mut s = EmulateSession::new(SessionConfig::default(), None, None)?;
                s.eval_addon_lua(
                    "local root = CreateFrame('Frame', 'BenchRoot', UIParent)\n\
                     root:SetSize(400, 300); root:SetPoint('CENTER')\n\
                     for i = 1, 32 do\n\
                       local f = CreateFrame('Button', 'BenchBtn'..i, root)\n\
                       f:SetSize(80, 20); f:SetPoint('TOPLEFT', root, 'TOPLEFT', (i%4)*90, -math.floor(i/4)*24)\n\
                       local fs = f:CreateFontString(nil, 'OVERLAY'); fs:SetText('Item '..i)\n\
                     end",
                )?;
                let scene = s.snapshot_scene();
                let count = s.frames_summary().len();
                let runs: usize = scene.strata_batches.iter().map(|d| d.runs.len() + d.text_runs.len()).sum();
                Ok((count, runs, scene.hit_regions.len()))
            },
            |(count, runs, hits)| {
                assert!(*count >= 33);
                assert!(*runs > 0);
                Ok((*count, Digest::json(&(count, runs, hits))?))
            },
        )?;
    }
    if suite.selected("emulate_layout_scene_emit") {
        let mut s = EmulateSession::new(SessionConfig::default(), None, None)?;
        s.eval_addon_lua(
            "BenchPanel = CreateFrame('Frame', 'BenchPanel', UIParent)\n\
             BenchPanel:SetSize(800, 600); BenchPanel:SetPoint('CENTER')\n\
             BenchItems = {}\n\
             for i = 1, 256 do\n\
               local f = CreateFrame('Frame', nil, BenchPanel)\n\
               f:SetSize(40, 18); f:SetPoint('TOPLEFT', BenchPanel, 'TOPLEFT', (i%16)*48, -math.floor(i/16)*22)\n\
               local t = f:CreateTexture(nil, 'ARTWORK'); t:SetAllPoints(f); t:SetColorTexture(0.2, 0.4, 0.8, 0.9)\n\
               local fs = f:CreateFontString(nil, 'OVERLAY'); fs:SetAllPoints(f); fs:SetText('R'..i)\n\
               BenchItems[i] = f\n\
             end",
        )?;
        let mut toggle = false;
        suite.measure(
            "emulate_layout_scene_emit",
            "draw_runs",
            || {
                toggle = !toggle;
                let w = if toggle { 1920 } else { 2560 };
                let h = if toggle { 1080 } else { 1440 };
                s.set_viewport(w, h);
                let scene = s.snapshot_scene();
                let runs: usize = scene
                    .strata_batches
                    .iter()
                    .map(|d| d.runs.len() + d.text_runs.len())
                    .sum();
                let hits = s.inspect_point(w as f32 / 2.0, h as f32 / 2.0).len();
                Ok((runs, hits))
            },
            |(runs, hits)| {
                assert!(*runs >= 256);
                Ok((*runs, Digest::json(&(runs, hits))?))
            },
        )?;
    }
    if suite.selected("lua_vm_compute_table_gc") {
        let mut s = EmulateSession::new(SessionConfig::default(), None, None)?;
        let script = "\
            local acc = 0\n\
            local t = {}\n\
            for i = 1, 20000 do\n\
              local k = 'k' .. (i % 256)\n\
              local prev = t[k] or 0\n\
              t[k] = prev + (i % 17)\n\
              acc = (acc + t[k] * 3 + i) % 1000000007\n\
            end\n\
            local sum = 0\n\
            for i = 0, 255 do sum = (sum + (t['k'..i] or 0)) % 1000000007 end\n\
            return tostring(acc) .. ':' .. tostring(sum)";
        suite.measure(
            "lua_vm_compute_table_gc",
            "iterations",
            || Ok(s.eval_addon_lua(script)?),
            |out| {
                assert!(out.contains(':'), "unexpected VM output: {out}");
                Ok((20_000, Digest::json(out)?))
            },
        )?;
    }
    Ok(())
}
