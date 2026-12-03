use arrow::array::{Int64Array, UInt64Array};
use bytes::Bytes;
use datafusion_execution::memory_pool::{MemoryConsumer, MemoryPool};
use lychee_data::{Error, db2, dbd, graph, hotfix, sql};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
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

#[test]
fn wdc5_copy_repeats_its_source_relationship() {
    let mut bytes = fixed(&[&[101116]], &[(104768, 101116)]).to_vec();
    bytes.splice(4..4, [0; 132]);
    bytes[..4].copy_from_slice(b"WDC5");
    // Fixed records, external ID list, one physical ordinal and its copy.
    put(&mut bytes, 132 + 40, 4);
    put(&mut bytes, 132 + 80, 132 + 140);
    put(&mut bytes, 132 + 96, 4);
    put(&mut bytes, 132 + 100, 28);
    bytes.splice(132 + 144..132 + 144, 101116u32.to_le_bytes());
    for value in [2u32, 4330, 4330, 4330, 0, 4330, 0] {
        bytes.extend(value.to_le_bytes());
    }
    let definition = "COLUMNS\nuint ID\nuint Parent\n\nLAYOUT AABBCCDD\n$id$ID<u32>\n$noninline,relation$Parent<u32>\n";
    let table = bind(bytes.clone().into(), definition);
    for id in [101116, 104768] {
        assert_eq!(table.row(id, false).unwrap().unwrap()["Parent"], 4330);
    }
    let second_parent = bytes.len() - 8;
    put(&mut bytes, second_parent, 4411);
    assert!(matches!(
        db2::parse(bytes.into()),
        Err(Error::Invalid("conflicting WDC relation"))
    ));
}

fn bind(bytes: Bytes, dbd: &str) -> db2::Table {
    let table = db2::parse(bytes).unwrap();
    let doc = dbd::parse(dbd).unwrap();
    let def = doc
        .select(Some(table.metadata().layout_hash), None)
        .unwrap();
    table.bind(def.clone()).unwrap()
}

fn fixed_wdc5(rows: &[&[u32]]) -> Vec<u8> {
    let mut bytes = fixed(rows, &[]).to_vec();
    let start = bytes.len() - rows.len() * rows[0].len() * 4 + 132;
    bytes.splice(4..4, [0; 132]);
    bytes[..4].copy_from_slice(b"WDC5");
    put(&mut bytes, 132 + 80, start as u32);
    bytes
}

#[test]
fn graph_keeps_each_unkeyed_row_even_when_the_fields_are_identical() {
    let mut bytes = fixed(&[&[7], &[7], &[8]], &[]).to_vec();
    put(&mut bytes, 40, 4);
    put(&mut bytes, 96, 12);
    put(&mut bytes, 100, 36);
    for word in [0_u32, 0, 0, 3, 1, 1, 1, 0, 1, 1, 1, 2] {
        bytes.extend(word.to_le_bytes());
    }
    let schema = "COLUMNS\nuint Value\nuint<Kind::ID> Parent\nLAYOUT AABBCCDD\nValue\n$noninline,relation$Parent";
    let mut catalog = graph::Catalog::default();
    catalog.insert("Child", bind(bytes.into(), schema)).unwrap();
    catalog
        .insert("Kind", bind(fixed(&[&[1, 0]], &[]), KIND))
        .unwrap();
    let expanded = catalog
        .expand_entity("Kind", &graph::EntityQuery::Id(1), 2, false)
        .unwrap();
    let children = &expanded.entities[0].links[0].entities;
    assert_eq!(
        children
            .iter()
            .map(|c| (c.id, c.fields["Value"].as_u64().unwrap()))
            .collect::<Vec<_>>(),
        [(0, 7), (0, 7), (0, 8)]
    );
    assert!(!expanded.truncated);
    let direct = catalog
        .expand_entity("Child", &graph::EntityQuery::Id(0), 1, false)
        .unwrap();
    assert_eq!(direct.entities.len(), 3);
    assert!(direct.entities.iter().all(|e| !e.ref_only));
}

#[test]
fn graph_shares_one_fanout_limit_across_array_elements() {
    let schema =
        "COLUMNS\nuint ID\nuint<Kind::Value> Groups\nLAYOUT AABBCCDD\n$id$ID<u32>\nGroups<u16>[2]";
    for count in [32, 34] {
        let rows: Vec<_> = (1..=count).map(|i| [i, 1 + i % 2]).collect();
        let refs: Vec<_> = rows.iter().map(|row| row.as_slice()).collect();
        let mut catalog = graph::Catalog::default();
        catalog
            .insert("Parent", bind(fixed(&[&[1, 1 | (2 << 16)]], &[]), schema))
            .unwrap();
        catalog
            .insert("Kind", bind(fixed(&refs, &[]), KIND))
            .unwrap();
        let result = catalog
            .expand_entity("Parent", &graph::EntityQuery::Id(1), 1, false)
            .unwrap();
        assert_eq!(result.entities[0].links[0].entities.len(), 32);
        assert_eq!(result.truncated, count > 32);
    }
}

#[test]
fn reverse_links_match_bounded_table_reads_in_both_views() {
    // The file has logical record IDs, but the DBD has no identity column.
    let schema =
        "COLUMNS\nuint Code\nuint<Parent::ID> Owners\nLAYOUT AABBCCDD\nCode\nOwners<u16>[2]";
    let mut child = bind(
        fixed(
            &[&[8, 1 | (1 << 16)], &[2, 2 << 16], &[5, 1 | (2 << 16)]],
            &[],
        ),
        schema,
    );
    let mut overlay = hotfix::Overlay::default();
    overlay.apply(5, hotfix::Patch::Removed);
    for (id, fields) in [
        (2, json!({"Owners":[2, 2]})),
        (11, json!({"Owners":[1, null]})),
        (13, json!({})),
    ] {
        overlay.apply(
            id,
            hotfix::Patch::Valid(fields.as_object().unwrap().clone()),
        );
    }
    child.set_overlay(overlay);
    let mut catalog = graph::Catalog::default();
    catalog.insert("Child", child).unwrap();
    catalog
        .insert(
            "Parent",
            bind(fixed(&[&[0, 0], &[1, 0], &[2, 0]], &[]), KIND),
        )
        .unwrap();
    let child = catalog.table("child").unwrap();
    for effective in [true, false, true] {
        for parent in 0..3 {
            let expected = child
                .foreign_key("Owners", &json!(parent), 33, effective)
                .unwrap();
            let expansion = catalog
                .expand_entity("Parent", &graph::EntityQuery::Id(parent), 1, effective)
                .unwrap();
            let actual: Vec<_> = expansion.entities[0]
                .links
                .iter()
                .flat_map(|l| &l.entities)
                .map(|row| (row.id, row.fields.clone()))
                .collect();
            assert_eq!(actual, expected);
            assert!(!expansion.truncated);
        }
    }
}

#[test]
fn reverse_links_compare_float_cells_to_integers_and_preserve_raw_signed_ids() {
    let schema = "COLUMNS\nint ID\nfloat<Parent::Value> Score\nLAYOUT AABBCCDD\n$id$ID<8>\nScore";
    let five = 5_f32.to_bits();
    let child = bind(
        fixed(
            &[
                &[255, five],
                &[130, five],
                &[300, five],
                &[7, f32::NAN.to_bits()],
            ],
            &[],
        ),
        schema,
    );
    let mut catalog = graph::Catalog::default();
    catalog.insert("Child", child).unwrap();
    catalog
        .insert("Parent", bind(fixed(&[&[1, 5]], &[]), KIND))
        .unwrap();
    let expansion = catalog
        .expand_entity("Parent", &graph::EntityQuery::Id(1), 1, false)
        .unwrap();
    let rows: Vec<_> = expansion.entities[0].links[0]
        .entities
        .iter()
        .map(|row| (row.id, row.fields["ID"].as_i64().unwrap()))
        .collect();
    assert_eq!(rows, [(130, -126), (255, -1), (300, 300)]);
}

#[test]
fn reverse_links_stop_before_a_bad_cell_after_the_fanout_limit() {
    let mut rows: Vec<_> = (1..=34).map(|id| [id, 1, 3]).collect();
    rows[33][1] = 2;
    let refs: Vec<_> = rows.iter().map(|row| row.as_slice()).collect();
    let mut actor = bind(fixed(&refs, &[]), ACTOR);
    let mut overlay = hotfix::Overlay::default();
    overlay.apply(
        34,
        hotfix::Patch::Valid(json!({"KindID":"bad"}).as_object().unwrap().clone()),
    );
    actor.set_overlay(overlay);
    let mut catalog = graph::Catalog::default();
    catalog.insert("Actor", actor).unwrap();
    catalog
        .insert("Kind", bind(fixed(&[&[1, 0], &[2, 0]], &[]), KIND))
        .unwrap();
    let expand =
        |id, effective| catalog.expand_entity("Kind", &graph::EntityQuery::Id(id), 1, effective);
    let first = expand(1, true).unwrap();
    assert!(first.truncated);
    assert_eq!(first.entities[0].links[0].entities.len(), 32);
    assert!(matches!(
        expand(2, true),
        Err(Error::Invalid("hotfix cell type"))
    ));
    assert_eq!(
        expand(2, false).unwrap().entities[0].links[0].entities[0].id,
        34
    );
}

#[test]
fn catalog_hops_keep_source_and_field_order_across_late_registrations() {
    let definition = |schema| dbd::parse(schema).unwrap().variants.remove(0).definition;
    let source = definition("COLUMNS\nuint<T::id> Owner\nLAYOUT AABBCCDD\nOwner");
    let mut catalog = graph::Catalog::default();
    catalog.register_definition("Z", source.clone()).unwrap();
    assert_eq!(catalog.hops("T")[0].field, "id");
    let target = definition(
        "COLUMNS\nuint ID\nuint<T::id> SelfID\nuint<X::ID> Other\nLAYOUT AABBCCDD\n$id$ID\nSelfID\nOther",
    );
    catalog.register_definition("T", target).unwrap();
    catalog.register_definition("A", source).unwrap();
    let hops = catalog.hops("t");
    use graph::Direction::{Incoming, Outgoing};
    let order: Vec<_> = hops
        .iter()
        .map(|h| {
            (
                &h.direction,
                h.table.as_str(),
                h.field.as_str(),
                h.remote_field.as_str(),
            )
        })
        .collect();
    assert_eq!(
        order,
        [
            (&Incoming, "a", "ID", "Owner"),
            (&Outgoing, "t", "SelfID", "id"),
            (&Incoming, "t", "ID", "SelfID"),
            (&Outgoing, "x", "Other", "ID"),
            (&Incoming, "z", "ID", "Owner"),
        ]
    );
}

#[test]
fn wdc5_all_zero_listed_ids_keep_rows_and_section_relations() {
    let mut bytes = fixed_wdc5(&[&[10], &[11]]);
    let h = 136;
    let section = h + 68;
    put(&mut bytes, h + 36, 4);
    put(&mut bytes, h + 48, 1);
    put(&mut bytes, h + 64, 2);
    put(&mut bytes, section + 24, 8);
    put(&mut bytes, section + 28, 28);
    let start = bytes.len() - 8 + 40;
    put(&mut bytes, section + 8, start as u32);
    let header = bytes[section..section + 40].to_vec();
    bytes.splice(section..section, header);
    let id_list = bytes.len();
    for word in [0_u32, 0, 2, 21, 22, 22, 1, 21, 0] {
        bytes.extend(word.to_le_bytes());
    }
    let second_start = bytes.len() as u32;
    put(&mut bytes, section + 40 + 8, second_start);
    put(&mut bytes, h, 4);
    for word in [12_u32, 13, 0, 0, 2, 23, 24, 24, 1, 23, 0] {
        bytes.extend(word.to_le_bytes());
    }
    let definition =
        "COLUMNS\nuint Value\nuint Parent\nLAYOUT AABBCCDD\nValue\n$noninline,relation$Parent";
    let mut table = bind(bytes.clone().into(), definition);
    assert_eq!(table.metadata().row_count, 4);
    assert_eq!(table.row(0, false).unwrap().unwrap()["Parent"], 21);
    let values = |table: &db2::Table, ids, effective| {
        let (batch, _) = table
            .scan(
                &db2::Scan {
                    ids,
                    ..Default::default()
                },
                effective,
            )
            .unwrap();
        (0..2)
            .map(|i| {
                batch
                    .column(i)
                    .as_any()
                    .downcast_ref::<UInt64Array>()
                    .unwrap()
                    .values()
                    .to_vec()
            })
            .collect::<Vec<_>>()
    };
    for ids in [None, Some(vec![0, 0])] {
        assert_eq!(
            values(&table, ids, false),
            [vec![10, 11, 12, 13], vec![21, 22, 23, 24]]
        );
    }
    assert!(values(&table, Some(vec![1]), false)[0].is_empty());
    let mut overlay = hotfix::Overlay::default();
    overlay.apply(
        7,
        hotfix::Patch::Valid(json!({"Value":17,"Parent":27}).as_object().unwrap().clone()),
    );
    table.set_overlay(overlay.clone());
    assert_eq!(values(&table, None, true)[0], [10, 11, 12, 13, 17]);
    overlay.apply(0, hotfix::Patch::Removed);
    table.set_overlay(overlay);
    assert_eq!(values(&table, Some(vec![7, 0]), true)[0], [17]);
    for offset in [id_list, id_list + 4] {
        put(&mut bytes, offset, 42);
    }
    assert!(matches!(
        db2::parse(bytes.into()),
        Err(Error::Invalid("duplicate WDC ID"))
    ));
}

#[test]
fn wdc5_header_field_count_can_include_a_noninline_relation() {
    let definition = "COLUMNS\nuint ID\nuint Value\nuint Parent\nLAYOUT AABBCCDD\n$id$ID\nValue\n$noninline,relation$Parent";
    let mut bytes = fixed_wdc5(&[&[7, 12, 0]]);
    put(&mut bytes, 136 + 48, 1);
    put(&mut bytes, 132 + 100, 20);
    for word in [1_u32, 9, 9, 9, 0] {
        bytes.extend(word.to_le_bytes());
    }
    assert_eq!(
        Value::Object(
            bind(bytes.into(), definition)
                .row(7, false)
                .unwrap()
                .unwrap()
        ),
        json!({"ID":7,"Value":12,"Parent":9})
    );
}

#[test]
fn sectionless_wdc5_can_count_a_zero_width_relation_without_lookup_data() {
    let definition = "COLUMNS\nfloat Point\nuint ID\nuint Parent\nLAYOUT 2D47B58D\nPoint[3]\n$id$ID\n$noninline,relation$Parent";
    let mut bytes = vec![0; 216];
    bytes[..4].copy_from_slice(b"WDC5");
    for (offset, value) in [(4, 3), (8, 12), (20, 0x2D47B58D), (40, 3)] {
        put(&mut bytes, 136 + offset, value);
    }
    // The ID and relationship both have zero width at the end of the 12-byte stride.
    for at in [208, 212] {
        put(&mut bytes, at, (12 << 16) | 32);
    }
    let table = bind(bytes.clone().into(), definition);
    assert_eq!(
        table
            .scan(&db2::Scan::default(), false)
            .unwrap()
            .0
            .num_rows(),
        0
    );

    put(&mut bytes, 212, 12 << 16);
    let db = db2::parse(bytes.into()).unwrap();
    assert!(matches!(
        db.bind(table.definition().clone()),
        Err(Error::Invalid("DBD and WDC field counts disagree"))
    ));
}

#[test]
fn wdc_fixed_string_replaces_invalid_utf8_and_requires_terminator() {
    let def = "COLUMNS\nuint ID\nstring Script\nLAYOUT AABBCCDD\n$id$ID\nScript";
    let mut bytes = fixed(&[&[7, 4]], &[]).to_vec();
    let script = b"-- before\x97after\0";
    put(&mut bytes, 88, script.len() as u32);
    bytes.extend(script);
    assert_eq!(
        bind(bytes.clone().into(), def)
            .row(7, false)
            .unwrap()
            .unwrap()["Script"],
        "-- before\u{fffd}after"
    );
    *bytes.last_mut().unwrap() = b'!';
    assert!(bind(bytes.into(), def).row(7, false).is_err());
}

#[test]
fn wago_nonfinite_floats_are_null_in_lookup_and_scan() {
    use arrow::array::{Array, Float64Array};
    let def = "COLUMNS\nuint ID\nfloat Value\nLAYOUT AABBCCDD\n$id$ID\nValue";
    let mut table = bind(fixed(&[&[1, 0]], &[]), def);
    let records: Vec<_> = ["NaN", "Infinity", "-Infinity", "0.5"].into_iter().enumerate().map(|(i, value)| {
        json!({"table_name":"T", "push_id":1, "record_id":i+1, "status":1, "data":{"Value":value}})
    }).collect();
    table.set_overlay(
        hotfix::wago_json(
            &serde_json::to_vec(&records).unwrap(),
            "T",
            table.definition(),
        )
        .unwrap(),
    );
    let (batch, _) = table.scan(&db2::Scan::default(), true).unwrap();
    let values = batch
        .column(1)
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    for i in 0..3 {
        assert!(values.is_null(i));
        assert_eq!(
            table.row(i as u64 + 1, true).unwrap().unwrap()["Value"],
            Value::Null
        );
    }
    assert_eq!(values.value(3), 0.5);
}

#[tokio::test]
async fn signed_ids_agree_across_xfth_lookup_scan_and_sql_filter() {
    let schema = "COLUMNS\nint ID\nuint Value\nLAYOUT AABBCCDD\n$id$ID<32>\nValue<u32>";
    let mut table = bind(fixed(&[&[u32::MAX, 7]], &[]), schema);
    let fields = hotfix::decode_fields(
        &[u32::MAX.to_le_bytes(), 8_u32.to_le_bytes()].concat(),
        u32::MAX,
        table.definition(),
    )
    .unwrap();
    assert_eq!(fields["ID"], -1);
    let mut patches = hotfix::Overlay::default();
    patches.apply(u32::MAX.into(), hotfix::Patch::Valid(fields));
    table.set_overlay(patches);
    for effective in [false, true] {
        let row = table.row(u32::MAX.into(), effective).unwrap().unwrap();
        assert_eq!(row["ID"], -1);
        assert_eq!(row["Value"], if effective { 8 } else { 7 });
    }
    let mut catalog = graph::Catalog::default();
    catalog.insert("T", table).unwrap();
    let result = sql::Engine::new(Arc::new(catalog))
        .query(&sql::Query {
            text: "SELECT ID FROM effective.T WHERE ID=-1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids = result.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(ids.values().as_ref(), &[-1]);
    assert_eq!(result.scans[0].scan.ids, Some(vec![u64::from(u32::MAX)]));
}

#[tokio::test]
async fn sql_id_ranges_seek_base_and_hotfix_rows_in_record_order() {
    let mut table = bind(
        fixed(&[&[1, 10], &[3, 30], &[5, 50], &[7, 70]], &[(6, 1)]),
        KIND,
    );
    let mut patches = hotfix::Overlay::default();
    patches.apply(3, hotfix::Patch::Removed);
    patches.apply(
        4,
        hotfix::Patch::Valid(json!({"Value": 40}).as_object().unwrap().clone()),
    );
    patches.apply(
        5,
        hotfix::Patch::Valid(json!({"Value": 55}).as_object().unwrap().clone()),
    );
    patches.apply(u64::MAX, hotfix::Patch::Valid(Default::default()));
    table.set_overlay(patches);
    let mut catalog = graph::Catalog::default();
    catalog.insert("T", table).unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    for (predicate, expected) in [
        ("4 <= ID AND ID < 7", vec![4, 5, 6]),
        (
            "(ID BETWEEN 2 AND 5 OR ID IN (1,5,7,NULL)) AND ID > 1",
            vec![4, 5, 7],
        ),
        (
            "(ID BETWEEN 2 AND 6 OR ID BETWEEN 4 AND 7) AND ID <> 0",
            vec![4, 5, 6, 7],
        ),
        ("ID BETWEEN 7 AND 2", vec![]),
        ("ID < -1", vec![]),
        ("ID > 18446744073709551614", vec![u64::MAX]),
        ("ID < 0 OR ID > 18446744073709551615", vec![]),
        ("ID < NULL OR ID = 6", vec![6]),
        (
            "ID = 3 OR ID >= 5 ORDER BY ID DESC LIMIT 2",
            vec![u64::MAX, 7],
        ),
    ] {
        let out = engine
            .query(&sql::Query {
                text: format!("SELECT ID FROM effective.T WHERE {predicate}"),
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: Vec<_> = out
            .batches
            .iter()
            .flat_map(|b| {
                b.column(0)
                    .as_any()
                    .downcast_ref::<UInt64Array>()
                    .unwrap()
                    .values()
                    .iter()
                    .copied()
            })
            .collect();
        assert_eq!(ids, expected, "{predicate}");
        if !predicate.contains("LIMIT") {
            assert_eq!(
                out.scans.iter().map(|s| s.rows).sum::<usize>(),
                ids.len(),
                "{predicate}"
            );
        }
    }
    for (space, expected) in [
        ("static", vec![30, 50, 10]),
        ("effective", vec![40, 55, 10]),
    ] {
        let out = engine
            .query(&sql::Query {
                text: format!("SELECT Value FROM {space}.T WHERE ID BETWEEN 2 AND 6"),
                ..Default::default()
            })
            .await
            .unwrap();
        let values = out.batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        assert_eq!(values.values().as_ref(), expected, "{space}");
        assert_eq!((out.scans[0].rows, out.scans[0].cells), (3, 3));
    }
    let out = engine
        .query(&sql::Query {
            text: "SELECT ID FROM static.T WHERE CAST(ID AS BIGINT) BETWEEN 2 AND 3".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.scans[0].rows, 1);
    let out = engine
        .query(&sql::Query {
            text: "SELECT ID FROM effective.T WHERE TRY_CAST(ID AS BIGINT) BETWEEN 2 AND 6".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        out.batches
            .iter()
            .map(|batch| batch.num_rows())
            .sum::<usize>(),
        3
    );
}

#[tokio::test]
async fn signed_id_ranges_cover_external_keys_and_preserve_raw_order() {
    let schema = "COLUMNS\nint ID\nuint Value\nLAYOUT AABBCCDD\n$id$ID<8>\nValue<u32>";
    let table = bind(
        fixed(
            &[
                &[0, 0],
                &[127, 0],
                &[128, 0],
                &[254, 0],
                &[255, 0],
                &[256, 0],
                &[300, 0],
            ],
            &[],
        ),
        schema,
    );
    let mut catalog = graph::Catalog::default();
    catalog.insert("T", table).unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    for (predicate, expected) in [
        ("ID BETWEEN -2 AND 127", vec![0, 127, -2, -1]),
        ("ID >= 128", vec![256, 300]),
        ("ID <= -127", vec![-128]),
        (
            "ID > -999 AND ID < 999",
            vec![0, 127, -128, -2, -1, 256, 300],
        ),
        ("ID BETWEEN 128 AND 255", vec![]),
    ] {
        let out = engine
            .query(&sql::Query {
                text: format!("SELECT ID FROM T WHERE {predicate}"),
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: Vec<_> = out
            .batches
            .iter()
            .flat_map(|b| {
                b.column(0)
                    .as_any()
                    .downcast_ref::<Int64Array>()
                    .unwrap()
                    .values()
                    .iter()
                    .copied()
            })
            .collect();
        assert_eq!(ids, expected, "{predicate}");
        assert_eq!(
            out.scans.iter().map(|s| s.rows).sum::<usize>(),
            ids.len(),
            "{predicate}"
        );
    }
}

#[test]
fn wdc_nonfinite_floats_decode_as_null() {
    let def = "COLUMNS\nuint ID\nfloat Value\nLAYOUT AABBCCDD\n$id$ID\nValue";
    let rows = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5].map(f32::to_bits);
    let table = bind(
        fixed(
            &[&[1, rows[0]], &[2, rows[1]], &[3, rows[2]], &[4, rows[3]]],
            &[],
        ),
        def,
    );
    for id in 1..=3 {
        assert_eq!(table.row(id, false).unwrap().unwrap()["Value"], Value::Null);
    }
    assert_eq!(table.row(4, false).unwrap().unwrap()["Value"], 0.5);
}

#[test]
fn empty_keyed_section_has_no_encrypted_gap() {
    let mut bytes = fixed_wdc5(&[&[1]]);
    put(&mut bytes, 136, 0);
    put(&mut bytes, 132 + 84, 0);
    put(&mut bytes, 132 + 72, 1);
    // The four trailing bytes now hold the encrypted ID count, followed by an empty section.
    let end = bytes.len();
    put(&mut bytes, end - 4, 0);
    put(&mut bytes, 132 + 80, end as u32);
    let db = db2::parse(bytes.into()).unwrap();
    assert!(db.metadata().gaps.is_empty());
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
    assert!(kind.available_hops.is_empty());
    assert_eq!(kind.links[0].hop.direction, graph::Direction::Incoming);
    assert!(!kind.links[0].entities.iter().any(|node| node.id == 9));
    assert!(kind.links[0].entities.iter().any(|node| node.id == 1));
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
    let pool = Arc::new(sql::StrictMemoryPool::new(17));
    let shared: Arc<dyn MemoryPool> = pool.clone();
    let reserve = MemoryConsumer::new("probe").register(&shared);
    reserve.try_grow(17).unwrap();
    assert!(reserve.try_grow(1).is_err());
    assert!(!pool.exceeded());
    reserve.grow(1);
    assert!(pool.exceeded());
    assert_eq!(pool.reserved(), 18);
    assert_eq!(reserve.size(), 18);
    reserve.shrink(2);
    assert!(reserve.try_grow(1).is_err());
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
fn superseded_xfth_payloads_report_the_first_error_in_push_order() {
    let doc = dbd::parse(
        "COLUMNS\nuint ID\nint Pair\nfloat F\nstring S\nLAYOUT AABBCCDD\n$id$ID<u8>\nPair<16>[2]\nF\nS[2]",
    )
    .unwrap();
    let schema = &doc.variants[0].definition;
    let good = [5, 0, 0, 0, 0, 0, 0, 128, 63, b'a', 0, b'b', 0];
    let mut cache =
        hotfix::parse_dbcache(cache_fixture(9, 9, &[(6, 5, 0), (5, 1, 0), (5, 1, 0)])).unwrap();
    cache.entries[0].push = 3;
    cache.entries[2].payload = Bytes::copy_from_slice(&good);
    let mut bad_id = good;
    bad_id[0] = 6;
    let mut nan = good;
    nan[5..9].copy_from_slice(&f32::NAN.to_le_bytes());
    let mut invalid_utf8 = good;
    invalid_utf8[11] = 0xff;
    for (payload, expected) in [
        (bad_id.to_vec(), "XFTH inline ID"),
        (good[..4].to_vec(), "binary extent"),
        (nan.to_vec(), "nonfinite XFTH float"),
        (invalid_utf8.to_vec(), "UTF-8 string"),
        (good[..12].to_vec(), "unterminated string"),
        ([&good[..], &[0]].concat(), "XFTH trailing payload"),
    ] {
        cache.entries[1].payload = payload.into();
        assert!(matches!(cache.overlay(17, schema), Err(Error::Invalid(s)) if s == expected));
    }
    cache.entries[0].push = 1;
    assert!(matches!(
        cache.overlay(17, schema),
        Err(Error::Invalid("XFTH status"))
    ));
    cache.entries[0].table_hash = 18;
    cache.entries[1].payload = Bytes::copy_from_slice(&good);
    cache.entries[2].push = 1;
    let mut second = good;
    second[11] = b'c';
    cache.entries[2].payload = Bytes::copy_from_slice(&second);
    let overlay = cache.overlay(17, schema).unwrap();
    assert_eq!(overlay.get(5).flatten().unwrap()["S"], json!(["a", "c"]));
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
    let table = bind(bytes.clone().into(), DEF);
    assert_eq!(
        Value::Object(table.row(45, false).unwrap().unwrap()),
        json!({"ID":45,"Label":"Apple","Value":-12,"Parent":19})
    );
    bytes[start + 3] = 0x97;
    let table = bind(bytes.into(), DEF);
    assert_eq!(
        Value::Object(table.row(45, false).unwrap().unwrap()),
        json!({"ID":45,"Label":"App\u{fffd}e","Value":-12,"Parent":19})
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
async fn count_uses_logical_rows_and_preserves_scan_evidence() {
    let mut table = bind(fixed(&[&[1, 10], &[2, 20]], &[(3, 2)]), KIND);
    let mut patches = hotfix::Overlay::default();
    patches.apply(1, hotfix::Patch::Removed);
    patches.apply(2, hotfix::Patch::Removed);
    patches.apply(4, hotfix::Patch::Valid(Default::default()));
    table.set_overlay(patches);
    let mut catalog = graph::Catalog::default();
    catalog.insert("T", table).unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    for (sql, count, scanned, cells) in [
        ("SELECT COUNT(*) AS n FROM static.T", 3, 3, 0),
        ("SELECT COUNT(1) AS n FROM effective.T", 2, 2, 0),
        ("SELECT COUNT(Value) AS n FROM effective.T", 1, 2, 2),
        (
            "SELECT COUNT(*) AS n FROM static.T WHERE ID BETWEEN 2 AND 3",
            2,
            2,
            0,
        ),
        (
            "SELECT COUNT(*) AS n FROM effective.T WHERE ID < 3",
            0,
            0,
            0,
        ),
    ] {
        let out = engine
            .query(&sql::Query {
                text: sql.into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(out.schema.field(0).name(), "n");
        let values = out.batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(values.values().as_ref(), &[count], "{sql}");
        assert_eq!(
            (out.scans[0].rows, out.scans[0].cells),
            (scanned, cells),
            "{sql}"
        );
    }
    let explain = engine
        .query(&sql::Query {
            text: "EXPLAIN SELECT COUNT(*) FROM static.T".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let plans = explain.batches[0]
        .column(1)
        .as_any()
        .downcast_ref::<arrow::array::StringArray>()
        .unwrap();
    assert!(plans.value(1).contains("count_rows"), "{}", plans.value(1));
    assert!(explain.scans.is_empty());
}

#[tokio::test]
async fn count_ignores_untyped_null_literals_and_columns() {
    let rows: Vec<_> = (1..=34).map(|id| [id, id]).collect();
    let refs: Vec<_> = rows.iter().map(|r| r.as_slice()).collect();
    let mut catalog = graph::Catalog::default();
    catalog.insert("T", bind(fixed(&refs, &[]), KIND)).unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    for (text, expected) in [
        ("SELECT COUNT(NULL)", 0),
        ("SELECT COUNT(v) FROM (SELECT NULL AS v FROM T) AS s", 0),
        ("SELECT COUNT(*) FROM T", 34),
    ] {
        let out = engine
            .query(&sql::Query {
                text: text.into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            out.batches[0]
                .column(0)
                .as_any()
                .downcast_ref::<Int64Array>()
                .unwrap()
                .value(0),
            expected,
            "{text}"
        );
    }
}

#[tokio::test]
async fn jsonl_requires_aliases_for_duplicate_join_columns() {
    let engine = sql::Engine::new(catalog());
    let mut query = sql::Query {
        text: "SELECT a.id, b.id FROM Actor a LEFT JOIN Kind b ON a.id=b.id WHERE a.id=1".into(),
        ..Default::default()
    };
    let mut bytes = Vec::new();
    let err = engine
        .stream(&query, sql::StreamFormat::Jsonl, &mut bytes)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("duplicate SQL output column"),
        "{err}"
    );
    assert!(bytes.is_empty());
    query.text = query.text.replace(", b.id FROM", ", b.id AS kind_id FROM");
    engine
        .stream(&query, sql::StreamFormat::Jsonl, &mut bytes)
        .await
        .unwrap();
    let records: Vec<Value> = serde_json::Deserializer::from_slice(&bytes)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(records[1]["result"], json!({"id":1,"kind_id":null}));
}

#[tokio::test]
async fn meta_columns_reports_the_array_type_used_by_the_table() {
    let mut catalog = graph::Catalog::default();
    let schema = KIND.replace("Value<u32>", "Value<u16>[2]");
    let table = bind(fixed(&[&[1, 2]], &[]), &schema);
    let expected = table
        .definition()
        .arrow_schema(None)
        .unwrap()
        .field(1)
        .data_type()
        .to_string();
    catalog.insert("Kind", table).unwrap();
    let out = sql::Engine::new(Arc::new(catalog))
        .query(&sql::Query {
            text: "SELECT data_type FROM meta.columns WHERE column_name='Value'".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        out.batches[0]
            .column(0)
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap()
            .value(0),
        expected
    );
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

#[test]
fn empty_wdc5_with_zero_width_placements_parses_and_binds_cleanly() {
    const EMPTY_MOUNT: &str = "COLUMNS\nuint ID\nuint MountTypeID\nuint Flags\nuint Extra\n\nLAYOUT 11223344\n$id$ID<u32>\nMountTypeID<u32>\nFlags<u32>\nExtra<u32>\n";
    let mut bytes = vec![0_u8; 4 + 132 + 68 + 4 * 4];
    bytes[..4].copy_from_slice(b"WDC5");
    let h = 4 + 132;
    for (off, val) in [
        (0, 0_u32),        // rows = 0
        (4, 4),            // field_count = 4
        (8, 12),           // stride = 12
        (20, 0x1122_3344), // layout_hash
        (40, 4),           // total_fields = 4
        (52, 0),           // storage_bytes = 0
        (64, 0),           // section_count = 0
    ] {
        put(&mut bytes, h + off, val);
    }
    let placements = h + 68;
    for (i, (delta, byte_off)) in [(0_i16, 0_u16), (0, 4), (0, 8), (32, 12)]
        .into_iter()
        .enumerate()
    {
        bytes[placements + i * 4..placements + i * 4 + 2].copy_from_slice(&delta.to_le_bytes());
        bytes[placements + i * 4 + 2..placements + i * 4 + 4]
            .copy_from_slice(&byte_off.to_le_bytes());
    }
    let db = db2::parse(Bytes::from(bytes.clone())).unwrap();
    assert_eq!(db.metadata().row_count, 0);
    assert_eq!(db.metadata().physical_row_count, 0);
    let def = dbd::parse(EMPTY_MOUNT)
        .unwrap()
        .select(Some(0x1122_3344), None)
        .unwrap()
        .clone();
    let table = db.bind(def).unwrap();
    let (batch, stats) = table.scan(&db2::Scan::default(), false).unwrap();
    assert_eq!(batch.num_rows(), 0);
    assert_eq!((stats.rows, stats.cells, stats.truncated), (0, 0, false));

    // Negative bit width (width_delta = 33 -> 32 - 33 = -1) must still be rejected.
    bytes[placements + 3 * 4..placements + 3 * 4 + 2].copy_from_slice(&33_i16.to_le_bytes());
    assert!(matches!(
        db2::parse(Bytes::from(bytes)),
        Err(Error::Invalid("WDC field placement"))
    ));
}

#[tokio::test]
async fn truncated_scan_counts_and_logical_row_count_match_sql() {
    let catalog = catalog();
    let actor = catalog.table("Actor").unwrap();
    // 4 physical rows + 1 copy row (9 -> 2) = 5 logical rows.
    assert_eq!(actor.metadata().physical_row_count, 4);
    assert_eq!(actor.metadata().copy_row_count, 1);
    assert_eq!(actor.metadata().row_count, 5);

    let (batch, stats) = actor
        .scan(
            &db2::Scan {
                projection: Some(vec![0, 2]),
                ids: None,
                limit: Some(2),
            },
            false,
        )
        .unwrap();
    assert_eq!(batch.num_rows(), 2);
    assert_eq!(stats.rows, 2);
    assert_eq!(stats.cells, 4);
    assert!(stats.truncated);

    let (full, full_stats) = actor
        .scan(
            &db2::Scan {
                projection: None,
                ids: None,
                limit: Some(5),
            },
            false,
        )
        .unwrap();
    assert_eq!(full.num_rows(), 5);
    assert_eq!(full_stats.rows, 5);
    assert!(!full_stats.truncated);

    let engine = sql::Engine::new(Arc::clone(&catalog));
    let out = engine
        .query(&sql::Query {
            text: "SELECT ID FROM static.Actor".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(out.scans[0].rows, actor.metadata().row_count);
}

#[tokio::test]
async fn compact_gap_summary_hex_keys_and_opt_in_details() {
    let mut bytes = fixed(&[&[1, 4]], &[]).to_vec();
    let mut header5 = vec![0; 132];
    header5[0] = 5;
    bytes[..4].copy_from_slice(b"WDC5");
    bytes.splice(4..4, header5);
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
    let db = db2::parse_available(bytes.into(), &[missing]).unwrap();
    let gap_json = serde_json::to_value(&db.metadata().gaps[0]).unwrap();
    assert_eq!(gap_json["key"], "1020304050607080");
    let meta_json = serde_json::to_value(db.metadata()).unwrap();
    assert!(meta_json.get("gaps").is_none());
    assert_eq!(meta_json["gap_summary"]["encrypted_sections"], 1);
    assert_eq!(meta_json["gap_summary"]["encrypted_rows"], 1);
    assert_eq!(
        meta_json["gap_summary"]["missing_keys"],
        json!(["1020304050607080"])
    );

    let def = dbd::parse(KIND).unwrap().variants.remove(0).definition;
    let table = db.bind(def).unwrap();
    let (_, default_stats) = table.scan(&db2::Scan::default(), false).unwrap();
    assert!(default_stats.gaps.is_empty());
    assert_eq!(default_stats.gap_summary.encrypted_sections, 1);
    let (_, full_stats) = table.scan_with_gaps(&db2::Scan::default(), false).unwrap();
    assert_eq!(full_stats.gaps.len(), 1);
    assert_eq!(full_stats.gaps[0].ids, [1]);

    let mut cat = graph::Catalog::default();
    cat.insert("Kind", table).unwrap();
    cat.insert("Actor", bind(fixed(&[&[9, 1, 0]], &[]), ACTOR))
        .unwrap();
    let graph = cat
        .expand_entity("Actor", &graph::EntityQuery::Id(9), 1, false)
        .unwrap();
    let link = &graph.entities[0].links[0];
    assert!(link.entities.is_empty());
    assert_eq!(link.gap_summary.encrypted_rows, 1);
    let engine = sql::Engine::new(Arc::new(cat));
    let compact = engine
        .query(&sql::Query {
            text: "SELECT ID FROM static.Kind".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(compact.scans[0].gaps.is_empty());
    assert_eq!(compact.scans[0].gap_summary.encrypted_sections, 1);
    let detailed = engine
        .query_with_gaps(&sql::Query {
            text: "SELECT ID FROM static.Kind".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(detailed.scans[0].gaps.len(), 1);
    let counted = engine
        .query_with_gaps(&sql::Query {
            text: "SELECT COUNT(*) FROM static.Kind".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let total = counted.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(total.values().as_ref(), &[0]);
    assert_eq!((counted.scans[0].rows, counted.scans[0].cells), (0, 0));
    assert_eq!(counted.scans[0].gaps, detailed.scans[0].gaps);
}

#[test]
fn graph_avoids_cycles_deduplicates_supports_projection_filters_and_depth_three() {
    const TIER: &str = "COLUMNS\nuint ID\nuint Label\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nLabel<u32>\n";
    const GROUP: &str =
        "COLUMNS\nuint ID\nint<Tier::ID> TierID\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nTierID<u32>\n";
    const BOSS: &str = "COLUMNS\nuint ID\nint<Group::ID> GroupID\nuint Health\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nGroupID<u32>\nHealth<u32>\n";
    const LOOT: &str = "COLUMNS\nuint ID\nint<Boss::ID> BossID\nuint ItemID\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nBossID<u32>\nItemID<u32>\n";

    let mut cat = graph::Catalog::default();
    cat.insert("Tier", bind(fixed(&[&[100, 7]], &[]), TIER))
        .unwrap();
    cat.insert("Group", bind(fixed(&[&[10, 100]], &[]), GROUP))
        .unwrap();
    cat.insert(
        "Boss",
        bind(fixed(&[&[1, 10, 500], &[2, 10, 600]], &[]), BOSS),
    )
    .unwrap();
    cat.insert("Loot", bind(fixed(&[&[50, 1, 9001]], &[]), LOOT))
        .unwrap();

    // Depth 3: Loot#50 -> Boss#1 -> Group#10 -> Tier#100 (and sibling Boss#2), zero bounce-back!
    let expanded = cat
        .expand_entity("Loot", &graph::EntityQuery::Id(50), 3, false)
        .unwrap();
    let mut seen = std::collections::BTreeSet::new();
    fn collect_ids(entity: &graph::Entity, seen: &mut std::collections::BTreeSet<(String, u64)>) {
        assert!(
            seen.insert((entity.table.clone(), entity.id)),
            "duplicate entity emitted: {}#{}",
            entity.table,
            entity.id
        );
        for link in &entity.links {
            for child in &link.entities {
                collect_ids(child, seen);
            }
        }
    }
    for entity in &expanded.entities {
        collect_ids(entity, &mut seen);
    }
    assert!(seen.contains(&("loot".into(), 50)));
    assert!(seen.contains(&("boss".into(), 1)));
    assert!(seen.contains(&("group".into(), 10)));
    assert!(seen.contains(&("tier".into(), 100)));
    assert!(seen.contains(&("boss".into(), 2)));

    // Depth 4 is still rejected.
    assert!(
        cat.expand_entity("Loot", &graph::EntityQuery::Id(50), 4, false)
            .is_err()
    );

    // Projection keeps requested columns while still traversing via unprojected FK column.
    let projected = cat
        .expand_entity_with_options(
            "Boss",
            &graph::EntityQuery::Id(1),
            1,
            false,
            &graph::ExpandOptions {
                columns: Some(vec!["ID".into(), "Health".into()]),
                include_tables: Some(vec!["Group".into()]),
                direction: Some(graph::Direction::Outgoing),
                include_gaps: false,
            },
        )
        .unwrap();
    let boss = &projected.entities[0];
    assert_eq!(boss.fields.len(), 2);
    assert!(boss.fields.contains_key("ID"));
    assert!(boss.fields.contains_key("Health"));
    assert!(!boss.fields.contains_key("GroupID"));
    assert_eq!(boss.links.len(), 1);
    assert_eq!(boss.links[0].hop.table, "group");
    assert_eq!(boss.links[0].entities[0].id, 10);
}

#[tokio::test]
async fn sql_supports_uncorrelated_and_correlated_scalar_and_predicate_subqueries() {
    let engine = sql::Engine::new(catalog());

    let scalar = engine
        .query(&sql::Query {
            text: "SELECT (SELECT COUNT(*) FROM Kind) AS total".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let total = scalar.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .value(0);
    assert_eq!(total, 2);

    let with_outer = engine
        .query(&sql::Query {
            text: "SELECT ID, (SELECT COUNT(*) FROM Kind) AS total FROM Actor WHERE ID = 1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        with_outer.batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        2
    );

    let in_subquery = engine
        .query(&sql::Query {
            text: "SELECT ID FROM Actor WHERE KindID IN (SELECT ID FROM Kind WHERE Value = 60) ORDER BY ID".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids: Vec<u64> = in_subquery.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap()
        .values()
        .to_vec();
    assert_eq!(ids, vec![2, 9]);

    let exists_subquery = engine
        .query(&sql::Query {
            text: "SELECT a.ID FROM Actor a WHERE EXISTS (SELECT 1 FROM Kind k WHERE k.ID = a.KindID AND k.Value = 60) ORDER BY a.ID".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let ids: Vec<u64> = exists_subquery.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap()
        .values()
        .to_vec();
    assert_eq!(ids, vec![2, 9]);

    let correlated = engine
        .query(&sql::Query {
            text: "SELECT a.ID, (SELECT COUNT(*) FROM Kind k WHERE k.ID = a.KindID) AS matches FROM Actor a WHERE a.ID = 1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        correlated.batches[0]
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        1
    );
}

#[tokio::test]
async fn sql_default_effective_resolves_unqualified_tables_to_effective_while_keeping_static() {
    let engine = sql::Engine::new(catalog()).with_default_effective(true);

    let unqualified = engine
        .query(&sql::Query {
            text: "SELECT Flags FROM Actor WHERE ID = 9".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let eff_flags = unqualified.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .value(0);
    assert_eq!(eff_flags, 11);
    assert!(unqualified.scans.iter().all(|s| s.effective));

    let diff = engine
        .query(&sql::Query {
            text: "SELECT s.Flags AS static_flags, e.Flags AS eff_flags FROM static.Actor s JOIN effective.Actor e ON s.ID = e.ID WHERE s.ID = 9".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let static_flags = diff.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .value(0);
    let explicit_eff = diff.batches[0]
        .column(1)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .value(0);
    assert_eq!(static_flags, 1);
    assert_eq!(explicit_eff, 11);
}

#[test]
fn graph_omits_node_available_hops_filters_top_level_and_collapses_unavailable() {
    const AREA: &str = "COLUMNS\nuint ID\nint<Area::ID> ParentAreaID\nint<MissingA::ID> SoundA\nint<MissingA::ID> SoundA2\nint<MissingB::ID> SoundB\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nParentAreaID<u32>\nSoundA<u32>\nSoundA2<u32>\nSoundB<u32>\n";
    let mut cat = graph::Catalog::default();
    cat.insert(
        "Area",
        bind(fixed(&[&[2, 12, 1, 2, 3], &[12, 0, 4, 5, 6]], &[]), AREA),
    )
    .unwrap();

    let expanded = cat
        .expand_entity("Area", &graph::EntityQuery::Id(2), 2, false)
        .unwrap();
    let json = serde_json::to_value(&expanded).unwrap();

    // Top-level Expansion carries available_hops, while Entity nodes omit them.
    assert!(!expanded.available_hops.is_empty());
    let root = &json["entities"][0];
    assert!(
        root.get("available_hops").is_none(),
        "root entity should omit repeated available_hops: {root}"
    );
    let child_area = root["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["hop"]["table"] == "area")
        .unwrap()["entities"][0]
        .clone();
    assert!(
        child_area.get("available_hops").is_none(),
        "linked entity should omit repeated available_hops: {child_area}"
    );

    // Repeated unavailable target tables are collapsed across columns and nodes.
    fn count_unavailable(entity: &Value, target: &str) -> usize {
        let mut count = 0;
        if let Some(links) = entity.get("links").and_then(Value::as_array) {
            for link in links {
                if link["hop"]["table"] == target
                    && link.get("unavailable").and_then(Value::as_str).is_some()
                {
                    count += 1;
                }
                if let Some(children) = link.get("entities").and_then(Value::as_array) {
                    for child in children {
                        count += count_unavailable(child, target);
                    }
                }
            }
        }
        count
    }
    assert_eq!(count_unavailable(root, "missinga"), 1);
    assert_eq!(count_unavailable(root, "missingb"), 1);

    // Filtered options also filter top-level available_hops and omit excluded unavailable links.
    let filtered = cat
        .expand_entity_with_options(
            "Area",
            &graph::EntityQuery::Id(2),
            1,
            false,
            &graph::ExpandOptions {
                columns: None,
                include_tables: Some(vec!["Area".into()]),
                direction: Some(graph::Direction::Outgoing),
                include_gaps: false,
            },
        )
        .unwrap();
    assert_eq!(filtered.available_hops.len(), 1);
    assert_eq!(filtered.available_hops[0].table, "area");
    assert_eq!(
        filtered.available_hops[0].direction,
        graph::Direction::Outgoing
    );
    let filtered_json = serde_json::to_value(&filtered).unwrap();
    assert_eq!(
        count_unavailable(&filtered_json["entities"][0], "missinga"),
        0
    );
}

#[test]
fn graph_deduplicates_sibling_branches_with_compact_ref_only_stubs() {
    const ROOT: &str = "COLUMNS\nuint ID\nint<Branch::ID> LeftID\nint<Branch::ID> RightID\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nLeftID<u32>\nRightID<u32>\n";
    const BRANCH: &str = "COLUMNS\nuint ID\nint<Shared::ID> SharedID\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nSharedID<u32>\n";
    const SHARED: &str =
        "COLUMNS\nuint ID\nuint Payload\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nPayload<u32>\n";

    let mut cat = graph::Catalog::default();
    cat.insert("Root", bind(fixed(&[&[1, 10, 20]], &[]), ROOT))
        .unwrap();
    cat.insert("Branch", bind(fixed(&[&[10, 99], &[20, 99]], &[]), BRANCH))
        .unwrap();
    cat.insert("Shared", bind(fixed(&[&[99, 777]], &[]), SHARED))
        .unwrap();

    let expanded = cat
        .expand_entity_with_options(
            "Root",
            &graph::EntityQuery::Id(1),
            2,
            false,
            &graph::ExpandOptions {
                columns: None,
                include_tables: None,
                direction: Some(graph::Direction::Outgoing),
                include_gaps: false,
            },
        )
        .unwrap();
    let json = serde_json::to_value(&expanded).unwrap();
    let links = json["entities"][0]["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);

    let first_shared = &links[0]["entities"][0]["links"][0]["entities"][0];
    let second_shared = &links[1]["entities"][0]["links"][0]["entities"][0];

    assert_eq!(first_shared["table"], "shared");
    assert_eq!(first_shared["id"], 99);
    assert_eq!(first_shared["fields"]["Payload"], 777);
    assert!(first_shared.get("ref_only").is_none());

    assert_eq!(second_shared["table"], "shared");
    assert_eq!(second_shared["id"], 99);
    assert_eq!(second_shared["ref_only"], true);
    assert!(second_shared.get("fields").is_none());
    assert!(second_shared.get("links").is_none());
}

#[test]
fn graph_follows_zero_foreign_key_when_target_row_zero_exists() {
    const MAP: &str =
        "COLUMNS\nuint ID\nuint NameCode\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nNameCode<u32>\n";
    const ZONE: &str = "COLUMNS\nuint ID\nint<Map::ID> ContinentID\nint<Kind::ID> UnusedKindID\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nContinentID<u32>\nUnusedKindID<u32>\n";

    let mut cat = graph::Catalog::default();
    cat.insert("Map", bind(fixed(&[&[0, 1000], &[1, 2000]], &[]), MAP))
        .unwrap();
    cat.insert("Kind", bind(fixed(&[&[5, 50]], &[]), KIND))
        .unwrap();
    cat.insert("Zone", bind(fixed(&[&[2, 0, 0]], &[]), ZONE))
        .unwrap();

    // Outgoing FK == 0 resolves Map#0 (exists), while Kind#0 (missing) is skipped cleanly.
    let expanded = cat
        .expand_entity("Zone", &graph::EntityQuery::Id(2), 1, false)
        .unwrap();
    let links = &expanded.entities[0].links;
    assert_eq!(links.len(), 1, "expected only Map#0 link, got {links:?}");
    assert_eq!(links[0].hop.table, "map");
    assert_eq!(links[0].entities.len(), 1);
    assert_eq!(links[0].entities[0].id, 0);
    assert_eq!(links[0].entities[0].fields["NameCode"], 1000);

    // Incoming FK == 0 from Map#0 resolves Zone#2.
    let from_map = cat
        .expand_entity("Map", &graph::EntityQuery::Id(0), 1, false)
        .unwrap();
    let map_links = &from_map.entities[0].links;
    assert_eq!(map_links.len(), 1);
    assert_eq!(map_links[0].hop.table, "zone");
    assert_eq!(map_links[0].entities.len(), 1);
    assert_eq!(map_links[0].entities[0].id, 2);
}

#[tokio::test]
async fn graph_supports_table_qualified_columns_truncated_reason_and_meta_table_names() {
    const MAP: &str =
        "COLUMNS\nuint ID\nuint MapName_lang\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nMapName_lang<u32>\n";
    const ZONE: &str = "COLUMNS\nuint ID\nint<Map::ID> ContinentID\nuint AreaName_lang\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nContinentID<u32>\nAreaName_lang<u32>\n";

    let mut cat = graph::Catalog::default();
    cat.insert("Map", bind(fixed(&[&[1, 100]], &[]), MAP))
        .unwrap();
    // Create 35 zones pointing at Map#1 to trigger MAX_MATCHES (32) truncation on incoming hop.
    let zone_rows_owned: Vec<[u32; 3]> = (1..=35).map(|i| [i, 1, 1000 + i]).collect();
    let zone_refs: Vec<&[u32]> = zone_rows_owned.iter().map(|r| r.as_slice()).collect();
    cat.insert("AreaTable", bind(fixed(&zone_refs, &[]), ZONE))
        .unwrap();
    cat.register_table_name("SpellName");

    let expanded = cat
        .expand_entity_with_options(
            "Map",
            &graph::EntityQuery::Id(1),
            1,
            false,
            &graph::ExpandOptions {
                columns: Some(vec![
                    "ID".into(),
                    "NonExistentCol".into(),
                    "AreaTable.NonExistentCol".into(),
                    "Map.MapName_lang".into(),
                    "AreaTable.AreaName_lang".into(),
                ]),
                include_tables: None,
                direction: None,
                include_gaps: false,
            },
        )
        .unwrap();
    assert_eq!(
        expanded.unmatched_columns,
        ["NonExistentCol", "AreaTable.NonExistentCol"]
    );
    assert!(expanded.truncated);
    let reason = expanded
        .truncated_reason
        .as_deref()
        .expect("truncated expansion must explain truncated_reason");
    assert!(reason.contains("max links per hop"), "{reason}");

    let root = &expanded.entities[0];
    assert!(root.fields.contains_key("ID"));
    assert!(root.fields.contains_key("MapName_lang"));
    assert!(!root.fields.contains_key("AreaName_lang"));

    let child = &root.links[0].entities[0];
    assert!(child.fields.contains_key("ID"));
    assert!(child.fields.contains_key("AreaName_lang"));
    assert!(!child.fields.contains_key("ContinentID"));
    assert!(!child.fields.contains_key("MapName_lang"));

    // meta.tables includes registered table names without polluting meta.columns.
    let engine = sql::Engine::new(Arc::new(cat));
    let out = engine
        .query(&sql::Query {
            text: "SELECT table_name FROM meta.tables ORDER BY table_name".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let names = format!("{:?}", out.batches);
    assert!(names.contains("spellname"), "{names}");
    assert!(names.contains("map"), "{names}");
}

fn sort_with_tight_budget() -> (sql::Engine, sql::Query) {
    let records: Vec<_> = (1..=1024).map(|id| [id, 1025 - id]).collect();
    let rows: Vec<_> = records.iter().map(|row| row.as_slice()).collect();
    let mut catalog = graph::Catalog::default();
    catalog
        .insert("Kind", bind(fixed(&rows, &[]), KIND))
        .unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    let query = sql::Query {
        text: "SELECT Value FROM Kind ORDER BY Value".into(),
        memory_bytes: 10_000,
        ..Default::default()
    };
    (engine, query)
}

#[tokio::test]
async fn sort_over_limit_returns_limit() {
    let (engine, query) = sort_with_tight_budget();
    let unsorted = sql::Query {
        text: "SELECT Value FROM Kind".into(),
        ..query.clone()
    };
    engine.query(&unsorted).await.unwrap();
    let result = engine.query(&query).await;
    assert!(matches!(result, Err(Error::Limit(_))), "{result:?}");
}

#[tokio::test]
async fn streaming_sort_reports_the_memory_limit_before_delivering_rows() {
    let (engine, query) = sort_with_tight_budget();
    let mut output = Vec::new();
    let result = engine
        .stream(&query, sql::StreamFormat::Jsonl, &mut output)
        .await;
    assert!(
        matches!(result, Err(Error::Limit("SQL reservations"))),
        "{result:?}"
    );
    let frames: Vec<Value> = output
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "begin");
}

#[tokio::test]
async fn sql_small_and_nullable_buffers() {
    use arrow::array::Array;
    const SCHEMA: &str = "COLUMNS\nuint ID\nstring Label\nuint Value\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nLabel\nValue<u32>\n";
    let mut table = bind(fixed(&[&[1, 0, 0]], &[]), SCHEMA);
    let mut patches = hotfix::Overlay::default();
    for id in 1..=1024 {
        let fields = if id % 2 == 1 {
            json!({"Label":"x"})
        } else {
            json!({})
        };
        patches.apply(
            id,
            hotfix::Patch::Valid(fields.as_object().unwrap().clone()),
        );
    }
    table.set_overlay(patches);
    let mut cat = graph::Catalog::default();
    cat.insert("Items", table).unwrap();
    let engine = sql::Engine::new(Arc::new(cat));
    for (column, limit, nulls) in [("Label", 1, 0), ("Label", 1024, 512), ("Value", 1, 1)] {
        let out = engine
            .query(&sql::Query {
                text: format!("SELECT {column} FROM effective.Items LIMIT {limit}"),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            out.batches.iter().map(|b| b.num_rows()).sum::<usize>(),
            limit
        );
        assert_eq!(
            out.batches
                .iter()
                .map(|b| b.column(0).null_count())
                .sum::<usize>(),
            nulls
        );
    }
}

#[test]
fn unknown_pin_version_uses_layout_or_requests_build() {
    let doc = dbd::parse(KIND).unwrap();
    assert!(doc.select(Some(0xAABBCCDD), Some("")).is_ok());
    for layout in [None, Some(0)] {
        assert!(
            matches!(doc.select(layout, Some("")), Err(Error::Missing(message)) if message.contains("a.b.c.d"))
        );
    }
}

#[test]
fn wago_rejects_truncated_positional_row() {
    let def = dbd::parse(KIND).unwrap().variants.remove(0).definition;
    let raw = br#"{"props":{"hotfixes":{"data":[{"id":1,"push_id":1,"record_id":5,"status":1,"table_name":"Kind","data":[]}]}}}"#;
    assert!(matches!(
        hotfix::wago_json(raw, "Kind", &def),
        Err(Error::Invalid("Wago positional row"))
    ));
    let external = KIND.replace("$id$ID", "$noninline,id$ID");
    let def = dbd::parse(&external).unwrap().variants.remove(0).definition;
    for values in [json!([42]), json!([5, 42])] {
        let record = json!([{"id":1, "push_id":1, "record_id":5, "status":1, "table_name":"Kind", "data":values}]);
        let result =
            hotfix::wago_json(&serde_json::to_vec(&record).unwrap(), "Kind", &def).unwrap();
        assert_eq!(result.get(5).unwrap().unwrap()["Value"], 42);
    }
}

fn related_nodes() -> graph::Catalog {
    const NODE: &str = "COLUMNS\nuint ID\nint<Node::ID> Child\nint<Node::ID> Shortcut\nstring Label\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nChild<u32>\nShortcut<u32>\nLabel\n";
    let mut table = bind(fixed(&[&[1, 0, 0, 0]], &[]), NODE);
    let mut overlay = hotfix::Overlay::default();
    for (id, row) in [
        (1, json!({"Child":2,"Shortcut":3,"Label":"match"})),
        (2, json!({"Child":3,"Label":"match"})),
        (3, json!({"Child":4})),
        (4, json!({})),
    ] {
        overlay.apply(id, hotfix::Patch::Valid(row.as_object().unwrap().clone()));
    }
    table.set_overlay(overlay);
    let mut catalog = graph::Catalog::default();
    catalog.insert("Node", table).unwrap();
    catalog
}

#[test]
fn shorter_graph_path_expands_beyond_previous_leaf() {
    let options = graph::ExpandOptions {
        direction: Some(graph::Direction::Outgoing),
        ..Default::default()
    };
    let graph = related_nodes()
        .expand_entity_with_options("Node", &graph::EntityQuery::Id(1), 2, true, &options)
        .unwrap();
    let links = &graph.entities[0].links;
    assert_eq!(links[0].entities[0].links[0].entities[0].id, 3);
    let shortcut = &links[1].entities[0];
    assert_eq!(shortcut.id, 3);
    assert_eq!(shortcut.links[0].entities[0].id, 4);
}

#[test]
fn graph_search_preserves_links_between_matching_roots() {
    let graph = related_nodes()
        .expand_entity("Node", &graph::EntityQuery::Search("match".into()), 1, true)
        .unwrap();
    assert_eq!(graph.entities.len(), 2);
    for (root, other) in graph.entities.iter().zip([2, 1]) {
        assert!(!root.ref_only);
        assert!(
            root.links
                .iter()
                .flat_map(|link| &link.entities)
                .any(|child| child.id == other)
        );
    }
}

#[test]
fn csv_export_preserves_existing_file_on_format_error() {
    use arrow::array::{RecordBatch, TimestampSecondArray};
    let bad = TimestampSecondArray::from(vec![0]).with_timezone("Unknown/Timezone");
    let batch =
        RecordBatch::try_from_iter([("time", Arc::new(bad) as arrow::array::ArrayRef)]).unwrap();
    let output = sql::Output {
        schema: batch.schema(),
        batches: vec![batch],
        scans: Vec::new(),
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.csv");
    std::fs::write(&path, b"original\r\n").unwrap();
    assert!(matches!(
        output.export_csv(&path, &[]),
        Err(Error::Arrow(_))
    ));
    assert_eq!(std::fs::read(path).unwrap(), b"original\r\n");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn wdc5_bind_rejects_dbd_with_more_inline_fields_than_header() {
    let mut bytes = vec![0; 216];
    bytes[..4].copy_from_slice(b"WDC5");
    for (offset, value) in [(4, 3), (8, 12), (20, 0x2D47_B58Du32), (40, 3)] {
        bytes[136 + offset..140 + offset].copy_from_slice(&value.to_le_bytes());
    }
    for at in [208, 212] {
        bytes[at..at + 4].copy_from_slice(&((12u32 << 16) | 32).to_le_bytes());
    }
    let db = db2::parse(Bytes::from(bytes)).unwrap();
    let doc =
        dbd::parse("COLUMNS\nuint ID\nuint A\nuint B\nuint C\nLAYOUT 2D47B58D\n$id$ID\nA\nB\nC\n")
            .unwrap();
    let definition = doc
        .select(Some(db.metadata().layout_hash), None)
        .unwrap()
        .clone();
    assert!(matches!(
        db.bind(definition),
        Err(Error::Invalid("DBD and WDC field counts disagree"))
    ));
}

#[test]
fn wdc3_rejects_duplicate_zero_ids_without_relations() {
    let mut bytes = vec![0; 112 + 2 * 28];
    bytes[..4].copy_from_slice(b"WDC3");
    let start = bytes.len() as u32;
    for (offset, value) in [
        (4, 2u32),
        (8, 2),
        (12, 8),
        (24, 0xAABB_CCDD),
        (40, 4),
        (44, 2),
        (56, 48),
        (68, 1),
        (80, start),
        (84, 2),
        (96, 8),
        (120, 32 << 16),
        (144, (32 << 16) | 32),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    for word in [11u32, 12, 13, 14, 0, 0] {
        bytes.extend(word.to_le_bytes());
    }
    assert!(matches!(
        db2::parse(Bytes::from(bytes)),
        Err(Error::Invalid("duplicate WDC ID"))
    ));
}
