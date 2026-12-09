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

async fn fetch_dbd(name: &str) -> dbd::Document {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let url = format!(
        "https://raw.githubusercontent.com/wowdev/WoWDBDefs/{DBD_REVISION}/definitions/{name}.dbd"
    );
    let mut attempts = 0;
    let text = loop {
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
    dbd::parse(&text).unwrap_or_else(|err| panic!("{name} definitions: {err}"))
}

async fn load_table(source: &Data<Local>, name: &str, id: u32, build: &str) -> db2::Table {
    let binary = source
        .db2(id, FileSelection::default())
        .await
        .unwrap_or_else(|err| panic!("{name} #{id}: {err}"));
    let dbd = fetch_dbd(name).await;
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
    let full_specs: std::collections::BTreeMap<u64, &lychee_data::graph::Entity> = graph.entities
        [0]
    .links
    .iter()
    .flat_map(|link| link.entities.iter())
    .filter(|entity| entity.table == "chrspecialization" && !entity.ref_only)
    .map(|entity| (entity.id, entity))
    .collect();
    assert!(linked.entities.iter().all(|spec| {
        if spec.ref_only {
            spec.fields.is_empty()
                && full_specs
                    .get(&spec.id)
                    .is_some_and(|full| full.fields["ClassID"] == 1)
        } else {
            spec.fields["ClassID"] == 1
        }
    }));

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
#[ignore = "requires Blizzard regional endpoint and live CN/US CDN"]
async fn cn_version_config_and_live_blte_range() {
    let cache = tempfile::tempdir().unwrap();
    let dbd = fetch_dbd("ChrClasses").await;

    let start = Instant::now();
    let source = Cdn::discover_with_cache(Region::Cn, "wow", Some(cache.path().to_path_buf()))
        .await
        .unwrap();
    let info = source.info().clone();
    let build = source.build_config().await.unwrap();
    let encoding_len = build.encoding_bytes;
    let version = info.version.clone();
    let cas = Data::open(source, &build, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    let table = cas.db2(CLASS, FileSelection::default()).await.unwrap();
    assert!(table.metadata().row_count > 0);
    let def = dbd
        .select(Some(table.metadata().layout_hash), Some(&version))
        .unwrap()
        .clone();
    let bound = table.bind(def).unwrap();
    let mage_cn = bound.row(8, false).unwrap().unwrap();
    assert_eq!(mage_cn["Name_lang"], "法师");

    let icon = cas.file(626_008, FileSelection::default()).await.unwrap();
    assert_eq!(
        asset::decode_blp2(&icon, &Default::default())
            .unwrap()
            .width,
        64
    );
    let cold = start.elapsed();

    // Repeat open + DB2 fetch with unreachable CDN host proves 100% disk-cache hit (0 network I/O).
    let warm_start = Instant::now();
    let mut offline_info = info.clone();
    offline_info.cdn_hosts = vec!["127.0.0.1".into()];
    let cached_source = Cdn::open_with_cache(offline_info, Some(cache.path().to_path_buf()))
        .await
        .unwrap();
    let cached_build = cached_source.build_config().await.unwrap();
    let cached_cas = Data::open(cached_source, &cached_build, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    let cached_table = cached_cas
        .db2(CLASS, FileSelection::default())
        .await
        .unwrap();
    assert!(cached_table.metadata().row_count > 0);
    let warm = warm_start.elapsed();
    assert!(
        warm < cold,
        "expected cached CDN repeat read ({warm:.2?}) to beat cold network read ({cold:.2?})"
    );
    eprintln!(
        "CN CDN verified ChrClasses#8={} (cold {cold:.2?}, warm offline-cached {warm:.2?}, encoding {encoding_len} bytes)",
        mage_cn["Name_lang"]
    );

    // US CDN default locale must resolve enUS ("Mage"), never Korean.
    let us_start = Instant::now();
    let us_source = Cdn::discover_with_cache(Region::Us, "wow", Some(cache.path().to_path_buf()))
        .await
        .unwrap();
    let us_version = us_source.info().version.clone();
    let us_build = us_source.build_config().await.unwrap();
    let t_cfg = us_start.elapsed();
    let us_cas = Data::open(us_source, &us_build, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    let t_open = us_start.elapsed();
    let us_table = us_cas.db2(CLASS, FileSelection::default()).await.unwrap();
    let t_db2 = us_start.elapsed();
    let us_def = dbd
        .select(Some(us_table.metadata().layout_hash), Some(&us_version))
        .unwrap()
        .clone();
    let us_bound = us_table.bind(us_def).unwrap();
    let mage_us = us_bound.row(8, false).unwrap().unwrap();
    assert_eq!(mage_us["Name_lang"], "Mage");
    eprintln!(
        "US CDN ({us_version}) verified ChrClasses#8={} (cfg {t_cfg:.2?}, open {t_open:.2?}, db2 {t_db2:.2?})",
        mage_us["Name_lang"]
    );
}

#[tokio::test]
#[ignore = "requires local WoW Retail/Classic Era/Anniversary installations"]
async fn real_client_wave1_regressions() {
    let root = install();
    // 1. Mount.db2 (FID 921760) on classic-era and anniversary must parse cleanly (0 rows).
    for product in ["wow_classic_era", "wow_anniversary"] {
        let local = Local::open(&root, product).unwrap();
        let cfg = local.build_config().unwrap();
        let cas = Data::open(local, &cfg, Keyset::default(), MAX_BYTES)
            .await
            .unwrap();
        let mount = cas.db2(921_760, FileSelection::default()).await.unwrap();
        assert_eq!(mount.metadata().row_count, 0, "{product} Mount.db2");
    }

    // 2. Retail FID 7702507 (mdn_1210_urf_640.avi): sparse unfetched local chunks report Missing (not invalid checksum).
    let local = Local::open(&root, "wow").unwrap();
    let info = local.info().clone();
    let cfg = local.build_config().unwrap();
    let cas = Data::open(local, &cfg, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    match cas.file(7_702_507, FileSelection::default()).await {
        Ok(avi) => {
            let demux = asset::demux_avi(avi, &Default::default()).unwrap();
            assert!(!demux.frames.is_empty());
            eprintln!(
                "Retail FID 7702507 decoded locally: {} frames",
                demux.frames.len()
            );
        }
        Err(lychee_data::Error::Missing(msg)) => {
            eprintln!("Retail FID 7702507 cleanly reported unfetched local payload: {msg}");
        }
        Err(other) => panic!("unexpected FID 7702507 error: {other}"),
    }

    // 3. Retail SpellName metadata.row_count matches SQL scan rows and JSON metadata is compact.
    let spell_name = load_table(&cas, "SpellName", SPELL_NAME, &info.version).await;
    let meta_json = serde_json::to_string(spell_name.metadata()).unwrap();
    assert!(
        meta_json.len() < 4096,
        "SpellName metadata JSON should stay compact, got {} bytes",
        meta_json.len()
    );
    let expected_rows = spell_name.metadata().row_count;
    assert!(expected_rows >= spell_name.metadata().physical_row_count);
    let mut catalog = Catalog::default();
    catalog.insert("SpellName", spell_name).unwrap();
    let engine = sql::Engine::new(Arc::new(catalog));
    let out = engine
        .query(&sql::Query {
            text: "SELECT (SELECT COUNT(*) FROM SpellName) AS total".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let total = out.batches[0]
        .column(0)
        .as_any()
        .downcast_ref::<arrow::array::Int64Array>()
        .unwrap()
        .value(0) as usize;
    assert_eq!(total, expected_rows);
    assert_eq!(out.scans[0].rows, expected_rows);
    eprintln!(
        "Retail SpellName verified: logical rows={expected_rows}, metadata JSON={} bytes",
        meta_json.len()
    );
}

#[tokio::test]
#[ignore = "requires installed Retail CASC and LYCHEE_TEST_DBD_DIR"]
async fn retail_transmog_join() {
    let local = Local::open(&install(), "wow").unwrap();
    let build = local.info().version.clone();
    let cfg = local.build_config().unwrap();
    let keys = match std::env::var_os("LYCHEE_TEST_TACT_KEYS") {
        Some(path) => Keyset::from_wow_text(&std::fs::read_to_string(path).unwrap()).unwrap(),
        None => Keyset::default(),
    };
    let data = Data::open(local, &cfg, keys, MAX_BYTES).await.unwrap();
    let definitions = PathBuf::from(std::env::var_os("LYCHEE_TEST_DBD_DIR").unwrap());
    let table = async |name: &str, fdid| {
        let bin = data.db2(fdid, FileSelection::default()).await.unwrap();
        let doc =
            dbd::parse(&std::fs::read_to_string(definitions.join(format!("{name}.dbd"))).unwrap())
                .unwrap();
        let def = doc
            .select(Some(bin.metadata().layout_hash), Some(&build))
            .unwrap();
        bin.bind(def.clone()).unwrap()
    };
    let members = table("TransmogSetItem", 1376212).await;
    let source = members.row(101116, false).unwrap().unwrap();
    let copy = members.row(104768, false).unwrap().unwrap();
    assert_eq!(source["TransmogSetID"], copy["TransmogSetID"]);
    assert_eq!(
        source["ItemModifiedAppearanceID"],
        copy["ItemModifiedAppearanceID"]
    );
    let set_id = copy["TransmogSetID"].as_u64().unwrap();
    let appearance_id = copy["ItemModifiedAppearanceID"].as_u64().unwrap();
    let set = table("TransmogSet", 1376213)
        .await
        .row(set_id, false)
        .unwrap()
        .unwrap();
    let appearance = table("ItemModifiedAppearance", 982457)
        .await
        .row(appearance_id, false)
        .unwrap()
        .unwrap();
    let item_id = appearance["ItemID"].as_u64().unwrap();
    let item = table("ItemSparse", 1572924)
        .await
        .row(item_id, false)
        .unwrap()
        .unwrap();
    assert_eq!(set["ID"], set_id);
    assert_eq!(item["ID"], item_id);
    eprintln!(
        "{build}: {} available rows, {} copies, {} encrypted rows; set {} {} -> member 104768 -> appearance {} -> item {} {}",
        members.metadata().row_count,
        members.metadata().copy_row_count,
        members.metadata().gap_summary.encrypted_rows,
        set_id,
        set["Name_lang"],
        appearance_id,
        item_id,
        item["Display_lang"]
    );
}

#[tokio::test]
#[ignore = "requires live US version and CDN endpoints"]
async fn us_pinned_transmog() {
    let cache = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let dir = || Some(cache.path().to_owned());
    let live = Cdn::discover_with_cache(Region::Us, "wow", dir())
        .await
        .unwrap();
    let info = live.info();
    for (build, cdn) in [(Some(info.build_key), None), (None, Some(info.cdn_key))] {
        let partial = Cdn::discover_pinned_with_cache(Region::Us, "wow", build, cdn, dir())
            .await
            .unwrap();
        assert_eq!(partial.info(), info);
    }
    let pinned = Cdn::discover_pinned_with_cache(
        Region::Us,
        "wow",
        Some(info.build_key),
        Some(info.cdn_key),
        dir(),
    )
    .await
    .unwrap();
    assert_eq!(pinned.info().build_key, info.build_key);
    assert_eq!(pinned.info().cdn_key, info.cdn_key);
    let build = pinned.build_config().await.unwrap();
    let cas = Data::open(pinned, &build, Keyset::default(), MAX_BYTES)
        .await
        .unwrap();
    let members = cas.db2(1376212, FileSelection::default()).await.unwrap();
    assert!(members.metadata().row_count > 0);
    let paths =
        lychee_data::cdn::collect_cached_build_keys(cache.path(), info.build_key, info.cdn_key)
            .unwrap();
    // Cold cache contains precisely the encoding table, root and requested DB2.
    assert_eq!(paths.iter().filter(|p| p.starts_with("data")).count(), 3);
    eprintln!(
        "US {} {} {}: {} available TransmogSetItem rows, {} retained cache files",
        info.version,
        info.build_key_hex(),
        info.cdn_key_hex(),
        members.metadata().row_count,
        paths.len()
    );
}

#[tokio::test]
#[ignore = "requires an installed retail CASC with GlobalStrings.db2"]
async fn local_global_strings_cold_and_cached() {
    let root = install();
    let cache = tempfile::tempdir().unwrap();
    let load = || lychee_data::remote::load_local_global_strings(&root, "wow", cache.path());
    let names = load().await.unwrap();
    assert!(names.contains("ACCEPT") && names.contains("CANCEL"));
    let file = std::fs::read_dir(cache.path().join("globalstrings"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let stored = std::fs::read_to_string(&file).unwrap();
    assert!(stored.lines().eq(names.iter().map(String::as_str)));
    eprintln!(
        "{} GlobalStrings identifiers, {}",
        names.len(),
        file.file_name().unwrap().to_string_lossy()
    );
    std::fs::write(file, "TEST_CACHE_HIT\n").unwrap();
    assert_eq!(
        load().await.unwrap().into_iter().collect::<Vec<_>>(),
        ["TEST_CACHE_HIT"]
    );
}

#[tokio::test]
#[ignore = "requires local zhCN Retail CASC, its DBCache, and the pinned WoWDBDefs"]
async fn retail_emulate_proj_data() {
    use lychee_data::emulate_proj::{
        ProjectionDb, project_atlas, project_global_colors, project_global_strings,
        project_item_spec_inputs, project_quest_ui_map, project_spell_core,
    };
    let root = install();
    let local = Local::open(&root, "wow").unwrap();
    let build = local.info().version.clone();
    let config = local.build_config().unwrap();
    let cas = Data::open(local, &config, Keyset::default(), MAX_BYTES)
        .await
        .unwrap()
        .with_default_locale(Some(lychee_data::casc::Locale::ZhCn));
    let cache = hotfix::parse_dbcache(
        std::fs::read(root.join("Cache/ADB/zhCN/DBCache.bin"))
            .unwrap()
            .into(),
    )
    .unwrap();
    let current = build
        .rsplit('.')
        .next()
        .and_then(|number| number.parse().ok())
        == Some(cache.build);
    eprintln!(
        "Retail {build}, DBCache {}, applying overlay: {current}",
        cache.build
    );
    let mut db = ProjectionDb::default();
    for (name, id) in [
        ("GlobalColor", 4328468),
        ("GlobalStrings", 1394440),
        ("UiTextureAtlas", 897470),
        ("UiTextureAtlasElement", 1989276),
        ("UiTextureAtlasMember", 897532),
        ("UiTextureAtlasElementSliceData", 5319042),
        ("SpellName", SPELL_NAME),
        ("SpellMisc", 1003144),
        ("SpellEffect", 1140088),
        ("SpellPower", 982806),
        ("Item", 841626),
        ("ItemSparse", 1572924),
        ("GemProperties", 1343604),
        ("ItemSpec", 1135120),
        ("ItemSpecOverride", 1134576),
        ("ChrSpecialization", SPECIALIZATION),
        ("QuestPOIBlob", 1251882),
    ] {
        let mut table = load_table(&cas, name, id, &build).await;
        if current {
            table.set_overlay(
                cache
                    .overlay(table.metadata().table_hash, table.definition())
                    .unwrap_or_else(|err| panic!("{name}: {err}")),
            );
        }
        db.insert(name, table);
    }
    let colors = project_global_colors(&db, true).unwrap();
    let strings = project_global_strings(&db, true).unwrap();
    let atlas = project_atlas(&db, true).unwrap();
    let spells = project_spell_core(&db, true).unwrap();
    let items = project_item_spec_inputs(&db, true).unwrap();
    let quests = project_quest_ui_map(&db, true).unwrap();
    assert!(colors.iter().any(|r| r.base_tag == "WHITE_FONT_COLOR"));
    assert!(strings.get("CANCEL").is_some_and(|s| !s.is_ascii()));
    assert!(!atlas.members.is_empty() && !atlas.elements.is_empty());
    assert!(spells.names.contains_key(&19750));
    assert!(items.items.contains_key(&25));
    assert!(!quests.is_empty());
    eprintln!(
        "{build} zhCN: {} colors, {} strings, {} atlases, {} spell names, {} items, {} quests",
        colors.len(),
        strings.len(),
        atlas.members.len(),
        spells.names.len(),
        items.items.len(),
        quests.len()
    );
}
