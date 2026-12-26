use lychee_core::{default_emulate_cache_dir, resolve_channel};
use lychee_emulate::{
    DataProvenance,
    ports::{AtlasEntry, CVarMetaRecord, DataLookup, DataProvider},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

fn bundled_layout(name: &str) -> Option<&'static str> {
    Some(match name {
        "ChrClasses" => include_str!("layouts/ChrClasses.dbd"),
        "ChrSpecialization" => include_str!("layouts/ChrSpecialization.dbd"),
        "GlobalColor" => include_str!("layouts/GlobalColor.dbd"),
        "GlobalStrings" => include_str!("layouts/GlobalStrings.dbd"),
        "UIScriptedAnimationEffect" => include_str!("layouts/UIScriptedAnimationEffect.dbd"),
        "UiMapXMapArt" => include_str!("layouts/UiMapXMapArt.dbd"),
        "UiMapArtStyleLayer" => include_str!("layouts/UiMapArtStyleLayer.dbd"),
        "CurrencyTypes" => include_str!("layouts/CurrencyTypes.dbd"),
        "UiMapArt" => include_str!("layouts/UiMapArt.dbd"),
        "UiTextureAtlas" => include_str!("layouts/UiTextureAtlas.dbd"),
        "UiTextureAtlasElement" => include_str!("layouts/UiTextureAtlasElement.dbd"),
        "UiTextureAtlasElementSliceData" => {
            include_str!("layouts/UiTextureAtlasElementSliceData.dbd")
        }
        "UiTextureAtlasMember" => include_str!("layouts/UiTextureAtlasMember.dbd"),
        _ => return None,
    })
}
pub(super) const UI_DBDS: &[&str] = &[
    "GlobalColor",
    "GlobalStrings",
    "ChrClasses",
    "ChrSpecialization",
    "UiTextureAtlas",
    "UiTextureAtlasMember",
    "UiTextureAtlasElement",
    "UiTextureAtlasElementSliceData",
];

pub(super) const WORLD_DBDS: &[&str] = &[
    "TraitTree",
    "UiMapFogOfWar",
    "UiMapFogOfWarVisualization",
    "Map",
    "JournalTier",
    "JournalInstance",
    "JournalEncounter",
    "JournalEncounterCreature",
    "JournalEncounterSection",
    "JournalEncounterItem",
    "JournalTierXInstance",
    "MapDifficulty",
    "BattlePetAbility",
    "BattlePetSpeciesXAbility",
    "UiModelScene",
    "UiModelSceneActor",
    "UiModelSceneCamera",
    "ItemClass",
    "ItemSubClass",
    "UiMapXMapArt",
    "UiMapArt",
    "UiMapArtStyleLayer",
    "UiMap",
    "QuestV2",
    "QuestPOIBlob",
    "UIScriptedAnimationEffect",
    "SpellName",
    "SpellMisc",
    "SpellEffect",
    "SpellPower",
    "UiTextureAtlasElement",
];

pub(super) struct CoreUi {
    class_colors: Option<BTreeMap<String, [u8; 3]>>,
    specializations: Option<Arc<[lychee_core::emulate::SpecializationRecord]>>,
    localized_classes: [Option<BTreeMap<String, String>>; 2],
    global_colors: Option<Vec<(String, u32)>>,
    global_strings: Option<Vec<(String, Arc<str>)>>,
    atlas: Option<lychee_data::emulate_proj::Atlas>,
    slices_available: bool,
}

pub(super) struct WorldData {
    maps: Option<BTreeMap<u32, Value>>,
    map_children: BTreeMap<u32, Vec<u32>>,
    item_class_names: Option<lychee_data::emulate_proj::ItemClassNames>,
    model_scenes: Option<BTreeMap<u32, lychee_core::emulate::ModelSceneRecord>>,
    trait_tree_systems: Option<BTreeMap<u32, u32>>,
    fog: Option<lychee_data::emulate_proj::FogOfWarProjection>,
    map_art_ids: Option<BTreeMap<u32, u32>>,
    map_art_layers: Option<BTreeMap<u32, Value>>,
    encounter_journal: Option<Arc<lychee_core::emulate::journal::Catalog>>,
    map_difficulties: Option<BTreeMap<u32, Vec<i32>>>,
    pet_abilities: Option<Arc<lychee_core::emulate::PetAbilityCatalog>>,
    scripted_effects: Option<Value>,
    quest_maps: Option<BTreeMap<u32, u32>>,
    quest_ids: Option<std::collections::BTreeSet<u32>>,
    spell_icons: Option<Vec<(u32, u32)>>,
    spell_names: Option<SpellNames>,
    spell_secrecy: Option<BTreeMap<u32, u32>>,
}

// Spell names dominate this projection. One shared UTF-8 string avoids allocating every
// spell name when an addon asks for just one. Offsets refer to the end of each name.
struct SpellNames {
    index: Vec<(u32, u64)>,
    text: String,
}

impl SpellNames {
    fn from_sorted(names: BTreeMap<u32, impl AsRef<str>>) -> Self {
        let mut text = String::new();
        let index = names
            .into_iter()
            .map(|(id, name)| {
                text.push_str(name.as_ref());
                (id, text.len() as u64)
            })
            .collect();
        Self { index, text }
    }

    fn lookup(&self, id: u32) -> Option<Arc<str>> {
        let i = self.index.binary_search_by_key(&id, |row| row.0).ok()?;
        let start = i.checked_sub(1).map_or(0, |prev| self.index[prev].1);
        self.text
            .get(usize::try_from(start).ok()?..usize::try_from(self.index[i].1).ok()?)
            .map(Arc::from)
    }
}

/// Lazy, offline-safe `DataProvider` backed by local WoW CASC + cached DBDs via `lychee_data::emulate_proj`.
/// Uses only local data and the command-scoped cache write policy.
pub(super) struct ClientDataProvider {
    assets: OnceLock<Result<lychee_data::casc::Data<lychee_data::casc::Local>, String>>,
    channel: String,
    locale: String,
    root: Option<PathBuf>,
    ui: OnceLock<Result<CoreUi, String>>,
    world: OnceLock<Result<WorldData, String>>,
    items: OnceLock<Result<lychee_data::emulate_proj::ProjectionDb, String>>,
    item_spells: OnceLock<Result<BTreeMap<u32, u32>, String>>,
}

pub(super) fn open_asset_casc(
    root: Option<&Path>,
    channel: &str,
) -> Result<lychee_data::casc::Data<lychee_data::casc::Local>, String> {
    use lychee_data::casc::{Data, Local};
    let root = root.ok_or("local CASC installation unavailable")?;
    let spec = resolve_channel(channel).map_err(|e| e.to_string())?;
    let local = Local::open(root, spec.cdn).map_err(|e| e.to_string())?;
    let config = local.build_config().map_err(|e| e.to_string())?;
    let mut keys = lychee_data::tact::Keyset::default();
    if let Ok(cache) = crate::cache::cache_root() {
        if let Ok(txt) = fs::read_to_string(cache.join("tact/WoW.txt")) {
            lychee_data::remote::merge_wow_text_into(&mut keys, &txt);
        }
        if let Some(txt) =
            lychee_data::remote::read_cached_build_tact_keys(&cache, &local.info().build_key_hex())
        {
            lychee_data::remote::merge_wow_text_into(&mut keys, &txt);
        }
    }
    crate::run(async { Ok(Data::open(local, &config, keys, 512 << 20).await?) })
        .map_err(|e| e.message)
}

impl ClientDataProvider {
    pub(super) fn shared(channel: &str, locale: &str) -> Arc<dyn DataProvider> {
        Arc::new(Self::at(channel, locale, crate::cache::discover_wow_root()))
    }
    pub(super) fn at(channel: &str, locale: &str, root: Option<PathBuf>) -> Self {
        Self {
            assets: OnceLock::new(),
            channel: channel.to_owned(),
            locale: locale.to_owned(),
            root,
            ui: OnceLock::new(),
            world: OnceLock::new(),
            items: OnceLock::new(),
            item_spells: OnceLock::new(),
        }
    }

    pub(super) fn has_root(&self) -> bool {
        self.root.is_some()
    }

    pub(super) fn ui(&self) -> Result<&CoreUi, &str> {
        self.ui
            .get_or_init(|| self.cached_projection("core_ui", UI_DBDS, Self::load_ui))
            .as_ref()
            .map_err(String::as_str)
    }

    pub(super) fn world(&self) -> Result<&WorldData, &str> {
        self.world
            .get_or_init(|| self.cached_projection("world_data", WORLD_DBDS, Self::load_world))
            .as_ref()
            .map_err(String::as_str)
    }

    fn cached_projection<T: Binary>(
        &self,
        group: &str,
        tables: &[&str],
        load: fn(&Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = self.projection_path(group, tables);
        if let Some(cached) = path.as_ref().and_then(|path| read_projection(path)) {
            return Ok(cached);
        }
        let data = load(self)?;
        if !lychee_core::is_read_only_mode()
            && let Some(path) = path
        {
            let mut bytes = Vec::from(&b"LYPROJ02"[..]);
            bytes.extend_from_slice(&[0; 32]);
            data.encode(&mut bytes);
            let digest = projection_digest(&path, &bytes[40..]);
            bytes[8..40].copy_from_slice(digest.as_bytes());
            let _ = write_cache(&path, &bytes);
        }
        Ok(data)
    }

    fn projection_path(&self, group: &str, tables: &[&str]) -> Option<PathBuf> {
        let spec = resolve_channel(&self.channel).ok()?;
        let (root, info) =
            lychee_data::casc::Local::read_build_info(self.root.as_deref()?, spec.cdn).ok()?;
        let shared = crate::cache::cache_root().ok()?;
        let build = info.build_key_hex();
        let locale = lychee_data::casc::Locale::parse(&self.locale)
            .ok()
            .map_or("default", |loc| loc.as_str());
        let mut stamp = blake3::Hasher::new_derive_key(
            "lycheedev emulate projection schema 4 bundled ui layouts",
        );
        stamp.update(root.as_os_str().as_encoded_bytes());
        let hotfix = root
            .join(spec.folder)
            .join("Cache/ADB")
            .join(locale)
            .join("DBCache.bin");
        match fs::File::open(hotfix) {
            Ok(mut file) => {
                stamp.update(&[1]);
                io::copy(&mut file, &mut stamp).ok()?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                stamp.update(&[0]);
            }
            Err(_) => return None,
        }
        for path in [
            root.join("Data/data"),
            shared.join("listfile/db2-ids.json"),
            shared.join("tact/WoW.txt"),
            shared.join(format!("tact/build-{build}.txt")),
        ]
        .into_iter()
        .chain(
            tables
                .iter()
                .map(|name| shared.join("dbd").join(format!("{name}.dbd"))),
        ) {
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let mut file = fs::File::open(&path).ok()?;
                    stamp.update(&[2]);
                    io::copy(&mut file, &mut stamp).ok()?;
                }
                Ok(meta) => {
                    stamp.update(&[1]);
                    stamp.update(&meta.len().to_le_bytes());
                    stamp.update(
                        &meta
                            .modified()
                            .ok()?
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()?
                            .as_nanos()
                            .to_le_bytes(),
                    );
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    stamp.update(&[0]);
                }
                Err(_) => return None,
            }
        }
        Some(default_emulate_cache_dir().ok()?.join("proj").join(format!(
            "{group}-{}-{build}-{locale}-{}.bin",
            spec.id.as_str(),
            stamp.finalize().to_hex()
        )))
    }

    fn load_db(
        &self,
        names: &[&'static str],
    ) -> Result<lychee_data::emulate_proj::ProjectionDb, String> {
        use lychee_data::{
            casc::{FileSelection, Local, Locale},
            dbd,
            emulate_proj::ProjectionDb,
        };

        let Some(wow_root) = self.root.as_ref() else {
            return Err("no local WoW installation configured".to_owned());
        };
        let cache_dir = crate::cache::cache_root().map_err(|e| e.message)?;
        let db2_ids_path = cache_dir.join("listfile").join("db2-ids.json");
        let db2_ids_bytes = fs::read(&db2_ids_path)
            .map_err(|_| "local listfile DB2 index cache is not populated".to_owned())?;
        let db2_ids_json: Value = serde_json::from_slice(&db2_ids_bytes)
            .map_err(|_| "invalid local listfile DB2 index cache".to_owned())?;
        let entries = db2_ids_json
            .get("entries")
            .and_then(Value::as_object)
            .ok_or_else(|| "missing entries in local DB2 index cache".to_owned())?;

        let channel_spec =
            resolve_channel(&self.channel).map_err(|e| format!("unknown channel: {e}"))?;
        let (_, build_info) = Local::read_build_info(wow_root, channel_spec.cdn)
            .map_err(|e| format!("failed to open local CASC: {e}"))?;
        let locale = Locale::parse(&self.locale).ok();
        let hotfix_path = locale.map(|locale| {
            wow_root
                .join(channel_spec.folder)
                .join("Cache/ADB")
                .join(locale.as_str())
                .join("DBCache.bin")
        });
        let hotfix = crate::data::read_hotfix(hotfix_path.as_deref().filter(|path| path.is_file()))
            .map_err(|error| error.message)?
            .filter(|cache| {
                crate::data::validate_hotfix_build(Some(cache), Some(&build_info.version)).is_ok()
            });
        let selection = locale.map(FileSelection::with_locale).unwrap_or_default();
        let dbd_dir = cache_dir.join("dbd");
        let build_ver = build_info.version.clone();

        let mut wanted: Vec<(&str, u32, PathBuf)> = Vec::new();
        for &name in names {
            let dbd_path = dbd_dir.join(format!("{name}.dbd"));
            if !dbd_path.is_file() && bundled_layout(name).is_none() {
                continue;
            }
            if let Some(fdid) = entries
                .get(&name.to_ascii_lowercase())
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            {
                wanted.push((name, fdid, dbd_path));
            }
        }
        if wanted.is_empty() {
            return Err("no cached DBD definitions available for emulate projections".to_owned());
        }

        let data = self
            .assets
            .get_or_init(|| open_asset_casc(Some(wow_root), &self.channel))
            .as_ref()
            .map_err(Clone::clone)?;
        crate::run(async move {
            let mut proj = ProjectionDb::default();
            for (name, fdid, dbd_path) in wanted {
                let Ok(db2) = data.db2(fdid, selection).await else {
                    continue;
                };
                // Pinned WoWDBDefs 9ef0a795 layout hashes allow offline bootstrap on a cold DBD cache.
                let dbd_text = match fs::read_to_string(&dbd_path) {
                    Ok(text) => text,
                    Err(_) => match bundled_layout(name) {
                        Some(layout) => layout.to_owned(),
                        None => continue,
                    },
                };
                let Ok(doc) = dbd::parse(&dbd_text) else {
                    continue;
                };
                let layout = db2.metadata().layout_hash;
                let Ok(def) = doc.select(Some(layout), Some(&build_ver)) else {
                    continue;
                };
                let _ = proj.bind(name, db2, def.clone(), hotfix.as_ref());
            }
            Ok(proj)
        })
        .map_err(|e| e.message)
    }

    fn item_row(&self, table: &'static str, id: u32) -> DataLookup<lychee_data::hotfix::Fields> {
        use lychee_data::emulate_proj::DataLookup as Row;
        let db = match self
            .items
            .get_or_init(|| self.load_db(&["ItemSparse", "Item", "CurrencyTypes"]))
        {
            Ok(db) => db,
            Err(reason) => {
                return DataLookup::Unavailable {
                    reason: reason.clone(),
                };
            }
        };
        match db.lookup_row(table, id, true) {
            Row::Found { value, .. } => DataLookup::Found {
                value,
                provenance: DataProvenance::ClientDb2,
            },
            Row::NotFound => DataLookup::NotFound,
            Row::Unavailable { reason } => DataLookup::Unavailable { reason },
            Row::EncryptedRow { key_id, .. } => DataLookup::EncryptedRow {
                table,
                row_id: id,
                key_id: Some(key_id),
            },
        }
    }
    fn load_ui(&self) -> Result<CoreUi, String> {
        use lychee_data::emulate_proj::{
            project_atlas, project_global_colors, project_global_strings,
        };
        let db = self.load_db(UI_DBDS)?;
        let global_colors = project_global_colors(&db, true).ok().map(|rows| {
            rows.into_iter()
                .map(|r| (r.base_tag, r.packed_color))
                .collect()
        });
        let global_strings = project_global_strings(&db, true).ok().map(|map| {
            map.into_iter()
                .map(|(k, v)| (k, Arc::<str>::from(v)))
                .collect()
        });
        let atlas = project_atlas(&db, true).ok();
        Ok(CoreUi {
            class_colors: proj::project_class_colors(&db).ok(),
            specializations: proj::project_specializations(&db).ok().map(Into::into),
            localized_classes: [false, true]
                .map(|female| proj::project_class_names(&db, female).ok()),
            slices_available: db.table("UiTextureAtlasElementSliceData").is_ok(),
            global_colors,
            global_strings,
            atlas,
        })
    }

    fn load_world(&self) -> Result<WorldData, String> {
        use proj::project_spell_core;
        let db = self.load_db(WORLD_DBDS)?;
        let (spell_names, spell_secrecy) = match project_spell_core(&db, true) {
            Ok(core) => (
                Some(SpellNames::from_sorted(core.names)),
                Some(
                    core.misc
                        .into_iter()
                        .map(|(id, m)| (id, m.spell_aura_secrecy))
                        .collect(),
                ),
            ),
            Err(_) => {
                // Fall back to standalone `SpellName` scan when auxiliary spell tables are uncached.
                let names = db.table("SpellName").ok().and_then(|table| {
                    use arrow::array::Array as _;
                    let (batch, _) = table.scan(&lychee_data::db2::Scan::default(), true).ok()?;
                    let schema = batch.schema();
                    let id_idx = schema.index_of("ID").ok()?;
                    let name_idx = schema.index_of("Name_lang").ok()?;
                    let id_col = batch.column(id_idx);
                    let name_col = batch
                        .column(name_idx)
                        .as_any()
                        .downcast_ref::<arrow::array::StringArray>()?;
                    let mut out = BTreeMap::new();
                    for row in 0..batch.num_rows() {
                        if name_col.is_null(row) {
                            continue;
                        }
                        let id = if let Some(a) =
                            id_col.as_any().downcast_ref::<arrow::array::Int64Array>()
                        {
                            u32::try_from(a.value(row)).ok()
                        } else if let Some(a) =
                            id_col.as_any().downcast_ref::<arrow::array::UInt64Array>()
                        {
                            u32::try_from(a.value(row)).ok()
                        } else {
                            None
                        };
                        if let Some(id) = id {
                            out.insert(id, name_col.value(row));
                        }
                    }
                    Some(SpellNames::from_sorted(out))
                });
                (names, None)
            }
        };

        let maps = proj::project_ui_maps(&db, true).ok();
        let mut map_children = BTreeMap::<u32, Vec<u32>>::new();
        if let Some(rows) = &maps {
            for (&id, row) in rows {
                if let Some(parent) = row["parentMapID"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    && parent != id
                {
                    map_children.entry(parent).or_default().push(id);
                }
            }
        }
        Ok(WorldData {
            item_class_names: proj::project_item_class_names(&db, true).ok(),
            model_scenes: proj::project_model_scenes(&db, true).ok(),
            fog: proj::project_fog_of_war(&db, true).ok(),
            trait_tree_systems: proj::project_trait_tree_systems(&db, true).ok(),
            map_art_ids: proj::project_map_art_ids(&db, true).ok(),
            map_art_layers: proj::project_map_art_layers(&db, true).ok(),
            maps,
            map_children,
            encounter_journal: proj::project_encounter_journal(&db).ok().map(Arc::new),
            map_difficulties: proj::project_map_difficulties(&db).ok(),
            pet_abilities: proj::project_pet_abilities(&db).ok().map(Into::into),
            scripted_effects: proj::project_scripted_effects(&db, true).ok(),
            quest_ids: proj::project_quest_ids(&db, true).ok(),
            spell_icons: proj::project_spell_icons(&db, true)
                .ok()
                .map(|rows| rows.into_iter().collect()),
            quest_maps: proj::project_quest_ui_map(&db, true).ok(),
            spell_names,
            spell_secrecy,
        })
    }
}

fn lookup<T>(value: Option<T>) -> DataLookup<T> {
    value.map_or(DataLookup::NotFound, |value| DataLookup::Found {
        value,
        provenance: DataProvenance::ClientDb2,
    })
}

macro_rules! projected {
    ($group:expr, $field:ident $([$index:expr])?, $reason:literal, |$rows:ident| $value:expr) => {
        match $group.and_then(|tables| tables.$field $([$index])?.as_ref().ok_or($reason)) {
            Ok($rows) => lookup($value),
            Err(reason) => DataLookup::Unavailable {reason: reason.into()},
        }
    };
}

fn by_tag<T: Clone>(rows: &[(String, T)], tag: &str) -> Option<T> {
    let index = rows
        .binary_search_by(|(key, _)| key.as_str().cmp(tag))
        .ok()?;
    Some(rows[index].1.clone())
}
// Some lookup APIs intentionally report the table name even when CASC is unavailable.
macro_rules! table_lookups {
    ($( $method:ident($key:ident: $ty:ty) -> $out:ty,
        $group:ident.$field:ident $(.$nested:ident)?, $missing:literal $(, $fixed:ident)?; )+) => {$(
        fn $method(&self, $key: $ty) -> DataLookup<$out> {
            let group = self.$group();
            $(let group = group.map_err(|$fixed| $missing);)?
            projected!(group, $field, $missing, |table| table $(.$nested)?.get(&$key).cloned())
        }
    )+};
}

macro_rules! table_queries {
    ($($method:ident($($arg:ident: $ty:ty),*) -> $out:ty,
       $group:ident.$field:ident $([$index:expr])?, $missing:literal => |$rows:ident| $result:expr;)+) => {$(
        fn $method(&self, $($arg: $ty),*) -> DataLookup<$out> {
            projected!(self.$group(), $field $([$index])?, $missing, |$rows| $result)
        }
    )+};
}

impl DataProvider for ClientDataProvider {
    fn refresh_for_reload(&self) -> Option<Arc<dyn DataProvider>> {
        Some(Arc::new(Self::at(
            &self.channel,
            &self.locale,
            self.root.clone(),
        )))
    }

    table_queries! {
        encounter_journal() -> Arc<journal::Catalog>, world.encounter_journal,
            "Journal projection unavailable" => |rows| Some(rows.clone());
        pet_abilities() -> Arc<model::PetAbilityCatalog>, world.pet_abilities,
            "BattlePetAbility projection unavailable" => |rows| Some(rows.clone());
        specializations() -> Arc<[model::SpecializationRecord]>, ui.specializations,
            "ChrSpecialization projection unavailable" => |rows| Some(rows.clone());
        localized_classes(female: bool) -> BTreeMap<String, String>, ui.localized_classes[usize::from(female)],
            "ChrClasses projection unavailable" => |rows| Some(rows.clone());
        class_color(class: &str) -> [u8; 3], ui.class_colors,
            "ChrClasses RGB fields unavailable" => |rows| rows.get(class).copied();
        global_string(key: &str) -> Arc<str>, ui.global_strings,
            "GlobalStrings table not bound" => |rows| by_tag(rows, key);
        all_global_strings() -> Vec<(String, Arc<str>)>, ui.global_strings,
            "GlobalStrings table not bound" => |rows| Some(rows.clone());
        global_color(tag: &str) -> u32, ui.global_colors,
            "GlobalColor table not bound" => |rows| by_tag(rows, tag);
        all_global_colors() -> Vec<(String, u32)>, ui.global_colors,
            "GlobalColor table not bound" => |rows| Some(rows.clone());
        map_difficulties(id: u32) -> Vec<i32>, world.map_difficulties,
            "MapDifficulty projection unavailable" => |rows| Some(rows.get(&id).cloned().unwrap_or_default());
        spell_name(id: u32) -> Arc<str>, world.spell_names,
            "SpellName table not bound" => |names| names.lookup(id);
    }

    table_lookups! {
        model_scene(id: u32) -> model::ModelSceneRecord,
            world.model_scenes, "UiModelScene unavailable", _cause;
        trait_tree_system(id: u32) -> u32,
            world.trait_tree_systems, "TraitTree unavailable", _cause;
        map_fog_id(id: u32) -> u32,
            world.fog.by_map, "UiMapFogOfWar unavailable", _cause;
        fog_info(id: u32) -> model::FogOfWarInfo,
            world.fog.info, "UiMapFogOfWarVisualization unavailable", _cause;
        map_art_id(id: u32) -> u32,
            world.map_art_ids, "UiMapXMapArt unavailable", _cause;
        map_art_layers(id: u32) -> Value,
            world.map_art_layers, "UiMapArtStyleLayer unavailable", _cause;
        map_info(id: u32) -> Value,
            world.maps, "UiMap projection unavailable";
        quest_ui_map(quest_id: u32) -> u32,
            world.quest_maps, "QuestPOIBlob projection unavailable";
        spell_aura_secrecy_mask(spell_id: u32) -> u32,
            world.spell_secrecy, "SpellMisc table not bound";
    }

    fn spell_icon(&self, id: u32) -> DataLookup<u32> {
        projected!(
            self.world().map_err(|_| "SpellMisc not bound"),
            spell_icons,
            "SpellMisc not bound",
            |rows| {
                rows.binary_search_by_key(&id, |row| row.0)
                    .ok()
                    .map(|i| rows[i].1)
            }
        )
    }

    fn asset_file_id(&self, path: &str) -> Option<u32> {
        let cache = crate::cache::cache_root().ok()?;
        let list = lychee_data::remote::cached_listfile(&cache).ok()??;
        lychee_data::remote::lookup_cached_casc_path(&cache, &list, path).ok()
    }

    fn has_asset_file_id(&self, id: u32) -> bool {
        self.assets
            .get_or_init(|| open_asset_casc(self.root.as_deref(), &self.channel))
            .as_ref()
            .is_ok_and(|data| data.variants(id).next().is_some())
    }

    fn item_use_spell(&self, id: u32) -> DataLookup<u32> {
        let catalog = self.item_spells.get_or_init(|| {
            let db = self.load_db(&["ItemEffect", "ItemXItemEffect"])?;
            proj::project_item_use_spells(&db, true, self.channel == "retail")
                .map_err(|err| err.to_string())
        });
        match catalog {
            Ok(table) => lookup(table.get(&id).copied()),
            Err(reason) => DataLookup::Unavailable {
                reason: reason.clone(),
            },
        }
    }
    fn map_children(&self, id: u32) -> Vec<u32> {
        self.world()
            .ok()
            .and_then(|tables| tables.map_children.get(&id))
            .cloned()
            .unwrap_or_default()
    }

    fn atlas_by_name(&self, name: &str) -> DataLookup<AtlasEntry> {
        projected!(
            self.ui(),
            atlas,
            "UiTextureAtlas table not bound",
            |atlas| atlas.lookup(name).map(|m| AtlasEntry {
                name: name.to_owned(),
                file: format!("filedataid:{}", m.file_data_id),
                file_data_id: m.file_data_id,
                width: m.width,
                height: m.height,
                left_tex_coord: m.tex_coords[0],
                right_tex_coord: m.tex_coords[1],
                top_tex_coord: m.tex_coords[2],
                bottom_tex_coord: m.tex_coords[3],
                tiles_horizontally: m.tiles_horizontally,
                tiles_vertically: m.tiles_vertically,
            })
        )
    }

    fn atlas_slice(&self, name: &str) -> DataLookup<lychee_emulate::AtlasSliceRecord> {
        let tables = match self.ui() {
            Ok(tables) => tables,
            Err(reason) => {
                return DataLookup::Unavailable {
                    reason: reason.into(),
                };
            }
        };
        let Some(atlas) = tables.atlas.as_ref().filter(|_| tables.slices_available) else {
            return DataLookup::Unavailable {
                reason: "UiTextureAtlasElementSliceData projection unavailable".into(),
            };
        };
        atlas
            .slice(name)
            .map_or(DataLookup::NotFound, |s| DataLookup::Found {
                value: lychee_emulate::AtlasSliceRecord {
                    left: s.left,
                    top: s.top,
                    right: s.right,
                    bottom: s.bottom,
                    tiled: s.mode == lychee_data::emulate_proj::SliceMode::Tile,
                },
                provenance: DataProvenance::ClientDb2,
            })
    }

    fn quest_exists(&self, id: u32) -> DataLookup<()> {
        projected!(
            self.world().map_err(|_| "QuestV2 not bound"),
            quest_ids,
            "QuestV2 not bound",
            |rows| rows.contains(&id).then_some(())
        )
    }

    fn instant_item(&self, id: u32) -> DataLookup<lychee_core::emulate::InstantItemRecord> {
        let tables = match self.world() {
            Ok(v) => v,
            Err(e) => {
                return DataLookup::Unavailable {
                    reason: e.to_owned(),
                };
            }
        };
        self.item_row("Item", id).and_then(
            |r| {
                let class_id = u32::try_from(r.get("ClassID")?.as_u64()?).ok()?;
                let subclass_id = u32::try_from(
                    r.get("SubclassID")
                        .or_else(|| r.get("SubClassID"))?
                        .as_u64()?,
                )
                .ok()?;
                let names = tables.item_class_names.as_ref()?;
                Some(lychee_core::emulate::InstantItemRecord {
                    class_id,
                    subclass_id,
                    class_name: names.classes.get(&class_id)?.clone(),
                    subclass_name: names.subclasses.get(&(class_id, subclass_id))?.clone(),
                    inventory_type: u8::try_from(r.get("InventoryType")?.as_u64()?).ok()?,
                    icon_id: u32::try_from(r.get("IconFileDataID")?.as_u64()?).ok()?,
                })
            },
            "Item class, subclass, inventory or icon",
        )
    }
    fn item_vendor_value(&self, id: u32) -> DataLookup<(u32, u64)> {
        self.item_row("ItemSparse", id).and_then(
            |r| {
                Some((
                    u32::try_from(r.get("OverallQualityID")?.as_u64()?).ok()?,
                    r.get("SellPrice")?.as_u64()?,
                ))
            },
            "ItemSparse quality and sell price",
        )
    }
    fn currency_definition(&self, id: u32) -> DataLookup<Value> {
        self.item_row("CurrencyTypes",id).and_then(|r|Some(serde_json::json!({
            "name":r.get("Name_lang")?.as_str()?,"description":r.get("Description_lang").and_then(Value::as_str).unwrap_or_default(),
            "currencyID":id,"quantity":0,"quality":r.get("Quality").and_then(Value::as_i64).unwrap_or(1),
            "iconFileID":r.get("InventoryIconFileID").and_then(Value::as_i64).unwrap_or_default(),"maxQuantity":r.get("MaxQty").and_then(Value::as_i64).unwrap_or_default(),
            "discovered":false,"isShowInBackpack":false,"useTotalEarnedForMaxQty":false,"totalEarned":0,"canEarnPerWeek":false,"quantityEarnedThisWeek":0,
        })), "CurrencyTypes.Name_lang")
    }
    fn item_icon(&self, id: u32) -> DataLookup<u32> {
        self.item_row("Item", id).and_then(
            |fields| fields.get("IconFileDataID")?.as_u64()?.try_into().ok(),
            "Item.IconFileDataID",
        )
    }
    fn item_tooltip(
        &self,
        query: lychee_emulate::ItemTooltipQuery,
    ) -> DataLookup<lychee_emulate::ItemTooltipRecord> {
        let lychee_emulate::ItemTooltipQuery::Item(id) = query else {
            return DataLookup::Unavailable {
                reason: "item source projection unavailable".into(),
            };
        };
        self.item_row("ItemSparse", id).and_then(
            |fields| {
                let name = fields.get("Display_lang")?.as_str()?.to_owned();
                let mut lines = vec![(name.clone(), None)];
                if let Some(desc) = fields
                    .get("Description_lang")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    lines.push((desc.to_owned(), None));
                }
                Some(lychee_emulate::ItemTooltipRecord {
                    name,
                    link: None,
                    lines,
                })
            },
            "ItemSparse.Display_lang",
        )
    }
    fn scripted_animation_effects(&self) -> DataLookup<Value> {
        projected!(
            self.world()
                .map_err(|_| "UIScriptedAnimationEffect not bound"),
            scripted_effects,
            "UIScriptedAnimationEffect not bound",
            |rows| Some(rows.clone())
        )
    }

    fn cvar_meta(&self, _name: &str) -> DataLookup<CVarMetaRecord> {
        DataLookup::Unavailable {
            reason: "CVar metadata table not attached".to_owned(),
        }
    }
}

/// A font lookup otherwise builds a second CASC index, even on a projection cache hit.
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
pub(super) fn font_bytes(
    root: &Path,
    channel: &lychee_core::ChannelSpec,
    fdid: u32,
) -> Option<Vec<u8>> {
    let (_, build) = lychee_data::casc::Local::read_build_info(root, channel.cdn).ok()?;
    let path = default_emulate_cache_dir()
        .ok()?
        .join("fonts")
        .join(format!("{}-{fdid}.bin", build.build_key_hex()));
    if let Ok(mut bytes) = lychee_core::read_bounded(&path, 64 << 20)
        && let Some(n) = bytes.len().checked_sub(32)
        && n > 0
        && projection_digest(&path, &bytes[..n]).as_bytes() == &bytes[n..]
    {
        bytes.truncate(n);
        return Some(bytes);
    }
    let data = open_asset_casc(Some(root), channel.id.as_str()).ok()?;
    let mut bytes = crate::run(async {
        Ok(data
            .file(fdid, lychee_data::casc::FileSelection::default())
            .await?)
    })
    .ok()?
    .to_vec();
    if bytes.is_empty() {
        return None;
    }
    if !lychee_core::is_read_only_mode() {
        let n = bytes.len();
        let digest = projection_digest(&path, &bytes);
        bytes.extend_from_slice(digest.as_bytes());
        let _ = write_cache(&path, &bytes);
        bytes.truncate(n);
    }
    Some(bytes)
}

pub(super) fn write_cache(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if lychee_core::is_read_only_mode() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let path = lychee_core::safe_cache_output_path(path).map_err(io::Error::other)?;
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    lychee_core::replace_output(&path, |writer| writer.write_all(bytes))
}

fn read_projection<T: Binary>(path: &Path) -> Option<T> {
    let bytes = lychee_core::read_bounded(path, 256 << 20).ok()?;
    let mut payload = bytes.strip_prefix(b"LYPROJ02")?;
    let digest = payload.split_off(..32)?;
    if digest != projection_digest(path, payload).as_bytes() {
        return None;
    }
    let value = T::decode(&mut payload)?;
    payload.is_empty().then_some(value)
}

fn projection_digest(path: &Path, payload: &[u8]) -> blake3::Hash {
    let key = blake3::hash(path.file_name().unwrap_or_default().as_encoded_bytes());
    blake3::keyed_hash(key.as_bytes(), payload)
}

// All collections are length-prefixed. Decode against the remaining input before allocating.
trait Binary: Sized {
    fn encode(&self, out: &mut Vec<u8>);
    fn decode(input: &mut &[u8]) -> Option<Self>;
}

macro_rules! numbers {
    ($($ty:ty),+) => {$(
        impl Binary for $ty {
            fn encode(&self, out: &mut Vec<u8>) { out.extend_from_slice(&self.to_le_bytes()); }
            fn decode(input: &mut &[u8]) -> Option<Self> {
                Some(Self::from_le_bytes(input.split_off(..size_of::<Self>())?.try_into().ok()?))
            }
        }
    )+};
}
numbers!(u8, u32, u64, i32, i64, f32);

impl Binary for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        u8::from(*self).encode(out);
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        match u8::decode(input)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

fn length(input: &mut &[u8]) -> Option<usize> {
    let size = usize::try_from(u64::decode(input)?).ok()?;
    (size <= input.len()).then_some(size)
}

fn put_bytes(bytes: &[u8], out: &mut Vec<u8>) {
    (bytes.len() as u64).encode(out);
    out.extend_from_slice(bytes);
}

fn take_bytes<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let size = length(input)?;
    input.split_off(..size)
}

macro_rules! text_types {
    ($($ty:ty),+) => {$(
        impl Binary for $ty {
            fn encode(&self, out: &mut Vec<u8>) { put_bytes(self.as_bytes(), out); }
            fn decode(input: &mut &[u8]) -> Option<Self> {
                Some(std::str::from_utf8(take_bytes(input)?).ok()?.into())
            }
        }
    )+};
}
text_types!(String, Arc<str>);

impl Binary for Value {
    fn encode(&self, out: &mut Vec<u8>) {
        put_bytes(self.to_string().as_bytes(), out);
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        serde_json::from_slice(take_bytes(input)?).ok()
    }
}

impl<T: Binary> Binary for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.is_some().encode(out);
        if let Some(value) = self {
            value.encode(out);
        }
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        if bool::decode(input)? {
            Some(Some(T::decode(input)?))
        } else {
            Some(None)
        }
    }
}

impl<T: Binary> Binary for Arc<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.as_ref().encode(out);
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        Some(Arc::new(T::decode(input)?))
    }
}

impl<A: Binary, B: Binary> Binary for (A, B) {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
        self.1.encode(out);
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        Some((A::decode(input)?, B::decode(input)?))
    }
}

impl<T: Binary, const N: usize> Binary for [T; N] {
    fn encode(&self, out: &mut Vec<u8>) {
        for item in self {
            item.encode(out);
        }
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        // Small fixed-size arrays used by colors, UV coordinates and class names.
        let mut result = [(); N].map(|_| None);
        for slot in &mut result {
            *slot = Some(T::decode(input)?);
        }
        Some(result.map(|slot| slot.expect("fixed array was filled")))
    }
}

macro_rules! sequence {
    ($container:ty, $($bound:ident),+) => {
        impl<T: Binary $(+ $bound)*> Binary for $container {
            fn encode(&self, out: &mut Vec<u8>) {
                (self.len() as u64).encode(out);
                for item in self.iter() { item.encode(out); }
            }
            fn decode(input: &mut &[u8]) -> Option<Self> {
                (0..length(input)?).map(|_| T::decode(input)).collect()
            }
        }
    };
}
sequence!(Vec<T>, Sized);
sequence!(Arc<[T]>, Sized);
sequence!(BTreeSet<T>, Ord);

impl<K: Ord + Binary, V: Binary> Binary for BTreeMap<K, V> {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u64).encode(out);
        for (key, value) in self {
            key.encode(out);
            value.encode(out);
        }
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        (0..length(input)?)
            .map(|_| <(K, V)>::decode(input))
            .collect()
    }
}

macro_rules! records {
    ($($record:path { $($field:ident),+ $(,)? })+) => {$(
        impl Binary for $record {
            fn encode(&self, out: &mut Vec<u8>) { $(self.$field.encode(out);)+ }
            fn decode(input: &mut &[u8]) -> Option<Self> {
                Some(Self { $($field: Binary::decode(input)?,)+ })
            }
        }
    )+};
}

use lychee_core::emulate::{self as model, journal};
use lychee_data::emulate_proj::{self as proj, SliceMode};
impl Binary for SliceMode {
    fn encode(&self, out: &mut Vec<u8>) {
        matches!(self, Self::Tile).encode(out);
    }
    fn decode(input: &mut &[u8]) -> Option<Self> {
        Some(if bool::decode(input)? {
            Self::Tile
        } else {
            Self::Stretch
        })
    }
}
records! {
    SpellNames { index, text }
    CoreUi {
        class_colors, specializations, localized_classes, global_colors, global_strings,
        atlas, slices_available
    }
    WorldData {
        maps, map_children, item_class_names, model_scenes, trait_tree_systems, fog,
        map_art_ids, map_art_layers, encounter_journal, map_difficulties, pet_abilities,
        scripted_effects, quest_maps, quest_ids, spell_icons, spell_names, spell_secrecy
    }
    model::ModelSceneRecord { scene_type, cameras, actors }
    model::SpecializationRecord {
        id, class_id, order, name, female_name, description, icon, role, primary_stat,
        mastery_spells
    }
    model::PetAbilityRecord { name, icon, pet_type }
    model::PetAbilityCatalog { abilities, species }
    model::FogOfWarInfo { background_atlas, mask_atlas, mask_scalar }
    journal::Catalog { tiers, instances, encounters, creatures, sections, loot, tier_instances }
    journal::Tier { id, name, expansion, order }
    journal::Instance {
        id, name, description, map_id, bg_file_id, button_file_id, button_small_file_id,
        lore_file_id, flags, area_id, is_raid
    }
    journal::Creature {
        id, encounter_id, name, description, display_id, icon_file_id, order_index,
        model_scene_id
    }
    journal::Section {
        id, encounter_id, title, body, order_index, parent_id, first_child_id,
        next_sibling_id, kind, icon_creature_display_id, model_scene_id, spell_id,
        icon_file_id, flags, icon_flags, difficulty_mask
    }
    journal::Encounter {
        id, name, description, instance_id, dungeon_encounter_id, order_index,
        first_section_id, map_x, map_y, ui_map_id, flags, difficulty_mask
    }
    journal::Loot { id, encounter_id, item_id, faction_mask, flags, difficulty_mask }
    journal::TierInstance { tier_id, tier_order, instance_id, order_index }
    proj::Atlas { elements, members, slices }
    proj::AtlasMember {
        file_data_id, width, height, tex_coords, tiles_horizontally, tiles_vertically,
        size_is_override
    }
    proj::AtlasSlice { left, top, right, bottom, mode }
    proj::FogOfWarProjection { by_map, info }
    proj::ItemClassNames { classes, subclasses }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_round_trip_rejects_corruption_and_wrong_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core-ui.bin");
        let other = dir.path().join("world-data.bin");
        let rows = SpellNames::from_sorted(BTreeMap::from([(2, ""), (7, "测试"), (9, "end")]));
        let mut data = Vec::new();
        rows.encode(&mut data);
        let mut file = Vec::from(&b"LYPROJ02"[..]);
        file.extend_from_slice(projection_digest(&path, &data).as_bytes());
        file.extend_from_slice(&data);
        fs::write(&path, &file).unwrap();
        let loaded = read_projection::<SpellNames>(&path).unwrap();
        for (id, expected) in [
            (2, Some("")),
            (4, None),
            (7, Some("测试")),
            (9, Some("end")),
        ] {
            assert_eq!(loaded.lookup(id).as_deref(), expected);
        }
        fs::write(&other, &file).unwrap();
        assert!(read_projection::<SpellNames>(&other).is_none());
        file.pop();
        fs::write(&path, &file).unwrap();
        assert!(read_projection::<SpellNames>(&path).is_none());
    }

    #[test]
    fn all_core_ui_dbds_have_valid_bundled_layouts() {
        for &table in UI_DBDS {
            let text = bundled_layout(table)
                .unwrap_or_else(|| panic!("UI_DBDS table {table} missing bundled layout"));
            lychee_data::dbd::parse(text)
                .unwrap_or_else(|e| panic!("bundled layout for {table} failed to parse: {e}"));
        }
    }
}
