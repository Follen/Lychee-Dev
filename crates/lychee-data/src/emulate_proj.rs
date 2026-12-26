//! Native projections over the selected client's locale, DB2 definitions and hotfix capture.
mod journal;
use crate::{
    Error, Result,
    db2::{Db2, Scan, Table},
    dbd::Definition,
    hotfix::{Cache, Fields},
};
use arrow::array::{Array, Float64Array, Int64Array, ListArray, StringArray, UInt64Array};
use arrow::record_batch::RecordBatch;
pub use journal::project_encounter_journal;
use std::collections::{BTreeMap, HashMap};

/// Origin of a value exposed to an emulated API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataProvenance {
    ClientDb2,
    ClientDerived,
    LiveProbeFact,
    SyntheticSeed,
    Unknown,
}

/// A row lookup keeps missing data distinguishable from an unknown or encrypted value.
#[derive(Debug, Clone, PartialEq)]
pub enum DataLookup<T> {
    Found {
        value: T,
        provenance: DataProvenance,
    },
    NotFound,
    EncryptedRow {
        table: String,
        row_id: u32,
        key_id: u64,
    },
    Unavailable {
        reason: String,
    },
}

/// Tables belonging to a single client build and text locale.
#[derive(Debug, Default)]
pub struct ProjectionDb {
    tables: HashMap<String, Table>,
}

impl ProjectionDb {
    /// Bind a layout and optionally resolve the table's patches from a DBCache capture.
    pub fn bind(
        &mut self,
        name: &str,
        db: Db2,
        definition: Definition,
        hotfix: Option<&Cache>,
    ) -> Result<()> {
        let mut table = db.bind(definition)?;
        if let Some(cache) = hotfix {
            table.set_overlay(cache.overlay(table.metadata().table_hash, table.definition())?);
        }
        self.insert(name, table);
        Ok(())
    }

    /// Reuse a table with an already bound definition and overlay.
    pub fn insert(&mut self, name: &str, table: Table) {
        self.tables.insert(name.to_owned(), table);
    }

    pub fn table(&self, name: &str) -> Result<&Table> {
        self.tables
            .get(name)
            .ok_or_else(|| Error::Missing(format!("DB2 table {name}")))
    }

    /// Preserve the reason a specific client row could not be returned.
    pub fn lookup_row(&self, name: &str, id: u32, effective: bool) -> DataLookup<Fields> {
        match self
            .table(name)
            .and_then(|table| table.row(id.into(), effective))
        {
            Ok(Some(value)) => DataLookup::Found {
                value,
                provenance: DataProvenance::ClientDb2,
            },
            Ok(None) => self.missing(name, id, effective),
            Err(Error::MissingKey(key_id)) => DataLookup::EncryptedRow {
                table: name.into(),
                row_id: id,
                key_id,
            },
            Err(e) => DataLookup::Unavailable {
                reason: e.to_string(),
            },
        }
    }

    fn missing<T>(&self, name: &str, id: u32, effective: bool) -> DataLookup<T> {
        let table = &self.tables[name];
        if let Some(key_id) = table.encrypted_key(id, effective) {
            DataLookup::EncryptedRow {
                table: name.into(),
                row_id: id,
                key_id,
            }
        } else if table.metadata().gaps.iter().any(|gap| gap.ids.is_empty())
            && !table.is_removed(id, effective)
        {
            DataLookup::Unavailable {
                reason: format!("{name} has an encrypted section with unknown row IDs"),
            }
        } else {
            DataLookup::NotFound
        }
    }

    fn scan(&self, name: &str, fields: &[&'static str], effective: bool) -> Result<Rows> {
        let table = self.table(name)?;
        let def = table.definition();
        let mut projection = Vec::with_capacity(fields.len());
        let mut slots = HashMap::with_capacity(fields.len());
        for &field in fields {
            // CSV generators spell array members "Attributes_15". DBD stores the whole array.
            let (column, element) = if let Some(column) = def.column(field) {
                (column, None)
            } else {
                let element = field.rsplit_once('_').and_then(|(base, index)| {
                    let n = index.parse::<usize>().ok()?;
                    let col = def.column(base)?;
                    (n < def.fields[col].elements?).then_some((col, Some(n)))
                });
                element.ok_or_else(|| Error::Missing(format!("{name}.{field}")))?
            };
            let slot = projection
                .iter()
                .position(|&c| c == column)
                .unwrap_or_else(|| {
                    projection.push(column);
                    projection.len() - 1
                });
            slots.insert(
                field,
                Column {
                    slot,
                    element,
                    external_relation: def.fields[column].relation && !def.fields[column].inline,
                },
            );
        }
        let (batch, _) = table.scan(
            &Scan {
                projection: Some(projection),
                ..Scan::default()
            },
            effective,
        )?;
        Ok(Rows { batch, slots })
    }
}

#[derive(Clone, Copy)]
struct Column {
    slot: usize,
    element: Option<usize>,
    external_relation: bool,
}

struct Rows {
    batch: RecordBatch,
    slots: HashMap<&'static str, Column>,
}

impl Rows {
    fn iter(&self) -> impl Iterator<Item = Row<'_>> {
        (0..self.batch.num_rows()).map(|at| Row { rows: self, at })
    }

    // Only order-sensitive generators need to restore physical order after an ID-indexed scan.
    fn ordered<'a>(&'a self, table: &Table) -> Result<Vec<Row<'a>>> {
        let mut rows = self
            .iter()
            .map(|row| Ok((table.feed_order(row.num("ID")?), row)))
            .collect::<Result<Vec<_>>>()?;
        rows.sort_by_key(|(key, _)| *key);
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    }
}

#[derive(Clone, Copy)]
struct Row<'a> {
    rows: &'a Rows,
    at: usize,
}

impl<'a> Row<'a> {
    fn cell(&self, name: &str) -> Result<(&'a dyn Array, usize)> {
        let Column { slot, element, .. } = self.rows.slots[name];
        let col = self.rows.batch.column(slot).as_ref();
        if col.is_null(self.at) {
            return Err(Error::Missing(format!("value for {name}")));
        }
        if let Some(index) = element {
            let list = col
                .as_any()
                .downcast_ref::<ListArray>()
                .ok_or(Error::Invalid("DB2 array"))?;
            let offsets = &list.value_offsets()[self.at..=self.at + 1];
            let pos = offsets[0] as usize + index;
            if pos >= offsets[1] as usize || list.values().is_null(pos) {
                return Err(Error::Missing(format!("array value for {name}")));
            }
            Ok((list.values().as_ref(), pos))
        } else {
            Ok((col, self.at))
        }
    }

    fn int(&self, name: &str) -> Result<i64> {
        let column = self.rows.slots[name];
        // A missing parent in the WDC relationship block is exported as ID zero in the CSV feed.
        if column.external_relation && self.rows.batch.column(column.slot).is_null(self.at) {
            return Ok(0);
        }
        let (col, at) = self.cell(name)?;
        if let Some(v) = col.as_any().downcast_ref::<Int64Array>() {
            return Ok(v.value(at));
        }
        col.as_any()
            .downcast_ref::<UInt64Array>()
            .and_then(|v| i64::try_from(v.value(at)).ok())
            .ok_or(Error::Invalid("DB2 integer"))
    }

    fn num<T: TryFrom<i64>>(&self, name: &str) -> Result<T> {
        T::try_from(self.int(name)?).map_err(|_| Error::Invalid("DB2 integer range"))
    }

    fn bits(&self, name: &str) -> Result<u32> {
        let value = self.int(name)?;
        u32::try_from(value)
            .or_else(|_| i32::try_from(value).map(|i| i as u32))
            .map_err(|_| Error::Invalid("DB2 mask"))
    }

    fn float(&self, name: &str) -> Result<f32> {
        let (col, at) = self.cell(name)?;
        if let Some(v) = col.as_any().downcast_ref::<Float64Array>() {
            return Ok(v.value(at) as f32);
        }
        Ok(self.int(name)? as f32)
    }

    fn text(&self, name: &str) -> Result<&'a str> {
        let (col, at) = self.cell(name)?;
        col.as_any()
            .downcast_ref::<StringArray>()
            .map(|s| s.value(at))
            .ok_or(Error::Invalid("DB2 string"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalColor {
    pub id: u32,
    pub base_tag: String,
    pub packed_color: u32,
}

/// Visit physical IDs before copy IDs, keep the first exact tag, then sort by tag bytes.
pub fn project_global_colors(db: &ProjectionDb, effective: bool) -> Result<Vec<GlobalColor>> {
    let table = db.table("GlobalColor")?;
    let rows = db.scan(
        "GlobalColor",
        &["ID", "LuaConstantName", "Color"],
        effective,
    )?;
    let mut by_tag = BTreeMap::new();
    for row in rows.iter() {
        let id = row.num("ID")?;
        let priority = (table.copy_ids().binary_search(&id).is_ok(), id);
        let tag = row.text("LuaConstantName")?;
        let color = row.bits("Color")?;
        let winner = by_tag.entry(tag).or_insert((priority, color));
        if priority < winner.0 {
            *winner = (priority, color);
        }
    }
    Ok(by_tag
        .into_iter()
        .map(|(tag, ((_, id), packed_color))| GlobalColor {
            id,
            base_tag: tag.to_owned(),
            packed_color,
        })
        .collect())
}

/// Read nonempty tags and their text in the locale used to open GlobalStrings.
pub fn project_global_strings(
    db: &ProjectionDb,
    effective: bool,
) -> Result<BTreeMap<String, String>> {
    let rows = db.scan("GlobalStrings", &["BaseTag", "TagText_lang"], effective)?;
    let mut strings = BTreeMap::new();
    for row in rows.iter() {
        let tag = row.text("BaseTag")?;
        if !tag.is_empty() {
            strings.insert(tag.to_owned(), row.text("TagText_lang")?.to_owned());
        }
    }
    Ok(strings)
}

/// Read the localized class names and their stable uppercase class tokens.
pub fn project_class_names(db: &ProjectionDb, female: bool) -> Result<BTreeMap<String, String>> {
    let variant = if female {
        "Name_female_lang"
    } else {
        "Name_male_lang"
    };
    let table = db.table("ChrClasses")?;
    let column = if table.definition().column(variant).is_some() {
        variant
    } else {
        "Name_lang"
    };
    let rows = db.scan("ChrClasses", &["Filename", "Name_lang", column], false)?;
    let mut names = BTreeMap::new();
    for row in rows.iter() {
        let token = row.text("Filename")?;
        let variant = row.text(column)?;
        if !token.is_empty() {
            names.insert(
                token.to_ascii_uppercase(),
                if variant.is_empty() {
                    row.text("Name_lang")?
                } else {
                    variant
                }
                .into(),
            );
        }
    }
    Ok(names)
}

pub fn project_pet_abilities(db: &ProjectionDb) -> Result<lychee_core::emulate::PetAbilityCatalog> {
    use lychee_core::emulate::{PetAbilityCatalog, PetAbilityRecord};
    let mut catalog = PetAbilityCatalog::default();
    let rows = db.scan(
        "BattlePetAbility",
        &["ID", "Name_lang", "IconFileDataID", "PetTypeEnum"],
        false,
    )?;
    for row in rows.iter() {
        catalog.abilities.insert(
            row.num("ID")?,
            PetAbilityRecord {
                name: row.text("Name_lang")?.into(),
                icon: row.num("IconFileDataID")?,
                pet_type: row.num::<i32>("PetTypeEnum")? + 1,
            },
        );
    }
    let links = db.scan(
        "BattlePetSpeciesXAbility",
        &[
            "ID",
            "BattlePetSpeciesID",
            "RequiredLevel",
            "SlotEnum",
            "BattlePetAbilityID",
        ],
        false,
    )?;
    let mut ordered = Vec::new();
    for row in links.iter() {
        let ability = row.num("BattlePetAbilityID")?;
        if catalog.abilities.contains_key(&ability) {
            ordered.push((
                row.num::<u32>("BattlePetSpeciesID")?,
                row.num::<u32>("RequiredLevel")?,
                row.num::<u32>("SlotEnum")?,
                row.num::<u32>("ID")?,
                ability,
            ));
        }
    }
    ordered.sort_unstable();
    for (species, level, _, _, ability) in ordered {
        catalog
            .species
            .entry(species)
            .or_default()
            .push((ability, level));
    }
    Ok(catalog)
}

pub fn project_map_difficulties(
    db: &ProjectionDb,
) -> Result<std::collections::BTreeMap<u32, Vec<i32>>> {
    let rows = db.scan("MapDifficulty", &["MapID", "DifficultyID"], false)?;
    let mut result = std::collections::BTreeMap::<u32, Vec<i32>>::new();
    for row in rows.iter() {
        result
            .entry(row.num("MapID")?)
            .or_default()
            .push(row.num("DifficultyID")?);
    }
    Ok(result)
}

pub fn project_specializations(
    db: &ProjectionDb,
) -> Result<Vec<lychee_core::emulate::SpecializationRecord>> {
    let rows = db.scan(
        "ChrSpecialization",
        &[
            "ID",
            "ClassID",
            "OrderIndex",
            "Name_lang",
            "FemaleName_lang",
            "Description_lang",
            "SpellIconFileID",
            "PrimaryStatPriority",
            "MasterySpellID_0",
            "MasterySpellID_1",
            "Role",
        ],
        false,
    )?;
    let mut specs = Vec::new();
    for row in rows.iter() {
        let class_id = row.num("ClassID")?;
        if class_id == 0 {
            continue;
        }
        specs.push(lychee_core::emulate::SpecializationRecord {
            id: row.num("ID")?,
            class_id,
            order: row.num("OrderIndex")?,
            name: row.text("Name_lang")?.into(),
            female_name: row.text("FemaleName_lang")?.into(),
            description: row.text("Description_lang")?.into(),
            icon: row.num("SpellIconFileID")?,
            primary_stat: row.num("PrimaryStatPriority")?,
            mastery_spells: [row.num("MasterySpellID_0")?, row.num("MasterySpellID_1")?]
                .into_iter()
                .filter(|&id| id != 0)
                .collect(),
            role: row.num("Role")?,
        });
    }
    specs.sort_by_key(|s| (s.class_id, s.order, s.id));
    Ok(specs)
}

pub fn project_class_colors(db: &ProjectionDb) -> Result<BTreeMap<String, [u8; 3]>> {
    let rows = db.scan(
        "ChrClasses",
        &["Filename", "ClassColorR", "ClassColorG", "ClassColorB"],
        false,
    )?;
    rows.iter()
        .map(|row| {
            Ok((
                row.text("Filename")?.to_ascii_uppercase(),
                [
                    row.num("ClassColorR")?,
                    row.num("ClassColorG")?,
                    row.num("ClassColorB")?,
                ],
            ))
        })
        .collect()
}

pub fn project_ui_maps(
    db: &ProjectionDb,
    effective: bool,
) -> Result<BTreeMap<u32, serde_json::Value>> {
    let rows = db.scan(
        "UiMap",
        &["ID", "Name_lang", "Type", "ParentUiMapID", "Flags"],
        effective,
    )?;
    let mut maps = BTreeMap::new();
    for row in rows.iter() {
        let id: u32 = row.num("ID")?;
        maps.insert(id, serde_json::json!({"mapID":id,"name":row.text("Name_lang")?,
            "mapType":row.int("Type")?, "parentMapID":row.int("ParentUiMapID")?, "flags":row.bits("Flags")?}));
    }
    Ok(maps)
}

/// UiModelScene members are linked by scene ID and ordered by row ID.
pub fn project_model_scenes(
    db: &ProjectionDb,
    effective: bool,
) -> Result<BTreeMap<u32, lychee_core::emulate::ModelSceneRecord>> {
    fn members(db: &ProjectionDb, table: &str, effective: bool) -> Result<BTreeMap<u32, Vec<u32>>> {
        let rows = db.scan(table, &["ID", "UiModelSceneID"], effective)?;
        let mut parents = BTreeMap::<u32, Vec<u32>>::new();
        for row in rows.iter() {
            parents
                .entry(row.num("UiModelSceneID")?)
                .or_default()
                .push(row.num("ID")?);
        }
        for ids in parents.values_mut() {
            ids.sort_unstable();
        }
        Ok(parents)
    }
    let mut actors = members(db, "UiModelSceneActor", effective)?;
    let mut cameras = members(db, "UiModelSceneCamera", effective)?;
    db.scan("UiModelScene", &["ID", "UiSystemType"], effective)?
        .iter()
        .map(|r| {
            let id: u32 = r.num("ID")?;
            Ok((
                id,
                lychee_core::emulate::ModelSceneRecord {
                    scene_type: r.num("UiSystemType")?,
                    cameras: cameras.remove(&id).unwrap_or_default(),
                    actors: actors.remove(&id).unwrap_or_default(),
                },
            ))
        })
        .collect()
}
/// Default-phase map art relationships in source record order.
pub fn project_map_art_ids(db: &ProjectionDb, effective: bool) -> Result<BTreeMap<u32, u32>> {
    let rows = db.scan(
        "UiMapXMapArt",
        &["ID", "PhaseID", "UiMapID", "UiMapArtID"],
        effective,
    )?;
    let mut out = BTreeMap::new();
    for row in rows.ordered(db.table("UiMapXMapArt")?)? {
        if row.int("PhaseID")? == 0 {
            out.entry(row.num("UiMapID")?)
                .or_insert(row.num("UiMapArtID")?);
        }
    }
    Ok(out)
}
/// Layers are sorted by the client's layer index, independently of DB2 row order.
pub fn project_map_art_layers(
    db: &ProjectionDb,
    effective: bool,
) -> Result<BTreeMap<u32, serde_json::Value>> {
    let layers = db.scan(
        "UiMapArtStyleLayer",
        &[
            "ID",
            "UiMapArtStyleID",
            "LayerIndex",
            "LayerWidth",
            "LayerHeight",
            "TileWidth",
            "TileHeight",
            "MinScale",
            "MaxScale",
            "AdditionalZoomSteps",
        ],
        effective,
    )?;
    let mut styles = BTreeMap::<u32, BTreeMap<i64, serde_json::Value>>::new();
    for row in layers.iter() {
        styles
            .entry(row.num("UiMapArtStyleID")?)
            .or_default()
            .insert(
                row.int("LayerIndex")?,
                serde_json::json!({
                    "layerWidth":row.int("LayerWidth")?,"layerHeight":row.int("LayerHeight")?,
                    "tileWidth":row.int("TileWidth")?,"tileHeight":row.int("TileHeight")?,
                    "minScale":row.float("MinScale")?,"maxScale":row.float("MaxScale")?,
                    "additionalZoomSteps":row.int("AdditionalZoomSteps")?
                }),
            );
    }
    let arts = db.scan("UiMapArt", &["ID", "UiMapArtStyleID"], effective)?;
    let mut by_art = BTreeMap::new();
    for art in arts.iter() {
        let style: u32 = art.num("UiMapArtStyleID")?;
        if let Some(layers) = styles.get(&style) {
            by_art.insert(
                art.num("ID")?,
                serde_json::Value::Array(layers.values().cloned().collect()),
            );
        }
    }
    Ok(by_art)
}
/// Resolve the use-spell effect from either an inline item relationship or a cross-reference table.
pub fn project_item_use_spells(
    db: &ProjectionDb,
    effective: bool,
    retail: bool,
) -> Result<BTreeMap<u32, u32>> {
    let names = ["ID", "LegacySlotIndex", "SpellID", "TriggerType"];
    let mut inline = names.to_vec();
    inline.push("ParentItemID");
    let (rows, links) = if let Ok(rows) = db.scan("ItemEffect", &inline, effective) {
        (rows, None)
    } else {
        let rows = db.scan("ItemEffect", &names, effective)?;
        let refs = db.scan("ItemXItemEffect", &["ItemID", "ItemEffectID"], effective)?;
        let mut links = BTreeMap::<u32, Vec<u32>>::new();
        for row in refs.iter() {
            links
                .entry(row.num("ItemEffectID")?)
                .or_default()
                .push(row.num("ItemID")?);
        }
        (rows, Some(links))
    };
    let mut by_item = BTreeMap::<u32, Vec<(i64, u32, i64, i64)>>::new();
    for row in rows.iter() {
        let effect = row.num("ID")?;
        let data = (
            row.int("LegacySlotIndex")?,
            effect,
            row.int("TriggerType")?,
            row.int("SpellID")?,
        );
        if let Some(links) = &links {
            for id in links.get(&effect).into_iter().flatten() {
                by_item.entry(*id).or_default().push(data);
            }
        } else {
            by_item
                .entry(row.num("ParentItemID")?)
                .or_default()
                .push(data);
        }
    }
    let mut result = BTreeMap::new();
    for (item, mut effects) in by_item {
        effects.sort_unstable();
        if retail
            && (effects.iter().any(|e| !(0..5).contains(&e.0))
                || effects.windows(2).any(|p| p[0].0 == p[1].0))
        {
            continue;
        }
        if let Some((_, _, _, spell)) = effects.iter().find(|e| e.2 == 0 && e.3 > 0)
            && let Ok(spell) = u32::try_from(*spell)
        {
            result.insert(item, spell);
        }
    }
    Ok(result)
}
/// Include every quest, even when the client has no point-of-interest row for it.
pub fn project_quest_ids(
    db: &ProjectionDb,
    effective: bool,
) -> Result<std::collections::BTreeSet<u32>> {
    db.scan("QuestV2", &["ID"], effective)?
        .iter()
        .map(|row| row.num("ID"))
        .collect()
}
/// Resolve the first base-difficulty icon without requiring unrelated spell effect or power tables.
pub fn project_spell_icons(db: &ProjectionDb, effective: bool) -> Result<BTreeMap<u32, u32>> {
    let mut icons = BTreeMap::new();
    let rows = db.scan(
        "SpellMisc",
        &["ID", "SpellID", "DifficultyID", "SpellIconFileDataID"],
        effective,
    )?;
    for row in rows.ordered(db.table("SpellMisc")?)? {
        if row.int("DifficultyID")? == 0 {
            icons
                .entry(row.num("SpellID")?)
                .or_insert(row.num("SpellIconFileDataID")?);
        }
    }
    Ok(icons)
}
/// Project the client's scripted UI effects in Lua units (seconds and unit percentages).
pub fn project_scripted_effects(db: &ProjectionDb, effective: bool) -> Result<serde_json::Value> {
    const FIELDS: &[(&str, &str, f64, bool)] = &[
        ("ID", "id", 1., false),
        ("Visual", "visual", 1., false),
        ("VisualScale", "visualScale", 100., false),
        ("Duration", "duration", 1000., false),
        ("Trajectory", "trajectory", 1., false),
        ("YawRadians", "yawRadians", 1., false),
        ("PitchRadians", "pitchRadians", 1., false),
        ("RollRadians", "rollRadians", 1., false),
        ("OffsetX", "offsetX", 1., false),
        ("OffsetY", "offsetY", 1., false),
        ("OffsetZ", "offsetZ", 1., false),
        ("Animation", "animation", 1., false),
        ("AnimationSpeed", "animationSpeed", 1., false),
        ("Alpha", "alpha", 100., false),
        ("StartBehavior", "startBehavior", 1., true),
        ("StartSoundKitID", "startSoundKitID", 1., true),
        ("FinishEffectID", "finishEffectID", 1., true),
        ("FinishBehavior", "finishBehavior", 1., true),
        ("FinishSoundKitID", "finishSoundKitID", 1., true),
        ("StartAlphaFade", "startAlphaFade", 100., true),
        (
            "StartAlphaFadeDuration",
            "startAlphaFadeDuration",
            1000.,
            true,
        ),
        ("EndAlphaFade", "endAlphaFade", 100., true),
        ("EndAlphaFadeDuration", "endAlphaFadeDuration", 1000., true),
        ("AnimationStartOffset", "animationStartOffset", 1000., true),
        ("LoopingSoundKitID", "loopingSoundKitID", 1., true),
        ("ParticleOverrideScale", "particleOverrideScale", 100., true),
    ];
    let table = db.table("UIScriptedAnimationEffect")?;
    let fields: Vec<_> = FIELDS
        .iter()
        .filter(|(name, _, _, optional)| !optional || table.definition().column(name).is_some())
        .collect();
    let mut columns: Vec<_> = fields.iter().map(|f| f.0).collect();
    columns.push("Flags");
    let rows = db.scan("UIScriptedAnimationEffect", &columns, effective)?;
    let mut effects = Vec::new();
    for row in rows.ordered(table)? {
        let mut effect = serde_json::Map::new();
        for &&(field, key, scale, optional) in &fields {
            let value = if matches!(
                field,
                "YawRadians"
                    | "PitchRadians"
                    | "RollRadians"
                    | "OffsetX"
                    | "OffsetY"
                    | "OffsetZ"
                    | "AnimationSpeed"
            ) {
                f64::from(row.float(field)?)
            } else {
                row.int(field)? as f64
            };
            if !optional || value != 0. {
                effect.insert(key.into(), (value / scale).into());
            }
        }
        effect.insert(
            "useTargetAsSource".into(),
            (row.bits("Flags")? & 1 != 0).into(),
        );
        effects.push(serde_json::Value::Object(effect));
    }
    Ok(effects.into())
}

/// Choose the first nonzero turn-in map per quest, falling back to its first nonzero map.
pub fn project_quest_ui_map(db: &ProjectionDb, effective: bool) -> Result<BTreeMap<u32, u32>> {
    const NAME: &str = "QuestPOIBlob";
    let rows = db.scan(
        NAME,
        &["ID", "QuestID", "UiMapID", "ObjectiveIndex"],
        effective,
    )?;
    let mut quests = BTreeMap::new();
    for row in rows.ordered(db.table(NAME)?)? {
        let map: u32 = row.num("UiMapID")?;
        if map == 0 {
            continue;
        }
        let turnin = row.int("ObjectiveIndex")? == -1;
        let entry = quests.entry(row.num("QuestID")?).or_insert((turnin, map));
        if turnin && !entry.0 {
            *entry = (true, map);
        }
    }
    Ok(quests
        .into_iter()
        .map(|(quest, (_, map))| (quest, map))
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellMisc {
    pub icon_file_data_id: u32,
    pub school_mask: u32,
    pub attributes_9: u32,
    /// Retains both the always-secret and never-secret bits when both are present.
    pub spell_aura_secrecy: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellEffect {
    pub effect: u32,
    pub implicit_target: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpellPower {
    pub order_index: u32,
    pub power_type: i8,
    pub mana_cost: i32,
    pub cost_pct: f32,
    pub cost_max_pct: f32,
    pub cost_per_sec: f32,
    pub required_aura_id: u32,
    pub optional_cost: i32,
}

#[derive(Debug, Default, PartialEq)]
pub struct SpellCore {
    pub names: BTreeMap<u32, String>,
    pub misc: BTreeMap<u32, SpellMisc>,
    pub effect_0: BTreeMap<u32, SpellEffect>,
    pub power: BTreeMap<u32, Vec<SpellPower>>,
}

/// Project base-difficulty spell metadata, the first effect, and ordered power costs.
pub fn project_spell_core(db: &ProjectionDb, effective: bool) -> Result<SpellCore> {
    let mut spells = SpellCore::default();
    for row in db
        .scan("SpellName", &["ID", "Name_lang"], effective)?
        .iter()
    {
        spells
            .names
            .insert(row.num("ID")?, row.text("Name_lang")?.to_owned());
    }
    let misc = db.scan(
        "SpellMisc",
        &[
            "ID",
            "DifficultyID",
            "SpellID",
            "SpellIconFileDataID",
            "SchoolMask",
            "Attributes_9",
            "Attributes_15",
        ],
        effective,
    )?;
    for row in misc.ordered(db.table("SpellMisc")?)? {
        if row.int("DifficultyID")? != 0 {
            continue;
        }
        let candidate = SpellMisc {
            icon_file_data_id: row.num("SpellIconFileDataID")?,
            school_mask: row.num("SchoolMask")?,
            attributes_9: row.bits("Attributes_9")?,
            spell_aura_secrecy: row.bits("Attributes_15")? & 0x0600_0000,
        };
        let flags = candidate.spell_aura_secrecy;
        let winner = spells.misc.entry(row.num("SpellID")?).or_insert(candidate);
        if flags != winner.spell_aura_secrecy {
            return Err(Error::Invalid(
                "conflicting base SpellMisc aura secrecy flags",
            ));
        }
    }
    let effects = db.scan(
        "SpellEffect",
        &[
            "ID",
            "DifficultyID",
            "EffectIndex",
            "SpellID",
            "Effect",
            "ImplicitTarget_0",
        ],
        effective,
    )?;
    for row in effects.ordered(db.table("SpellEffect")?)? {
        if row.int("DifficultyID")? == 0 && row.int("EffectIndex")? == 0 {
            spells
                .effect_0
                .entry(row.num("SpellID")?)
                .or_insert(SpellEffect {
                    effect: row.num("Effect")?,
                    implicit_target: row.num("ImplicitTarget_0")?,
                });
        }
    }
    let power = db.scan(
        "SpellPower",
        &[
            "ID",
            "SpellID",
            "OrderIndex",
            "PowerType",
            "ManaCost",
            "PowerCostPct",
            "PowerCostMaxPct",
            "ManaPerSecond",
            "RequiredAuraSpellID",
            "OptionalCost",
        ],
        effective,
    )?;
    for row in power.ordered(db.table("SpellPower")?)? {
        spells
            .power
            .entry(row.num("SpellID")?)
            .or_default()
            .push(SpellPower {
                order_index: row.num("OrderIndex")?,
                power_type: row.num("PowerType")?,
                mana_cost: row.num("ManaCost")?,
                cost_pct: row.float("PowerCostPct")?,
                cost_max_pct: row.float("PowerCostMaxPct")?,
                cost_per_sec: row.float("ManaPerSecond")?,
                required_aura_id: row.num("RequiredAuraSpellID")?,
                optional_cost: row.num("OptionalCost")?,
            });
    }
    for costs in spells.power.values_mut() {
        costs.sort_by_key(|r| r.order_index);
    }
    Ok(spells)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSpecInput {
    pub class_id: u8,
    pub subclass_id: u8,
    pub inventory_type: u8,
    pub allowable_class: i32,
    pub gem_type: u32,
    pub stats: [i8; 10],
    pub bonding: u8,
    pub item_flag_27: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemSpecRule {
    pub min_level: u8,
    pub max_level: u8,
    pub item_type: u8,
    pub primary_stat: u8,
    pub secondary_stat: u8,
    pub specialization_id: u32,
}

#[derive(Debug, Default, PartialEq)]
pub struct ItemSpecInputs {
    pub items: BTreeMap<u32, DataLookup<ItemSpecInput>>,
    pub rules: Vec<ItemSpecRule>,
    pub overrides: Vec<(u32, u32)>,
    /// (specialization ID, class ID, order index), sorted by specialization ID.
    pub spec_classes: Vec<(u32, u8, u8)>,
}

// ItemSparse.Flags[0] bit copied by the upstream item specialization generator.
const ITEM_FLAG_27: u32 = 134_217_728;
const STATS: [&str; 10] = [
    "StatModifier_bonusStat_0",
    "StatModifier_bonusStat_1",
    "StatModifier_bonusStat_2",
    "StatModifier_bonusStat_3",
    "StatModifier_bonusStat_4",
    "StatModifier_bonusStat_5",
    "StatModifier_bonusStat_6",
    "StatModifier_bonusStat_7",
    "StatModifier_bonusStat_8",
    "StatModifier_bonusStat_9",
];

/// Join the six client tables used to derive item specialization eligibility.
pub fn project_item_spec_inputs(db: &ProjectionDb, effective: bool) -> Result<ItemSpecInputs> {
    let item_rows = db.scan(
        "Item",
        &["ID", "ClassID", "SubclassID", "InventoryType"],
        effective,
    )?;
    let mut items = HashMap::with_capacity(item_rows.batch.num_rows());
    for row in item_rows.iter() {
        items.insert(
            row.num::<u32>("ID")?,
            (
                row.num("ClassID")?,
                row.num("SubclassID")?,
                row.num("InventoryType")?,
            ),
        );
    }
    let mut gems = HashMap::new();
    for row in db.scan("GemProperties", &["ID", "Type"], effective)?.iter() {
        gems.insert(row.num::<u32>("ID")?, row.num::<u32>("Type")?);
    }
    let mut output = ItemSpecInputs::default();
    let mut fields = vec![
        "ID",
        "AllowableClass",
        "Gem_properties",
        "Bonding",
        "Flags_0",
    ];
    fields.extend(STATS);
    let sparse = db.scan("ItemSparse", &fields, effective)?;
    for row in sparse.iter() {
        let id = row.num("ID")?;
        let Some(&(class_id, subclass_id, inventory_type)) = items.get(&id) else {
            let missing = db.missing("Item", id, effective);
            if !matches!(missing, DataLookup::NotFound) {
                output.items.insert(id, missing);
            }
            continue;
        };
        let gem_id = row.num("Gem_properties")?;
        let gem_type = if let Some(&gem) = gems.get(&gem_id) {
            gem
        } else {
            match db.missing("GemProperties", gem_id, effective) {
                DataLookup::NotFound => 0,
                missing => {
                    output.items.insert(id, missing);
                    continue;
                }
            }
        };
        let mut stats = [0; 10];
        for (slot, name) in stats.iter_mut().zip(STATS) {
            *slot = row.num(name)?;
        }
        let value = ItemSpecInput {
            class_id,
            subclass_id,
            inventory_type,
            allowable_class: row.num("AllowableClass")?,
            gem_type,
            stats,
            bonding: row.num("Bonding")?,
            item_flag_27: row.bits("Flags_0")? & ITEM_FLAG_27 != 0,
        };
        output.items.insert(
            id,
            DataLookup::Found {
                value,
                provenance: DataProvenance::ClientDerived,
            },
        );
    }
    // The missing sparse row's own ID identifies the item even when its fields cannot be read.
    let sparse_table = db.table("ItemSparse")?;
    for gap in &sparse_table.metadata().gaps {
        for &id in &gap.ids {
            if !sparse_table.has_patch(id, effective) {
                output
                    .items
                    .entry(id)
                    .or_insert_with(|| DataLookup::EncryptedRow {
                        table: "ItemSparse".into(),
                        row_id: id,
                        key_id: gap.key,
                    });
            }
        }
    }
    let rules = db.scan(
        "ItemSpec",
        &[
            "ID",
            "MinLevel",
            "MaxLevel",
            "ItemType",
            "PrimaryStat",
            "SecondaryStat",
            "SpecializationID",
        ],
        effective,
    )?;
    for row in rules.ordered(db.table("ItemSpec")?)? {
        output.rules.push(ItemSpecRule {
            min_level: row.num("MinLevel")?,
            max_level: row.num("MaxLevel")?,
            item_type: row.num("ItemType")?,
            primary_stat: row.num("PrimaryStat")?,
            secondary_stat: row.num("SecondaryStat")?,
            specialization_id: row.num("SpecializationID")?,
        });
    }
    let overrides = db.scan("ItemSpecOverride", &["ID", "ItemID", "SpecID"], effective)?;
    for row in overrides.ordered(db.table("ItemSpecOverride")?)? {
        output
            .overrides
            .push((row.num("ItemID")?, row.num("SpecID")?));
    }
    output.overrides.sort_by_key(|r| r.0);
    for row in db
        .scan(
            "ChrSpecialization",
            &["ID", "ClassID", "OrderIndex"],
            effective,
        )?
        .iter()
    {
        output
            .spec_classes
            .push((row.num("ID")?, row.num("ClassID")?, row.num("OrderIndex")?));
    }
    output.spec_classes.sort_by_key(|r| r.0);
    Ok(output)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtlasMember {
    pub file_data_id: u32,
    pub width: u32,
    pub height: u32,
    /// Left, right, top and bottom, normalized to the texture dimensions.
    pub tex_coords: [f32; 4],
    pub tiles_horizontally: bool,
    pub tiles_vertically: bool,
    pub size_is_override: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SliceMode {
    Stretch,
    Tile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtlasSlice {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub mode: SliceMode,
}

#[derive(Debug, Default, PartialEq)]
pub struct Atlas {
    pub elements: BTreeMap<u32, String>,
    pub members: BTreeMap<String, AtlasMember>,
    pub slices: BTreeMap<String, AtlasSlice>,
}

impl Atlas {
    /// Resolve a public atlas name and its logical display size, including a missing 1x/2x sibling.
    pub fn lookup(&self, name: &str) -> Option<AtlasMember> {
        let key = name.to_lowercase();
        if let Some(info) = self.members.get(&key) {
            return Some(info.clone());
        }
        if let Some(base) = key.strip_suffix("-2x") {
            return self.members.get(base).cloned();
        }
        let mut info = self.members.get(&format!("{key}-2x"))?.clone();
        if !info.size_is_override {
            info.width /= 2;
            info.height /= 2;
        }
        Some(info)
    }

    pub fn slice(&self, name: &str) -> Option<&AtlasSlice> {
        self.slices.get(&name.to_lowercase())
    }
}

/// Join atlas geometry by file data ID. The caller can resolve that ID through its client listfile.
pub fn project_atlas(db: &ProjectionDb, effective: bool) -> Result<Atlas> {
    let mut result = Atlas::default();
    let mut fields = vec![
        "ID",
        "FileDataID",
        "AtlasWidth",
        "AtlasHeight",
        "UiCanvasID",
    ];
    let has_sets = db
        .table("UiTextureAtlas")?
        .definition()
        .column("UiTextureAtlasSetID")
        .is_some();
    if has_sets {
        fields.push("UiTextureAtlasSetID");
    }
    let mut textures = HashMap::new();
    for row in db.scan("UiTextureAtlas", &fields, effective)?.iter() {
        let width: u32 = row.num("AtlasWidth")?;
        let height: u32 = row.num("AtlasHeight")?;
        let default_canvas =
            row.int("UiCanvasID")? == 1 && (!has_sets || row.int("UiTextureAtlasSetID")? == 1);
        textures.insert(
            row.num::<u32>("ID")?,
            (row.num::<u32>("FileDataID")?, width, height, default_canvas),
        );
    }
    if db.table("UiTextureAtlasElement").is_ok()
        && let Ok(elements) = db.scan("UiTextureAtlasElement", &["ID", "Name"], effective)
    {
        for row in elements.iter() {
            result
                .elements
                .insert(row.num("ID")?, row.text("Name")?.to_lowercase());
        }
    }
    if !result.elements.is_empty()
        && db.table("UiTextureAtlasElementSliceData").is_ok()
        && let Ok(slices) = db.scan(
            "UiTextureAtlasElementSliceData",
            &[
                "ID",
                "UiTextureAtlasElementID",
                "Left",
                "Top",
                "Right",
                "Bottom",
                "SliceMode",
            ],
            effective,
        )
    {
        for row in slices.ordered(db.table("UiTextureAtlasElementSliceData")?)? {
            let Some(name) = result
                .elements
                .get(&row.num::<u32>("UiTextureAtlasElementID")?)
            else {
                continue;
            };
            let mode = match row.int("SliceMode")? {
                0 => SliceMode::Stretch,
                1 => SliceMode::Tile,
                _ => {
                    result.slices.remove(name);
                    continue;
                }
            };
            result.slices.insert(
                name.clone(),
                AtlasSlice {
                    left: row.num("Left")?,
                    top: row.num("Top")?,
                    right: row.num("Right")?,
                    bottom: row.num("Bottom")?,
                    mode,
                },
            );
        }
    }
    let members = db.scan(
        "UiTextureAtlasMember",
        &[
            "ID",
            "UiTextureAtlasID",
            "UiTextureAtlasElementID",
            "UiCanvasID",
            "CommittedName",
            "Width",
            "Height",
            "OverrideWidth",
            "OverrideHeight",
            "CommittedLeft",
            "CommittedRight",
            "CommittedTop",
            "CommittedBottom",
            "CommittedFlags",
        ],
        effective,
    )?;
    let mut aliases = Vec::new();
    let mut has_1x = std::collections::HashSet::new();
    for row in members.ordered(db.table("UiTextureAtlasMember")?)? {
        let Some(&(file_data_id, w, h, default_canvas)) =
            textures.get(&row.num::<u32>("UiTextureAtlasID")?)
        else {
            continue;
        };
        if w == 0 || h == 0 {
            return Err(Error::Invalid("zero dimensions on referenced atlas"));
        }
        let override_width: u32 = row.num("OverrideWidth")?;
        let override_height: u32 = row.num("OverrideHeight")?;
        let flags = row.bits("CommittedFlags")?;
        let mut member = AtlasMember {
            file_data_id,
            width: if override_width > 0 {
                override_width
            } else {
                row.num("Width")?
            },
            height: if override_height > 0 {
                override_height
            } else {
                row.num("Height")?
            },
            tex_coords: [
                row.float("CommittedLeft")? / w as f32,
                row.float("CommittedRight")? / w as f32,
                row.float("CommittedTop")? / h as f32,
                row.float("CommittedBottom")? / h as f32,
            ],
            tiles_horizontally: flags & 4 != 0,
            tiles_vertically: flags & 2 != 0,
            size_is_override: override_width > 0 || override_height > 0,
        };
        let key = row.text("CommittedName")?.to_lowercase();
        result
            .members
            .entry(key.clone())
            .or_insert_with(|| member.clone());
        if default_canvas {
            let element = row.num::<u32>("UiTextureAtlasElementID")?;
            let double = row.int("UiCanvasID")? == 2;
            if !double {
                has_1x.insert(element);
            }
            if let Some(name) = result.elements.get(&element)
                && *name != key
            {
                if double && override_width == 0 {
                    member.width /= 2;
                }
                if double && override_height == 0 {
                    member.height /= 2;
                }
                aliases.push((name.clone(), element, double, member));
            }
        }
    }
    for (name, element, double, member) in aliases {
        if !double || !has_1x.contains(&element) {
            result.members.entry(name).or_insert(member);
        }
    }
    Ok(result)
}

#[derive(Default)]
pub struct ItemClassNames {
    pub classes: BTreeMap<u32, String>,
    pub subclasses: BTreeMap<(u32, u32), String>,
}
pub fn project_item_class_names(db: &ProjectionDb, effective: bool) -> Result<ItemClassNames> {
    let mut names = ItemClassNames::default();
    let (classes, key) = match db.scan("ItemClass", &["ClassID", "ClassName_lang"], effective) {
        Ok(rows) => (rows, "ClassID"),
        Err(_) => (
            db.scan("ItemClass", &["ID", "ClassName_lang"], effective)?,
            "ID",
        ),
    };
    for r in classes.iter() {
        names
            .classes
            .insert(r.num(key)?, r.text("ClassName_lang")?.to_owned());
    }
    let subclasses = db.scan(
        "ItemSubClass",
        &["ClassID", "SubClassID", "DisplayName_lang"],
        effective,
    )?;
    for r in subclasses.iter() {
        names.subclasses.insert(
            (r.num("ClassID")?, r.num("SubClassID")?),
            r.text("DisplayName_lang")?.to_owned(),
        );
    }
    Ok(names)
}

/// Non-zero system memberships of the client's trait trees.
pub fn project_trait_tree_systems(
    db: &ProjectionDb,
    effective: bool,
) -> Result<BTreeMap<u32, u32>> {
    let trees = db.scan("TraitTree", &["ID", "TraitSystemID"], effective)?;
    let mut systems = BTreeMap::new();
    for row in trees.iter() {
        let system: u32 = row.num("TraitSystemID")?;
        if system != 0 {
            systems.insert(row.num("ID")?, system);
        }
    }
    Ok(systems)
}

#[derive(Default)]
pub struct FogOfWarProjection {
    pub by_map: BTreeMap<u32, u32>,
    pub info: BTreeMap<u32, lychee_core::emulate::FogOfWarInfo>,
}
/// Join map membership, visualization and atlas element names for this client.
pub fn project_fog_of_war(db: &ProjectionDb, effective: bool) -> Result<FogOfWarProjection> {
    let elements = db.scan("UiTextureAtlasElement", &["ID", "Name"], effective)?;
    let mut names = BTreeMap::new();
    for r in elements.iter() {
        names.insert(r.num::<u32>("ID")?, r.text("Name")?.to_owned());
    }
    let vis = db.scan(
        "UiMapFogOfWarVisualization",
        &["ID", "BackgroundAtlasID", "MaskAtlasID", "MaskScalar"],
        effective,
    )?;
    let mut assets = BTreeMap::new();
    for r in vis.iter() {
        assets.insert(
            r.num::<u32>("ID")?,
            lychee_core::emulate::FogOfWarInfo {
                background_atlas: names.get(&r.num("BackgroundAtlasID")?).cloned(),
                mask_atlas: names.get(&r.num("MaskAtlasID")?).cloned(),
                mask_scalar: r.float("MaskScalar")?,
            },
        );
    }
    let maps = db.scan(
        "UiMapFogOfWar",
        &["ID", "UiMapID", "UiMapFogOfWarVisID"],
        effective,
    )?;
    let mut result = FogOfWarProjection::default();
    for r in maps.iter() {
        let id = r.num("ID")?;
        let map = r.num("UiMapID")?;
        let vis: u32 = r.num("UiMapFogOfWarVisID")?;
        if id != 0 && map != 0 && vis != 0 {
            result.by_map.insert(map, id);
            if let Some(visual) = assets.get(&vis) {
                result.info.insert(id, visual.clone());
            }
        }
    }
    Ok(result)
}
