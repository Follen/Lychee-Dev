use bytes::Bytes;
use lychee_data::{
    asset,
    casc::{Data, FileSelection, Local},
    cdn::{Cdn, Region},
    db2::{self, Scan},
    dbd,
    graph::{Catalog, EntityQuery},
    hotfix, sql,
    tact::Keyset,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const DBD_REVISION: &str = "9ef0a7950b2ec07be100c9ecba915b58c22fe956";
const CLASS: u32 = 1_361_031;
const SPECIALIZATION: u32 = 1_343_390;
const SPELL_NAME: u32 = 1_990_283;
const MAX_BYTES: usize = 512 << 20;

fn install() -> PathBuf {
    std::env::var_os("LYCHEE_TEST_WOW_ROOT").map_or_else(
        || PathBuf::from(r"D:\Game\World of Warcraft\_retail_"),
        PathBuf::from,
    )
}

async fn load_table(source: &Data<Local>, name: &str, id: u32, build: &str) -> db2::Table {
    let selection = FileSelection {
        locale_mask: 0x40,
        ..FileSelection::default()
    };
    let binary = source
        .db2(id, selection)
        .await
        .unwrap_or_else(|err| panic!("{name} #{id}: {err}"));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let url = format!(
        "https://raw.githubusercontent.com/wowdev/WoWDBDefs/{DBD_REVISION}/definitions/{name}.dbd"
    );
    let mut attempts = 0;
    let dbd = loop {
        attempts += 1;
        match client
            .get(&url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        {
            Ok(response) => break response.text().await.unwrap(),
            Err(error) if attempts < 3 && (error.is_connect() || error.is_timeout()) => continue,
            Err(error) => panic!("pinned {name}.dbd after {attempts} attempt(s): {error}"),
        }
    };
    let dbd = dbd::parse(&dbd).unwrap_or_else(|err| panic!("{name} definitions: {err}"));
    let definition = dbd
        .select(Some(binary.metadata().layout_hash), Some(build))
        .unwrap_or_else(|err| {
            panic!(
                "{name} {:08X}, {build}: {err}",
                binary.metadata().layout_hash
            )
        });
    binary
        .bind(definition.clone())
        .unwrap_or_else(|err| panic!("{name}: {err}"))
}

#[tokio::test]
#[ignore = "requires an installed Retail CASC and a reachable pinned WoWDBDefs revision"]
async fn local_retail_casc_arrow_sql_graph_png_and_cache() {
    let start = Instant::now();
    let install = install();
    let local = Local::open(&install, "wow").unwrap();
    let info = local.info().clone();
    let blocked = local.root().to_owned();
    let config = local.build_config().unwrap();
    assert!(!local.cdn_config().unwrap().is_empty());
    let cas = Data::open(local, &config, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    eprintln!(
        "{} {} local config + CASC encoding/root in {:.2?}",
        info.region,
        info.version,
        start.elapsed()
    );
    let classes = load_table(&cas, "ChrClasses", CLASS, &info.version).await;
    let specializations =
        load_table(&cas, "ChrSpecialization", SPECIALIZATION, &info.version).await;
    let row = classes.row(1, false).unwrap().unwrap();
    assert_eq!(row["ID"], 1);
    let column = classes.definition().column("Name_lang").unwrap();
    let (batch, stats) = classes
        .scan(
            &Scan {
                projection: Some(vec![column]),
                ids: Some(vec![1]),
                limit: Some(1),
            },
            false,
        )
        .unwrap();
    assert_eq!(batch.num_rows(), 1);
    assert_eq!(stats.cells, 1);
    let smoke = classes.inspect(false).unwrap();
    assert_eq!(smoke.sample.len(), 2);
    let mut catalog = Catalog::default();
    catalog.insert("ChrClasses", classes).unwrap();
    catalog
        .insert("ChrSpecialization", specializations)
        .unwrap();
    let catalog = Arc::new(catalog);
    let engine = sql::Engine::new(Arc::clone(&catalog));
    let result = engine.query(&sql::Query {
        text: "SELECT c.ID, s.Name_lang FROM static.ChrClasses c JOIN static.ChrSpecialization s ON c.ID=s.ClassID WHERE c.ID=1 ORDER BY s.Name_lang LIMIT 4".into(),
        ..Default::default()
    }).await.unwrap();
    let grouped = engine.query(&sql::Query {
        text: "WITH chosen AS (SELECT ID FROM static.ChrClasses WHERE ID = $class) SELECT s.ClassID, COUNT(*) AS specs FROM static.ChrSpecialization s JOIN chosen c ON c.ID=s.ClassID GROUP BY s.ClassID".into(),
        parameters: std::collections::BTreeMap::from([("class".into(),serde_json::json!(1))]),
        ..Default::default()
    }).await.unwrap();
    let count = grouped.batches[0]
        .column(1)
        .as_any()
        .downcast_ref::<arrow::array::Int64Array>()
        .unwrap()
        .value(0);
    let rows = result.batches.iter().map(|b| b.num_rows()).sum::<usize>();
    assert_eq!(count as usize, rows);
    assert!(rows > 0);
    let graph = catalog
        .expand_entity("ChrClasses", &EntityQuery::Id(1), 1, false)
        .unwrap();
    let linked = graph.entities[0]
        .links
        .iter()
        .find(|link| {
            link.hop.table == "chrspecialization"
                && link.hop.direction == lychee_data::graph::Direction::Incoming
        })
        .unwrap();
    assert_eq!(linked.entities.len(), rows);
    assert!(
        linked
            .entities
            .iter()
            .all(|spec| spec.fields["ClassID"] == 1)
    );

    let icon = u32::try_from(row["IconFileDataID"].as_u64().unwrap()).unwrap();
    let texture = cas
        .file(icon, FileSelection::default())
        .await
        .unwrap_or_else(|err| panic!("icon #{icon}: {err}"));
    let texture = asset::decode_blp2(&texture, &Default::default()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let file = asset::export_texture(
        &texture,
        asset::ImageFormat::Png,
        &temp.path().join("chr-class.png"),
        std::slice::from_ref(&blocked),
    )
    .unwrap();
    let webp = asset::export_texture(
        &texture,
        asset::ImageFormat::Webp,
        &temp.path().join("chr-class.webp"),
        std::slice::from_ref(&blocked),
    )
    .unwrap();
    assert_eq!(
        image::open(webp).unwrap().into_rgba8().into_raw(),
        texture.rgba
    );
    let readback = image::open(file).unwrap().to_rgba8();
    assert_eq!(readback.into_raw(), texture.rgba);
    eprintln!(
        "real DB2 {:?}, Arrow cells {}, SQL rows {rows}, graph linked {}, BLP2 #{icon} {}x{} verified in {:.2?}",
        smoke
            .sample
            .iter()
            .map(|row| &row["ID"])
            .collect::<Vec<_>>(),
        stats.cells,
        linked.entities.len(),
        texture.width,
        texture.height,
        start.elapsed()
    );

    let cache_path = install.join("Cache/ADB/zhCN/DBCache.bin");
    if cache_path.is_file() {
        let bytes = Bytes::from(std::fs::read(cache_path).unwrap());
        let cache = hotfix::parse_dbcache(bytes).unwrap();
        eprintln!(
            "real DBCache v{} layout {} build {} ({} records)",
            cache.version,
            cache.layout,
            cache.build,
            cache.entries.len()
        );
        let mut table = load_table(&cas, "SpellName", SPELL_NAME, &info.version).await;
        let build_number = info
            .version
            .rsplit('.')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert_eq!(cache.build, build_number);
        let hash = table.metadata().table_hash;
        table.set_overlay(cache.overlay(hash, table.definition()).unwrap());
        let field = table
            .definition()
            .fields
            .iter()
            .find(|field| matches!(field.kind, dbd::Kind::Locstring | dbd::Kind::String))
            .unwrap()
            .name
            .clone();
        let mut entries: Vec<_> = cache
            .entries
            .iter()
            .filter(|entry| entry.table_hash == hash)
            .collect();
        entries.sort_by_key(|entry| entry.push);
        let mut oracle = std::collections::BTreeMap::new();
        for entry in entries {
            match entry.status {
                hotfix::Status::Valid => {
                    let text =
                        std::str::from_utf8(entry.payload.strip_suffix(&[0]).unwrap()).unwrap();
                    oracle.insert(entry.record_id, Some(text));
                }
                hotfix::Status::Removed => {
                    oracle.insert(entry.record_id, None);
                }
                _ => {}
            }
        }
        let tested = oracle.len();
        assert!(tested >= 12);
        let mut changed = 0;
        for (id, expected) in oracle {
            let effective = table.row(u64::from(id), true).unwrap();
            changed += usize::from(effective != table.row(u64::from(id), false).unwrap());
            match expected {
                Some(text) => assert_eq!(effective.unwrap()[&field], text, "SpellName {id}"),
                None => assert!(effective.is_none(), "SpellName tombstone {id}"),
            }
        }
        eprintln!(
            "real SpellName hotfix terminal rows {tested}, changed {changed}, total {:.2?}",
            start.elapsed()
        );
    }
}

#[tokio::test]
#[ignore = "requires Blizzard regional endpoint and live CN CDN"]
async fn cn_version_config_and_live_blte_range() {
    let start = Instant::now();
    let source = Cdn::discover(Region::Cn, "wow").await.unwrap();
    let build = source.build_config().await.unwrap();
    let encoding_len = build.encoding_bytes;
    let version = source.info().version.clone();
    let cas = Data::open(source, &build, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    let table = cas
        .db2(
            CLASS,
            FileSelection {
                locale_mask: 0x40,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(table.metadata().row_count > 0);
    let icon = cas.file(626_008, FileSelection::default()).await.unwrap();
    assert_eq!(
        asset::decode_blp2(&icon, &Default::default())
            .unwrap()
            .width,
        64
    );
    eprintln!(
        "CN CDN verified ChrClasses WDC{} ({} physical rows) and BLP2 #626008",
        table.metadata().version,
        table.metadata().row_count
    );
    eprintln!(
        "CN live CDN {} encoding object decoded {} bytes in {:.2?}",
        version,
        encoding_len,
        start.elapsed()
    );
}
