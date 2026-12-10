use arrow::array::{AsArray, types::UInt64Type};
use bytes::Bytes;
use flate2::{Compression, write::ZlibEncoder};
use lychee_data::{
    Error, blte, db2, dbd, graph,
    hotfix::{Cache, Entry, Patch, Status},
    listfile::{Format, Limits, Listfile, Query},
    sql,
    tact::Keyset,
};
use md5::{Digest, Md5};
use proptest::{prelude::*, test_runner::RngSeed};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::Arc,
};

const DBD: &str = "COLUMNS\nuint ID\nuint Value\n\nLAYOUT 00000001\n$id$ID<u32>\nValue<u32>\n";

proptest! {
    #[test]
    fn wago_parse_is_total_on_untrusted_html(noise in ".{0,512}") {
        let html=format!("<div data-page='{noise}' id='app'>");
        let _ = lychee_data::wago::parse_page(&html,"https://wago.tools",None);
        let _ = lychee_data::wago::parse_page(&noise,"https://wago.tools",None);
    }

    #[test]
    fn wago_narrowing_is_always_a_provider_substring(mask in 0u8..32, push in -10i32..1000, record in any::<u32>(), build in 1u32..90000) {
        use lychee_data::{casc::Locale, wago::{BuildFilter, Filters}};
        let filters=Filters{
            locale:(mask&1!=0).then_some(Locale::EnUs),push_id:(mask&2!=0).then_some(push),
            record_id:(mask&4!=0).then_some(record),build:(mask&8!=0).then_some(BuildFilter::Number(build)),
            table:(mask&16!=0).then(||"SpellName".into()),..Default::default()
        };
        let text=format!("enus {push} {record} {build} spellname []");
        if let Some(needle)=filters.effective_search() {
            prop_assert!(text.contains(&needle.to_ascii_lowercase()));
            prop_assert!(!needle.contains('-'));
        }
    }

    #[test]
    fn wago_consecutive_pages_preserve_static_provider_order(ids in prop::collection::btree_set(any::<u64>(),1..45), size in 1usize..10) {
        use serde_json::json;
        let ids:Vec<_>=ids.into_iter().collect();
        let read=|size:usize| {
            let last=ids.len().div_ceil(size);
            ids.chunks(size).enumerate().flat_map(|(i,chunk)| {
                let data:Vec<_>=chunk.iter().map(|id|json!({"id":id,"push_id":1,"record_id":5,"status":1,"build":7,"table_name":"T","created_at":"2026-12-01 12:00:00","data":null})).collect();
                let page=json!({"component":"Hotfixes","props":{"hotfixes":{"data":data, "per_page":size,"current_page":i+1,"last_page":last,"total":ids.len(),"next_page_url":(i+1<last).then(||format!("/hotfixes?page={}",i+2))}}});
                let html=format!("<div id='app' data-page='{page}'>");
                lychee_data::wago::parse_page(&html,"https://wago.tools",None).unwrap().data.into_iter().map(|r|r.id)
            }).collect::<Vec<_>>()
        };
        prop_assert_eq!(read(size),read(ids.len()));
        prop_assert_eq!(read(size),ids);
    }
}

fn definition() -> dbd::Definition {
    dbd::parse(DBD)
        .unwrap()
        .select(Some(1), None)
        .unwrap()
        .clone()
}

// A one-section WDC3 with two inline u32 columns and no compression or string data.
fn wdc3(rows: &BTreeMap<u32, u32>) -> Bytes {
    const RECORD_START: u32 = 72 + 40 + 2 * 4;
    let mut bytes = vec![0; RECORD_START as usize];
    bytes[..4].copy_from_slice(b"WDC3");
    for (offset, value) in [
        (4, rows.len() as u32),
        (8, 2),
        (12, 8),
        (24, 1),
        (44, 2),
        (68, 1),
        (80, RECORD_START),
        (84, rows.len() as u32),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[118..120].copy_from_slice(&4_u16.to_le_bytes()); // second column's byte offset
    for (id, value) in rows {
        bytes.extend(id.to_le_bytes());
        bytes.extend(value.to_le_bytes());
    }
    bytes.into()
}

fn entry(id: u32, push: i32, status: Status, value: u32) -> Entry {
    let payload = if status == Status::Valid {
        Bytes::from([id.to_le_bytes(), value.to_le_bytes()].concat())
    } else {
        Bytes::new()
    };
    Entry {
        push,
        table_hash: 0,
        record_id: id,
        region: None,
        unique: None,
        status,
        payload,
    }
}

#[test]
fn two_push_histories_match_reference_rows_and_order() {
    let statuses = [Status::Valid, Status::Removed, Status::NotPublic];
    for id in [1, 3, u32::MAX] {
        for present in [false, true] {
            let mut base = BTreeMap::from([(2, 12), (4, 14)]);
            if present {
                base.insert(id, 10);
            }
            let mut table = db2::parse(wdc3(&base)).unwrap().bind(definition()).unwrap();
            let base_rows: Vec<_> = base
                .keys()
                .map(|&id| {
                    let id = u64::from(id);
                    (id, table.row(id, false).unwrap().unwrap())
                })
                .collect();

            for first in statuses {
                for second in statuses {
                    // Capture order is reversed so only push order yields the reference state.
                    let capture = Cache {
                        version: 9,
                        layout: 9,
                        build: 1,
                        entries: vec![entry(id, 2, second, 22), entry(id, 1, first, 21)].into(),
                    };
                    let mut expected = base.clone();
                    for (status, value) in [(first, 21), (second, 22)] {
                        match status {
                            Status::Valid => {
                                expected.insert(id, value);
                            }
                            Status::Removed => {
                                expected.remove(&id);
                            }
                            Status::NotPublic => {}
                            Status::Other(_) => unreachable!(),
                        }
                    }
                    let expected: Vec<_> = expected
                        .into_iter()
                        .map(|(id, v)| (u64::from(id), u64::from(v)))
                        .collect();
                    let overlay = capture.overlay(0, table.definition()).unwrap();
                    let merged: Vec<_> = overlay
                        .merge(base_rows.iter().map(|(id, row)| (*id, row)))
                        .map(|(id, row)| (id, row["Value"].as_u64().unwrap()))
                        .collect();
                    assert_eq!(
                        merged, expected,
                        "merge {id} {present} {first:?} {second:?}"
                    );

                    table.set_overlay(overlay);
                    let (batch, _) = table.scan(&db2::Scan::default(), true).unwrap();
                    let ids = batch.column(0).as_primitive::<UInt64Type>();
                    let values = batch.column(1).as_primitive::<UInt64Type>();
                    let actual: Vec<_> = ids
                        .iter()
                        .zip(values)
                        .map(|(id, value)| (id.unwrap(), value.unwrap()))
                        .collect();
                    assert_eq!(actual, expected, "scan {id} {present} {first:?} {second:?}");
                }
            }
        }
    }
}

#[test]
fn subsequent_patches_override_the_captured_snapshot() {
    let schema = definition();
    let mut capture = Cache {
        version: 9,
        layout: 9,
        build: 1,
        entries: vec![
            entry(3, 1, Status::Valid, 30),
            entry(1, 1, Status::Removed, 0),
            entry(2, 1, Status::Valid, 20),
        ]
        .into(),
    };
    let mut overlay = capture.overlay(0, &schema).unwrap();
    capture.entries.clear();
    assert_eq!(capture.overlay(0, &schema).unwrap().ids().count(), 0);
    let original = overlay.clone();
    let replacement = original.get(2).flatten().unwrap().clone();
    overlay.apply(1, Patch::Valid(replacement.clone()));
    overlay.apply(2, Patch::Removed);
    overlay.apply(3, Patch::NotPublic);
    overlay.apply(u64::MAX, Patch::Valid(replacement));
    assert!(overlay.ids().eq([1, 2, 3, u64::MAX]));
    assert_eq!(overlay.get(2), Some(None));
    assert_eq!(original.get(1), Some(None));
    let merged: Vec<_> = overlay
        .merge([])
        .map(|(id, row)| (id, row["Value"].as_u64().unwrap()))
        .collect();
    assert_eq!(merged, [(1, 20), (3, 30), (u64::MAX, 20)]);
}

fn blte_chunk(data: &[u8], mode: u8) -> Vec<u8> {
    let mut payload = vec![mode];
    match mode {
        b'N' => payload.extend_from_slice(data),
        b'Z' => {
            let mut encoder = ZlibEncoder::new(&mut payload, Compression::fast());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap();
        }
        _ => unreachable!(),
    }
    // A single table entry carries the encoded length, decoded length and MD5.
    let mut encoded = b"BLTE\x00\x00\x00\x24\x0f\x00\x00\x01".to_vec();
    encoded.extend((payload.len() as u32).to_be_bytes());
    encoded.extend((data.len() as u32).to_be_bytes());
    encoded.extend(Md5::digest(&payload));
    encoded.extend(payload);
    encoded
}

proptest! {
    #![proptest_config(ProptestConfig {
        rng_seed: RngSeed::Fixed(7202),
        failure_persistence: None,
        ..ProptestConfig::with_cases(96)
    })]

    #[test]
    fn blte_chunk_round_trips_and_checks_its_digest_and_extent(
        data in prop::collection::vec(any::<u8>(), 0..512),
        digest_byte in 0..16usize, cut in any::<usize>(),
    ) {
        for &mode in b"NZ" {
            let mut frame = blte_chunk(&data, mode);
            let keys = Keyset::default();
            let decoded = blte::decode(Bytes::copy_from_slice(&frame), &keys, data.len()).unwrap();
            prop_assert_eq!(&decoded[..], data.as_slice());
            let cut = cut % frame.len();
            for end in [cut, frame.len() - 1] {
                prop_assert!(blte::decode(Bytes::copy_from_slice(&frame[..end]), &keys, data.len()).is_err());
            }
            frame[20 + digest_byte] ^= 1;
            let result = blte::decode(frame.into(), &keys, data.len());
            prop_assert!(matches!(result, Err(Error::Invalid("BLTE frame checksum"))), "{result:?}");
        }
    }

    #[test]
    fn blte_available_matches_chunk_provenance_and_budget(
        chunks in prop::collection::vec((1usize..32, any::<bool>(), any::<bool>(), any::<u8>()), 2..5),
    ) {
        let count = chunks.len() as u32;
        let mut header = b"BLTE".to_vec();
        header.extend((12 + 24 * count).to_be_bytes());
        header.extend((0x0f00_0000 | count).to_be_bytes());
        let mut encoded = Vec::new();
        let mut expected = Vec::new();
        let mut gaps = Vec::new();
        for (i, &(n, encrypted, checked, value)) in chunks.iter().enumerate() {
            let key = (i + 1) as u64;
            let chunk = if encrypted {
                gaps.push(blte::Gap { bytes: expected.len()..expected.len() + n, key });
                expected.resize(expected.len() + n, 0);
                [b"E\x08", key.to_le_bytes().as_slice(), b"\x04\0\0\0\0Sx"].concat()
            } else {
                expected.resize(expected.len() + n, value);
                [b"N".as_slice(), &vec![value; n]].concat()
            };
            header.extend((chunk.len() as u32).to_be_bytes());
            header.extend((n as u32).to_be_bytes());
            header.extend(if checked { <[u8;16]>::from(Md5::digest(&chunk)) } else { [0;16] });
            encoded.extend(chunk);
        }
        header.extend(encoded);
        let input = Bytes::from(header);
        let keys = Keyset::default();
        let size = expected.len();
        prop_assert!(blte::decode_available(input.clone(), &keys, size - 1).is_err());
        let strict = blte::decode(input.clone(), &keys, size);
        if gaps.is_empty() {
            prop_assert_eq!(strict.unwrap(), expected.as_slice());
        } else {
            prop_assert!(matches!(strict, Err(Error::MissingKey(_))));
        }
        let partial = blte::decode_available(input, &keys, size);
        if gaps.is_empty() || chunks.iter().all(|chunk| chunk.2) {
            let (bytes, actual_gaps) = partial.unwrap();
            prop_assert_eq!(bytes.as_ref(), expected);
            prop_assert_eq!(actual_gaps, gaps);
        } else {
            prop_assert!(matches!(partial, Err(Error::Invalid(_))));
        }
    }

    #[test]
    fn blte_nested_output_respects_depth_and_byte_limits(
        data in prop::collection::vec(any::<u8>(), 1..48), depth in 0..12usize,
    ) {
        let mut frame = blte_chunk(&data, b'N');
        for _ in 0..depth {
            frame = [b"BLTE\0\0\0\0F".as_slice(), &frame].concat();
        }
        let bytes = Bytes::from(frame);
        let keys = Keyset::default();
        prop_assert!(blte::decode_available(bytes.clone(), &keys, data.len()-1).is_err());
        let result = blte::decode_available(bytes, &keys, data.len());
        if depth <= 8 {
            let (decoded, gaps) = result.unwrap();
            prop_assert_eq!(decoded.as_ref(), data);
            prop_assert!(gaps.is_empty());
        } else {
            prop_assert!(matches!(result, Err(Error::Limit("BLTE recursion"))));
        }
    }

    #[test]
    fn blte_and_tact_handle_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..384)) {
        let keys = Keyset::default();
        let _ = blte::decode(Bytes::copy_from_slice(&bytes), &keys, 512);
        // Supply the container prefix too, so samples reach binary fields and the TACT cursor.
        for &mode in b"E4SZF" {
            let mut encoded = b"BLTE\0\0\0\0".to_vec();
            encoded.push(mode);
            encoded.extend(&bytes);
            let _ = blte::decode(encoded.into(), &keys, 512);
        }
        let text = String::from_utf8_lossy(&bytes);
        let _ = Keyset::from_wow_text(&text);
        let _ = Keyset::from_json(&text);
        let mut keys = Keyset::default();
        let _ = keys.add("0000000000000001", &text);
    }

    #[test]
    fn db2_dbd_and_listfile_handle_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..384)) {
        let _ = db2::parse(Bytes::copy_from_slice(&bytes));
        for magic in [b"WDC3", b"WDC4", b"WDC5"] {
            let _ = db2::parse([magic.as_slice(), &bytes].concat().into());
        }
        let text = String::from_utf8_lossy(&bytes);
        let _ = dbd::parse(&text);
        let _ = dbd::parse(&format!("COLUMNS\nuint ID\nLAYOUT 00000001\n{text}"));
        let limits = Limits::default();
        for format in [Format::CommunityCsv, Format::WowexportText] {
            let _ = Listfile::parse_text(format, &bytes, &limits);
        }
        let mut components: BTreeMap<_, _> = Listfile::binary_components()
            .map(|name| (name.to_owned(), bytes.as_slice())).collect();
        let _ = Listfile::parse_binary(&components, &limits);
        // A valid index directs the binary string reader to offset zero in the arbitrary pool.
        let index = [0, 0, 0, 1, 0, 0, 0, 0, 0];
        components.insert("listfile-id-index.dat".into(), &index);
        let _ = Listfile::parse_binary(&components, &limits);
    }

    #[test]
    fn listfile_orders_ids_and_deduplicates_normalized_pairs(
        ids in prop::collection::vec(1u32..32, 1..48),
        extra_alias in any::<bool>(),
    ) {
        use std::fmt::Write;
        let mut input = String::new();
        let mut expected = BTreeSet::new();
        for id in ids {
            writeln!(input, "{id};Art\\{id}.BLP\n{id};art/{id}.blp").unwrap();
            expected.insert((id, format!("art/{id}.blp")));
            if extra_alias {
                writeln!(input, "{id};alias/{id}.blp").unwrap();
                expected.insert((id, format!("alias/{id}.blp")));
            }
        }
        let expected: Vec<_> = expected.into_iter().collect();
        for format in [Format::CommunityCsv, Format::WowexportText] {
            let list = Listfile::parse_text(format, input.as_bytes(), &Limits::default()).unwrap();
            let found = list.search(&Query { limit: usize::MAX, ..Default::default() });
            let actual: Vec<_> = found.entries.into_iter().map(|e| (e.id, e.path)).collect();
            prop_assert_eq!(&actual, &expected);
        }
    }
}

#[test]
fn hexadecimal_keys_reject_a_leading_plus_in_any_byte() {
    for index in 0..16 {
        let mut bad = "01".repeat(16);
        bad.replace_range(index * 2..index * 2 + 1, "+");
        assert!(lychee_data::cdn::parse_key(&bad).is_err());
        assert!(Keyset::default().add("0000000000000001", &bad).is_err());
        if index < 8 {
            assert!(Keyset::default().add(&bad[..16], &"01".repeat(16)).is_err());
        }
        let info = serde_json::json!({"product":"wow", "region":"us", "version":"", "build_key":bad,
            "cdn_key":"00000000000000000000000000000000", "cdn_path":"", "cdn_hosts":[]});
        assert!(serde_json::from_value::<lychee_data::casc::BuildInfo>(info).is_err());
    }
}

#[tokio::test]
async fn sql_writes_are_rejected_before_any_table_is_opened() {
    let mut catalog = graph::Catalog::default();
    catalog
        .register("records", definition(), || {
            panic!("write statement opened records")
        })
        .unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    let query = |text: &str| sql::Query {
        text: text.into(),
        ..Default::default()
    };
    assert!(engine.query(&query("SELECT 1")).await.is_ok());
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("copy.csv");
    let copy = format!(
        "COPY records TO '{}'",
        output.to_string_lossy().replace('\'', "''")
    );
    for text in [
        "INSERT INTO records (ID) VALUES (1)",
        "UPDATE records SET Value = 2 WHERE ID = 1",
        "DELETE FROM records WHERE ID = 1",
        "DROP TABLE records",
        "CREATE TABLE new_records (ID INT)",
        "ALTER TABLE records ADD COLUMN extra INT",
        &copy,
    ] {
        let result = engine.query(&query(text)).await;
        assert!(
            matches!(
                result,
                Err(Error::Unsupported(
                    "SQL other than SELECT or EXPLAIN SELECT"
                ))
            ),
            "{text}: {result:?}"
        );
    }
    assert!(!output.exists());
}
