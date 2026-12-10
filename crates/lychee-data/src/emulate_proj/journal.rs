// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (bin/wow_cli/gen_encounter_journal.rs, GPL-3.0-only).
use super::*;
use lychee_core::emulate::journal::*;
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
    for row in db
        .scan(
            "JournalEncounter",
            &[
                "ID",
                "Name_lang",
                "Description_lang",
                "JournalInstanceID",
                "DungeonEncounterID",
                "OrderIndex",
                "FirstSectionID",
                "Map_0",
                "Map_1",
                "UiMapID",
                "Flags",
                "DifficultyMask",
            ],
            false,
        )?
        .iter()
    {
        data.encounters.push(Encounter {
            id: row.num("ID")?,
            name: row.text("Name_lang")?.to_owned(),
            description: row.text("Description_lang")?.to_owned(),
            instance_id: row.num("JournalInstanceID")?,
            dungeon_encounter_id: row.num("DungeonEncounterID")?,
            order_index: row.num("OrderIndex")?,
            first_section_id: row.num("FirstSectionID")?,
            map_x: row.float("Map_0")?,
            map_y: row.float("Map_1")?,
            ui_map_id: row.num("UiMapID")?,
            flags: row.num("Flags")?,
            difficulty_mask: row.int("DifficultyMask")?,
        });
    }
    for row in db
        .scan(
            "JournalEncounterCreature",
            &[
                "ID",
                "JournalEncounterID",
                "Name_lang",
                "Description_lang",
                "CreatureDisplayInfoID",
                "FileDataID",
                "OrderIndex",
                "UiModelSceneID",
            ],
            false,
        )?
        .iter()
    {
        data.creatures.push(Creature {
            id: row.num("ID")?,
            encounter_id: row.num("JournalEncounterID")?,
            name: row.text("Name_lang")?.to_owned(),
            description: row.text("Description_lang")?.to_owned(),
            display_id: row.num("CreatureDisplayInfoID")?,
            icon_file_id: row.num("FileDataID")?,
            order_index: row.num("OrderIndex")?,
            model_scene_id: row.num("UiModelSceneID")?,
        });
    }
    for row in db
        .scan(
            "JournalEncounterSection",
            &[
                "ID",
                "JournalEncounterID",
                "Title_lang",
                "BodyText_lang",
                "OrderIndex",
                "ParentSectionID",
                "FirstChildSectionID",
                "NextSiblingSectionID",
                "Type",
                "IconCreatureDisplayInfoID",
                "UiModelSceneID",
                "SpellID",
                "IconFileDataID",
                "Flags",
                "IconFlags",
                "DifficultyMask",
            ],
            false,
        )?
        .iter()
    {
        data.sections.push(Section {
            id: row.num("ID")?,
            encounter_id: row.num("JournalEncounterID")?,
            title: row.text("Title_lang")?.to_owned(),
            body: row.text("BodyText_lang")?.to_owned(),
            order_index: row.num("OrderIndex")?,
            parent_id: row.num("ParentSectionID")?,
            first_child_id: row.num("FirstChildSectionID")?,
            next_sibling_id: row.num("NextSiblingSectionID")?,
            kind: row.num("Type")?,
            icon_creature_display_id: row.num("IconCreatureDisplayInfoID")?,
            model_scene_id: row.num("UiModelSceneID")?,
            spell_id: row.num("SpellID")?,
            icon_file_id: row.num("IconFileDataID")?,
            flags: row.num("Flags")?,
            icon_flags: row.num("IconFlags")?,
            difficulty_mask: row.int("DifficultyMask")?,
        });
    }
    for row in db
        .scan(
            "JournalEncounterItem",
            &[
                "ID",
                "JournalEncounterID",
                "ItemID",
                "FactionMask",
                "Flags",
                "DifficultyMask",
            ],
            false,
        )?
        .iter()
    {
        data.loot.push(Loot {
            id: row.num("ID")?,
            encounter_id: row.num("JournalEncounterID")?,
            item_id: row.num("ItemID")?,
            faction_mask: row.num("FactionMask")?,
            flags: row.num("Flags")?,
            difficulty_mask: row.num("DifficultyMask")?,
        });
    }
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
