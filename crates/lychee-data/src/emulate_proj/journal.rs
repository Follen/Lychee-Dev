// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (bin/wow_cli/gen_encounter_journal.rs, GPL-3.0-only).
use super::*;
use lychee_core::emulate::journal::*;
// Keep the projected column list and the corresponding row reads in the same order.
macro_rules! records {
    ($db:expr, $table:literal, $record:ident { $($field:ident: $read:ident($column:literal)),+ $(,)? }) => {
        $db.scan($table, &[$($column),+], false)?.iter().map(|row| {
            Ok($record { $($field: row.$read($column)?),+ })
        }).collect::<Result<Vec<_>>>()?
    };
}

impl Row<'_> {
    fn string(&self, name: &str) -> Result<String> {
        self.text(name).map(str::to_owned)
    }
}

pub fn project_encounter_journal(db: &ProjectionDb) -> Result<Catalog> {
    let mut data = Catalog::default();
    let mut map_types = BTreeMap::<u32, u8>::new();
    for row in db.scan("Map", &["ID", "InstanceType"], false)?.iter() {
        map_types.insert(row.num("ID")?, row.num("InstanceType")?);
    }
    for row in db
        .scan("JournalTier", &["ID", "Name_lang", "Expansion"], false)?
        .iter()
    {
        data.tiers.push(Tier {
            id: row.num("ID")?,
            name: row.text("Name_lang")?.to_owned(),
            expansion: row.num("Expansion")?,
            order: 0,
        });
    }
    data.tiers.sort_by_key(|t| t.expansion);
    for (index, tier) in data.tiers.iter_mut().enumerate() {
        tier.order = (index + 1) as u32;
    }
    for row in db
        .scan(
            "JournalInstance",
            &[
                "ID",
                "Name_lang",
                "Description_lang",
                "BackgroundFileDataID",
                "ButtonFileDataID",
                "ButtonSmallFileDataID",
                "LoreFileDataID",
                "Flags",
                "AreaID",
                "MapID",
            ],
            false,
        )?
        .iter()
    {
        let map_id = row.num("MapID")?;
        data.instances.push(Instance {
            id: row.num("ID")?,
            name: row.text("Name_lang")?.to_owned(),
            description: row.text("Description_lang")?.to_owned(),
            map_id,
            bg_file_id: row.num("BackgroundFileDataID")?,
            button_file_id: row.num("ButtonFileDataID")?,
            button_small_file_id: row.num("ButtonSmallFileDataID")?,
            lore_file_id: row.num("LoreFileDataID")?,
            flags: row.num("Flags")?,
            area_id: row.num("AreaID")?,
            is_raid: map_types.get(&map_id) == Some(&2),
        });
    }
    data.encounters = records!(
        db,
        "JournalEncounter",
        Encounter {
            id: num("ID"),
            name: string("Name_lang"),
            description: string("Description_lang"),
            instance_id: num("JournalInstanceID"),
            dungeon_encounter_id: num("DungeonEncounterID"),
            order_index: num("OrderIndex"),
            first_section_id: num("FirstSectionID"),
            map_x: float("Map_0"),
            map_y: float("Map_1"),
            ui_map_id: num("UiMapID"),
            flags: num("Flags"),
            difficulty_mask: int("DifficultyMask"),
        }
    );
    data.creatures = records!(
        db,
        "JournalEncounterCreature",
        Creature {
            id: num("ID"),
            encounter_id: num("JournalEncounterID"),
            name: string("Name_lang"),
            description: string("Description_lang"),
            display_id: num("CreatureDisplayInfoID"),
            icon_file_id: num("FileDataID"),
            order_index: num("OrderIndex"),
            model_scene_id: num("UiModelSceneID"),
        }
    );
    data.sections = records!(
        db,
        "JournalEncounterSection",
        Section {
            id: num("ID"),
            encounter_id: num("JournalEncounterID"),
            title: string("Title_lang"),
            body: string("BodyText_lang"),
            order_index: num("OrderIndex"),
            parent_id: num("ParentSectionID"),
            first_child_id: num("FirstChildSectionID"),
            next_sibling_id: num("NextSiblingSectionID"),
            kind: num("Type"),
            icon_creature_display_id: num("IconCreatureDisplayInfoID"),
            model_scene_id: num("UiModelSceneID"),
            spell_id: num("SpellID"),
            icon_file_id: num("IconFileDataID"),
            flags: num("Flags"),
            icon_flags: num("IconFlags"),
            difficulty_mask: int("DifficultyMask"),
        }
    );
    data.loot = records!(
        db,
        "JournalEncounterItem",
        Loot {
            id: num("ID"),
            encounter_id: num("JournalEncounterID"),
            item_id: num("ItemID"),
            faction_mask: num("FactionMask"),
            flags: num("Flags"),
            difficulty_mask: num("DifficultyMask"),
        }
    );
    let tiers: BTreeMap<_, _> = data.tiers.iter().map(|r| (r.id, r.order)).collect();
    for row in db
        .scan(
            "JournalTierXInstance",
            &["JournalInstanceID", "OrderIndex", "JournalTierID"],
            false,
        )?
        .iter()
    {
        let tier_id = row.num("JournalTierID")?;
        data.tier_instances.push(TierInstance {
            tier_id,
            tier_order: tiers.get(&tier_id).copied().unwrap_or_default(),
            instance_id: row.num("JournalInstanceID")?,
            order_index: row.num("OrderIndex")?,
        });
    }
    data.instances.sort_by_key(|i| i.id);
    data.encounters
        .sort_by_key(|e| (e.instance_id, e.order_index, e.id));
    data.creatures
        .sort_by_key(|c| (c.encounter_id, c.order_index, c.id));
    data.sections.sort_by_key(|s| s.id);
    data.loot.sort_by_key(|l| (l.encounter_id, l.id));
    data.tier_instances
        .sort_by_key(|t| (t.tier_order, t.order_index, t.instance_id));
    Ok(data)
}
