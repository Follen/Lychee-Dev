use arrow::array::{Int64Array, UInt64Array};
use bytes::Bytes;
use datafusion_execution::memory_pool::{MemoryConsumer, MemoryPool};
use lychee_data::{Error, db2, dbd, graph, hotfix, sql};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    panic::AssertUnwindSafe,
    sync::Arc,
};

const ACTOR: &str = "COLUMNS\nuint ID\nint<Kind::ID> KindID\nint Flags\n\nLAYOUT AABBCCDD\nBUILD 1.0.0.12345\n$id$ID<u32>\nKindID<u32>\nFlags<32>\n";
const KIND: &str = "COLUMNS\nuint ID\nuint Value\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nValue<u32>\n";

fn put(dest: &mut [u8], at: usize, val: u32) {
    dest[at..at + 4].copy_from_slice(&val.to_le_bytes());
}

fn fixed(rows: &[&[u32]], copies: &[(u32, u32)]) -> Bytes {
    let count = rows[0].len();
    let stride = count * 4;
    let start = 112 + count * 28;
    let mut data = vec![0_u8; start];
    data[..4].copy_from_slice(b"WDC3");
    for (offset, value) in [
        (4, rows.len()),
        (8, count),
        (12, stride),
        (24, 0xAABBCCDD),
        (44, count),
        (56, count * 24),
        (68, 1),
        (80, start),
        (84, rows.len()),
        (108, copies.len()),
    ] {
        put(&mut data, offset, value as u32);
    }
    for i in 0..count {
        let at = 112 + count * 4 + i * 24;
        put(&mut data, at, (i as u32 * 32) | (32 << 16));
    }
    for row in rows {
        data.extend(row.iter().flat_map(|value| value.to_le_bytes()));
    }
    for &(target, source) in copies {
        data.extend(target.to_le_bytes());
        data.extend(source.to_le_bytes());
    }
    Bytes::from(data)
}

fn bind(bytes: Bytes, dbd: &str) -> db2::Table {
    let table = db2::parse(bytes).unwrap();
    let doc = dbd::parse(dbd).unwrap();
    let def = doc
        .select(Some(table.metadata().layout_hash), None)
        .unwrap();
    table.bind(def.clone()).unwrap()
}

fn catalog() -> Arc<graph::Catalog> {
    let mut catalog = graph::Catalog::default();
    let mut actor = bind(
        fixed(&[&[1, 5, 3], &[2, 6, 1], &[3, 5, 4], &[4, 5, 7]], &[(9, 2)]),
        ACTOR,
    );
    let mut overlay = hotfix::Overlay::default();
    overlay.apply(
        9,
        hotfix::Patch::Valid(json!({"KindID":5,"Flags":11}).as_object().unwrap().clone()),
    );
    overlay.apply(9, hotfix::Patch::NotPublic);
    actor.set_overlay(overlay);
    catalog.insert("Actor", actor).unwrap();
    catalog
        .insert("Kind", bind(fixed(&[&[5, 50], &[6, 60]], &[]), KIND))
        .unwrap();
    Arc::new(catalog)
}

#[test]
fn graph_direction_copy_target_and_jsonl_end() {
    let catalog = catalog();
    let expanded = catalog
        .expand_entity("Actor", &graph::EntityQuery::Id(9), 2, true)
        .unwrap();
    let actor = &expanded.entities[0];
    assert_eq!(actor.fields["ID"], 9);
    assert_eq!(actor.fields["Flags"], 11);
    let kind = &actor.links[0].entities[0];
    assert_eq!(kind.fields["Value"], 50);
    assert_eq!(kind.available_hops[0].direction, graph::Direction::Incoming);
    assert!(kind.links[0].entities.iter().any(|node| node.id == 9));
    let actor = catalog.table("actor").unwrap();
    assert_eq!(actor.row(9, false).unwrap().unwrap()["Flags"], 1);
    assert_eq!(actor.row(2, true).unwrap().unwrap()["Flags"], 1);
    let mut output = Vec::new();
    actor
        .write_jsonl(
            &mut output,
            &db2::Scan {
                projection: Some(vec![2]),
                limit: Some(1),
                ..Default::default()
            },
            true,
        )
        .unwrap();
    let frames: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        frames
            .iter()
            .map(|f| f["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["begin", "record", "end"]
    );
    assert_eq!(frames[1]["result"], json!({"Flags":3}));
    assert_eq!(frames[2]["envelope"]["exit_code"], 0);
    assert_eq!(frames[2]["envelope"]["data"]["truncated"], true);
}

#[test]
fn projection_never_reads_unselected_corrupt_column() {
    let mut bytes = fixed(&[&[1, 5, 3], &[2, 6, 1]], &[]).to_vec();
    let offset = 112 + 3 * 4 + 2 * 24;
    put(&mut bytes, offset, 65_535 | (32 << 16));
    let actor = bind(bytes.into(), ACTOR);
    assert!(actor.scan(&db2::Scan::default(), false).is_err());
    let (batch, stats) = actor
        .scan(
            &db2::Scan {
                ids: Some(vec![2]),
                projection: Some(vec![1]),
                limit: Some(1),
            },
            false,
        )
        .unwrap();
    let values = batch
        .column(0)
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap();
    assert_eq!(values.value(0), 6);
    assert_eq!((stats.rows, stats.cells), (1, 1));
}

#[tokio::test]
async fn pushdown_params_joins_udf_and_csv() {
    let engine = sql::Engine::new(catalog());
    let out = engine
        .query(&sql::Query {
            text: "SELECT Flags FROM static.Actor WHERE ID IN (2, $target, 4) LIMIT 1".into(),
            parameters: BTreeMap::from([("target".into(), json!(3))]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.scans.len(), 1, "{:?}", out.scans);
    assert_eq!(out.scans[0].scan.projection, Some(vec![2]));
    assert_eq!(out.scans[0].scan.ids, Some(vec![2, 3, 4]));
    assert_eq!(out.scans[0].scan.limit, Some(1));
    assert_eq!((out.scans[0].rows, out.scans[0].cells), (1, 1));
    let values = out.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(values.value(0), 1);

    let out = engine.query(&sql::Query {
        text: "SELECT a.ID, k.Value FROM effective.Actor AS a JOIN static.Kind AS k ON a.KindID = k.ID WHERE a.ID = 9 AND has_flag(a.Flags, 3)".into(),
        ..Default::default()
    }).await.unwrap();
    let rows = out
        .batches
        .iter()
        .map(|batch| batch.num_rows())
        .sum::<usize>();
    assert_eq!(rows, 1);
    let temp = tempfile::tempdir().unwrap();
    let file = out.export_csv(&temp.path().join("join.csv"), &[]).unwrap();
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "id,value\r\n9,50\r\n"
    );
    assert!(
        out.export_csv(&temp.path().join("blocked.csv"), &[temp.path().to_owned()])
            .is_err()
    );
}

#[tokio::test]
async fn read_only_and_fuzzy_hints() {
    let engine = sql::Engine::new(catalog());
    let run = |text: &str| {
        let text = text.to_owned();
        let engine = &engine;
        async move {
            engine
                .query(&sql::Query {
                    text,
                    ..Default::default()
                })
                .await
        }
    };
    for statement in [
        "CREATE TABLE t (x int)",
        "INSERT INTO Actor VALUES (1,2,3)",
        "COPY Actor TO 'test.csv'",
        "DROP TABLE Actor",
        "EXPLAIN DROP TABLE Actor",
        "SELECT * INTO t FROM Actor",
    ] {
        assert!(
            matches!(run(statement).await, Err(Error::Unsupported(_))),
            "{statement}"
        );
    }
    assert!(run("SELECT 1; SELECT 2").await.is_err());
    for query in [
        "SELECT * FROM read_parquet('file:///game/a.parquet')",
        "SELECT * FROM 's3://vault/data'",
    ] {
        assert!(run(query).await.is_err(), "{query}");
    }
    let explanation = run("EXPLAIN SELECT ID FROM Actor WHERE ID=2")
        .await
        .unwrap();
    assert_eq!(explanation.batches[0].num_rows(), 2);
    assert!(explanation.scans.is_empty());
    for (statement, expected) in [
        ("SELECT * FROM static.Actro", "actor"),
        ("SELECT Flgs FROM Actor", "flags"),
    ] {
        let err = run(statement).await.unwrap_err();
        let Error::Sql { hints, .. } = err else {
            panic!("unexpected error {err:?}");
        };
        assert_eq!(
            hints.first().map(String::as_str),
            Some(expected),
            "{statement}"
        );
    }
}

#[test]
fn strict_pool_rejects_both_growth_paths() {
    let pool: Arc<dyn MemoryPool> = Arc::new(sql::StrictMemoryPool::new(17));
    let reserve = MemoryConsumer::new("probe").register(&pool);
    reserve.try_grow(17).unwrap();
    assert!(reserve.try_grow(1).is_err());
    assert!(std::panic::catch_unwind(AssertUnwindSafe(|| pool.grow(&reserve, 1))).is_err());
    assert_eq!(pool.reserved(), 17);
    assert_eq!(reserve.size(), 17);
    drop(reserve);
    assert_eq!(pool.reserved(), 0);
}

#[test]
fn slow_csv_counts_live_scan_batches_against_one_memory_cap() {
    // A marker on the only blocking worker runs after the scan producer finishes.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(check_csv_scan_budget());
}

async fn check_csv_scan_budget() {
    use std::{io::Write, sync::mpsc};

    struct HoldFirstRow;

    impl Write for HoldFirstRow {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes == b"1" {
                let (finished, wait) = mpsc::channel();
                tokio::task::spawn_blocking(move || finished.send(()));
                wait.recv().map_err(std::io::Error::other)?;
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let records: Vec<_> = (1..=4096).map(|id| [id, 0]).collect();
    let rows: Vec<_> = records.iter().map(|record| record.as_slice()).collect();
    let mut catalog = graph::Catalog::default();
    catalog
        .insert("Kind", bind(fixed(&rows, &[]), KIND))
        .unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    let query = sql::Query {
        text: "SELECT ID FROM Kind".into(),
        memory_bytes: 9_000,
        ..Default::default()
    };
    // If the cap regresses, the second of two batches can still fit in the channel
    // while the writer holds the first, so the marker does not deadlock.
    let two_batches = sql::Query {
        text: "SELECT ID FROM Kind LIMIT 2048".into(),
        ..query.clone()
    };
    let result = engine
        .stream(&two_batches, sql::StreamFormat::Csv, HoldFirstRow)
        .await;
    assert!(matches!(result, Err(Error::Limit(_))), "{result:?}");

    let single_batch = sql::Query {
        text: "SELECT ID FROM Kind LIMIT 1024".into(),
        ..query.clone()
    };
    let mut output = Vec::new();
    let summary = engine
        .stream(&single_batch, sql::StreamFormat::Csv, &mut output)
        .await
        .unwrap();
    assert_eq!(summary.rows, 1024);
    assert!(output.starts_with(b"id\r\n1\r\n"));

    // The writer can stream all four batches with space for only three at once.
    let streaming_budget = sql::Query {
        memory_bytes: 27_000,
        ..query
    };
    let mut output = Vec::new();
    let summary = engine
        .stream(&streaming_budget, sql::StreamFormat::Csv, &mut output)
        .await
        .unwrap();
    assert_eq!(summary.rows, 4096);
    assert!(output.ends_with(b"4096\r\n"));
}

#[tokio::test]
async fn datafusion_memory_exhaustion_is_a_limit_error() {
    let engine = sql::Engine::new(catalog());
    let result = engine
        .query(&sql::Query {
            text: "SELECT 1 AS id".into(),
            memory_bytes: 1,
            ..Default::default()
        })
        .await;
    assert!(matches!(result, Err(Error::Limit(_))), "{result:?}");
}

#[test]
fn incoming_hop_resolves_the_referenced_column_case() {
    let mut catalog = graph::Catalog::default();
    catalog
        .insert(
            "Actor",
            bind(
                fixed(&[&[1, 5, 3], &[2, 6, 1]], &[]),
                &ACTOR.replace("Kind::ID", "Kind::id"),
            ),
        )
        .unwrap();
    catalog
        .insert("Kind", bind(fixed(&[&[5, 50]], &[]), KIND))
        .unwrap();
    let expansion = catalog
        .expand_entity("Kind", &graph::EntityQuery::Id(5), 1, false)
        .unwrap();
    assert_eq!(expansion.available_hops.len(), 1);
    let links = &expansion.entities[0].links;
    assert_eq!(links.len(), 1, "missing incoming link for Kind::id");
    assert_eq!(links[0].hop, expansion.available_hops[0]);
    assert_eq!(links[0].entities.len(), 1);
    assert_eq!(links[0].entities[0].id, 1);
}

fn cache_fixture(version: u32, layout: u32, patches: &[(u32, u8, u32)]) -> Bytes {
    let mut raw = vec![0; 44];
    raw[..4].copy_from_slice(b"XFTH");
    put(&mut raw, 4, version);
    put(&mut raw, 8, 12345);
    for (push, &(id, status, value)) in patches.iter().enumerate() {
        let width = 24 + (layout as usize - 7) * 4;
        let table = width - 16;
        let mut record = vec![0; width];
        record[..4].copy_from_slice(b"XFTH");
        put(&mut record, if layout == 9 { 8 } else { 4 }, push as u32);
        put(&mut record, table, 17);
        put(&mut record, table + 4, id);
        put(&mut record, table + 8, if status == 1 { 8 } else { 0 });
        record[table + 12] = status;
        raw.extend(record);
        if status == 1 {
            raw.extend(id.to_le_bytes());
            raw.extend(value.to_le_bytes());
        }
    }
    Bytes::from(raw)
}

#[test]
fn modern_hotfix_zero_and_three_tombstone_base_rows() {
    let definition = dbd::parse(KIND).unwrap();
    let schema = definition.select(Some(0xAABBCCDD), None).unwrap();
    let capture = hotfix::parse_dbcache(cache_fixture(9, 9, &[(5, 0, 0), (6, 3, 0)])).unwrap();
    let overlay = capture.overlay(17, schema).unwrap();
    for id in [5, 6] {
        assert_eq!(overlay.get(id), Some(None), "missing tombstone for {id}");
    }
}

#[test]
fn modern_hotfix_rejects_unknown_effective_status() {
    let definition = dbd::parse(KIND).unwrap();
    let schema = definition.select(Some(0xAABBCCDD), None).unwrap();
    let capture = hotfix::parse_dbcache(cache_fixture(9, 9, &[(5, 5, 0)])).unwrap();
    let result = capture.overlay(17, schema);
    assert!(
        matches!(result, Err(Error::Invalid("XFTH status"))),
        "{result:?}"
    );
}

#[test]
fn cached_key_tables_preserve_valid_negative_push_through_removal() {
    let definition = dbd::parse(KIND).unwrap();
    let schema = definition.select(Some(0xAABBCCDD), None).unwrap();
    let mut capture = hotfix::parse_dbcache(cache_fixture(9, 9, &[(5, 1, 42), (5, 2, 0)])).unwrap();
    capture.entries[0].push = -1;
    capture.entries[1].push = 0;
    for table_hash in [3744420815, 35137211, 17] {
        for entry in &mut capture.entries {
            entry.table_hash = table_hash;
        }
        let overlay = capture.overlay(table_hash, schema).unwrap();
        if table_hash == 17 {
            assert_eq!(overlay.get(5), Some(None));
        } else {
            assert_eq!(
                overlay.get(5).flatten().map(|row| &row["Value"]),
                Some(&json!(42))
            );
        }
    }
}

proptest! {
    #[test]
    fn modern_hotfix_merge_matches_map_oracle(
        base in prop::collection::btree_map(0_u32..24, any::<u32>(), 0..24),
        patches in prop::collection::vec((0_u32..24, prop_oneof![Just(1_u8),Just(2),Just(4)], any::<u32>()),0..100),
        (version, layout) in prop_oneof![Just((7,7)), Just((8,7)), Just((8,8)), Just((9,9))]
    ) {
        let dbd = dbd::parse(KIND).unwrap();
        let schema = dbd.select(Some(0xAABBCCDD),None).unwrap();
        let capture = match hotfix::parse_dbcache(cache_fixture(version, layout, &patches)) {
            Ok(capture) => capture,
            Err(Error::Invalid("ambiguous XFTH v8 layout")) if version == 8 => {
                prop_assume!(false);
                unreachable!()
            }
            Err(error) => panic!("unexpected hotfix parse error: {error}"),
        };
        let overlay = capture.overlay(17,schema).unwrap();
        let base_fields: Vec<_> = base.iter().map(|(&id,&v)| (u64::from(id),
            json!({"ID":id,"Value":v}).as_object().unwrap().clone())).collect();
        let actual: Vec<_> = overlay.merge(base_fields.iter().map(|(id, row)| (*id,row)))
            .map(|(id,row)| (id,row["Value"].as_u64().unwrap() as u32)).collect();
        let mut expected: HashMap<_,_> = base.into_iter().map(|(id,v)| (u64::from(id),v)).collect();
        for (id,status,value) in patches {
            match status { 1 => { expected.insert(u64::from(id),value); },
                2 => { expected.remove(&u64::from(id)); }, _ => {} }
        }
        let mut expected: Vec<_> = expected.into_iter().collect();
        expected.sort_unstable_by_key(|row| row.0);
        prop_assert!(actual.windows(2).all(|pair| pair[0].0 < pair[1].0));
        prop_assert_eq!(actual,expected);
    }
}

#[test]
fn wdc_compression_unsigned_signed_common_palette_and_copy() {
    const DEFINITION: &str = "COLUMNS\nuint ID\nint Signed\nint Packed\nuint Palette\nuint Pair\nuint Common\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nSigned<32>\nPacked<32>\nPalette<u32>\nPair<u32>[2]\nCommon<u32>\n";
    let mut bytes = fixed(&[&[1, 0b111, 0b111, 1, 0, 0]], &[(20, 1), (21, 1)]).to_vec();
    let start = 112 + 6 * 28;
    let storage = 112 + 6 * 4;
    for (column, width, codec, extra, a, b, c) in [
        (1, 3, 5, 0, 0, 3, 0),
        (2, 3, 1, 0, 0, 3, 0),
        (3, 1, 3, 8, 0, 1, 0),
        (4, 1, 4, 16, 0, 1, 2),
        (5, 0, 2, 16, 99, 0, 0),
    ] {
        let at = storage + column * 24;
        put(&mut bytes, at, (column as u32 * 32) | (width << 16));
        for (i, value) in [extra, codec, a, b, c].iter().enumerate() {
            put(&mut bytes, at + 4 + i * 4, *value);
        }
    }
    let extra: Vec<_> = [7_u32, 8, 101, 102, 201, 202, 1, 77, 20, 66]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    put(&mut bytes, 80, (start + extra.len()) as u32);
    put(&mut bytes, 64, 24);
    put(&mut bytes, 60, 16);
    bytes.splice(start..start, extra);
    let table = bind(bytes.into(), DEFINITION);
    let expect = json!({"ID":20,"Signed":-1,"Packed":7,"Palette":8,"Pair":[101,102],"Common":66});
    assert_eq!(
        Value::Object(table.row(20, false).unwrap().unwrap()),
        expect
    );
    let (arrow, stats) = table
        .scan(
            &db2::Scan {
                projection: Some(vec![4, 5]),
                ..Default::default()
            },
            false,
        )
        .unwrap();
    assert_eq!(stats.rows, 3);
    let item = arrow
        .column(0)
        .as_any()
        .downcast_ref::<arrow::array::ListArray>()
        .unwrap()
        .value(1);
    assert_eq!(
        item.as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .values(),
        &[101, 102]
    );
    assert_eq!(
        arrow
            .column(1)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .values(),
        &[77, 66, 99]
    );
}

#[test]
fn wdc_sparse_relation_strings_and_version_five_gap() {
    const DEF: &str = "COLUMNS\nuint ID\nlocstring Label\nint Value\nint<Kind::ID> Parent\n\nLAYOUT AABBCCDD\n$noninline,id$ID<u32>\nLabel\nValue<16>\n$noninline,relation$Parent<u32>\n";
    let mut bytes = vec![0; 112 + 8];
    bytes[..4].copy_from_slice(b"WDC4");
    let start = bytes.len();
    for (offset, value) in [
        (4, 1),
        (8, 2),
        (12, 0),
        (24, 0xAABBCCDD),
        (40, 3),
        (44, 2),
        (68, 1),
        (80, start as u32),
        (84, 1),
        (92, (start + 8) as u32),
        (100, 20),
        (104, 1),
    ] {
        put(&mut bytes, offset, value);
    }
    bytes.extend(b"Apple\0");
    bytes.extend((-12_i16).to_le_bytes());
    bytes.extend((start as u32).to_le_bytes());
    bytes.extend(8_u16.to_le_bytes());
    for word in [45_u32, 1, 19, 19, 19, 45] {
        bytes.extend(word.to_le_bytes());
    }
    let table = bind(bytes.into(), DEF);
    assert_eq!(
        Value::Object(table.row(45, false).unwrap().unwrap()),
        json!({"ID":45,"Label":"Apple","Value":-12,"Parent":19})
    );

    let mut bytes = fixed(&[&[1, 4]], &[]).to_vec();
    let mut gap = vec![0; 132];
    gap[0] = 5;
    bytes[..4].copy_from_slice(b"WDC5");
    bytes.splice(4..4, gap);
    let start = 112 + 2 * 28 + 132 + 8;
    put(&mut bytes, 80 + 132, start as u32);
    bytes[72 + 132..80 + 132].copy_from_slice(&0x1020_3040_5060_7080_u64.to_le_bytes());
    bytes.splice(
        start - 8..start - 8,
        [1_u32, 1].into_iter().flat_map(u32::to_le_bytes),
    );
    let missing = lychee_data::blte::Gap {
        bytes: start..start + 8,
        key: 0x1020_3040_5060_7080,
    };
    let result = db2::parse_available(bytes.into(), &[missing]).unwrap();
    assert_eq!(result.metadata().gaps[0].ids, [1]);
    let def = dbd::parse(KIND).unwrap().variants.remove(0).definition;
    let table = result.bind(def).unwrap();
    assert!(table.row(1, false).unwrap().is_none());
}

#[tokio::test]
async fn cte_join_group_by_and_empty_count() {
    let engine = sql::Engine::new(catalog());
    let result=engine.query(&sql::Query {
        text: "WITH chosen AS (SELECT * FROM Actor WHERE ID IN (1,3,4)) SELECT k.ID, COUNT(*) AS n FROM chosen c JOIN Kind k ON c.KindID=k.ID GROUP BY k.ID".into(),
        ..Default::default()
    }).await.unwrap();
    assert_eq!(
        result.batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap()
            .value(0),
        5
    );
    assert_eq!(
        result.batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        3
    );
    let result = engine
        .query(&sql::Query {
            text: "SELECT COUNT(*) FROM Actor WHERE ID=114514".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        result.batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        0
    );
}

#[tokio::test]
async fn streams_export_typed_rows_and_fail_before_an_end_on_budget_errors() {
    let engine = sql::Engine::new(catalog());
    let mut bytes = Vec::new();
    let query = sql::Query {
        text: "SELECT ID, Flags FROM Actor WHERE ID = 1".into(),
        ..Default::default()
    };
    let summary = engine
        .stream(&query, sql::StreamFormat::Jsonl, &mut bytes)
        .await
        .unwrap();
    assert_eq!(summary.rows, 1);
    let lines: Vec<Value> = bytes
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines[0]["type"], "begin");
    assert_eq!(lines[1]["result"], json!({"id":1,"flags":3}));
    assert_eq!(lines[2]["envelope"]["exit_code"], 0);
    bytes.clear();
    engine
        .stream(&query, sql::StreamFormat::Csv, &mut bytes)
        .await
        .unwrap();
    assert_eq!(bytes, b"id,flags\r\n1,3\r\n");
    bytes.clear();
    let query = sql::Query {
        max_rows: 0,
        ..query
    };
    assert!(matches!(
        engine
            .stream(&query, sql::StreamFormat::Jsonl, &mut bytes)
            .await,
        Err(Error::Limit("SQL result rows"))
    ));
    assert_eq!(
        bytes
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty())
            .count(),
        1
    );
    let query = sql::Query {
        max_rows: 100,
        memory_bytes: 1,
        ..query
    };
    assert!(engine.query(&query).await.is_err());
}

#[test]
fn provider_adapters_preserve_high_integers_and_prior_updates() {
    let def = dbd::parse(KIND).unwrap().variants.remove(0).definition;
    let raw = br#"{"props":{"hotfixes":{"data":[
      {"id":2,"push_id":2,"record_id":5,"status":"4","table_name":"Kind"},
      {"id":1,"push_id":"1","record_id":5,"status":1,"table_name":"Kind","data":[5,18446744073709551615]},
      {"id":3,"push_id":"3","record_id":6,"status":1,"table_name":"Kind","data":"[6,42]"}
    ]}}}"#;
    let patches = hotfix::wago_json(raw, "kind", &def).unwrap();
    assert_eq!(
        patches.get(5).unwrap().unwrap()["Value"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(patches.get(6).unwrap().unwrap()["Value"], 42);
    let cache = hotfix::raidbots_cache(cache_fixture(9, 9, &[(5, 1, 800)]), 12345).unwrap();
    let encoded = serde_json::to_vec(&cache).unwrap();
    let decoded: hotfix::Cache = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(cache.entries[0].payload, decoded.entries[0].payload);
    let patches = decoded.overlay(17, &def).unwrap();
    assert_eq!(patches.get(5).unwrap().unwrap()["Value"], 800);
}

#[tokio::test]
async fn meta_and_explain_keep_lazy_sources_unopened() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let opened = Arc::new(AtomicUsize::new(0));
    let mut catalog = graph::Catalog::default();
    let definition = dbd::parse(KIND).unwrap().variants.remove(0).definition;
    let counter = Arc::clone(&opened);
    catalog
        .register("Kind", definition, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(bind(fixed(&[&[1, 2]], &[]), KIND))
        })
        .unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    for text in [
        "SELECT table_name FROM meta.tables",
        "EXPLAIN SELECT id FROM static.Kind",
    ] {
        engine
            .query(&sql::Query {
                text: text.into(),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    assert_eq!(opened.load(Ordering::Relaxed), 0);
    for text in [
        "SELECT id FROM static.Kind",
        "SELECT id FROM effective.Kind",
    ] {
        engine
            .query(&sql::Query {
                text: text.into(),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    assert_eq!(opened.load(Ordering::Relaxed), 1);
}
