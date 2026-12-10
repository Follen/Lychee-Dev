// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (encounter journal record and ordering contracts, GPL-3.0-only).
#[derive(Debug, Clone, Default)]
pub struct Tier {
    pub id: u32,
    pub name: String,
    pub expansion: u32,
    pub order: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Instance {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub map_id: u32,
    pub bg_file_id: u32,
    pub button_file_id: u32,
    pub button_small_file_id: u32,
    pub lore_file_id: u32,
    pub flags: u32,
    pub area_id: u32,
    pub is_raid: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Encounter {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub instance_id: u32,
    pub dungeon_encounter_id: u32,
    pub order_index: u32,
    pub first_section_id: u32,
    pub map_x: f32,
    pub map_y: f32,
    pub ui_map_id: u32,
    pub flags: u32,
    pub difficulty_mask: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Creature {
    pub id: u32,
    pub encounter_id: u32,
    pub name: String,
    pub description: String,
    pub display_id: u32,
    pub icon_file_id: u32,
    pub order_index: u32,
    pub model_scene_id: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Section {
    pub id: u32,
    pub encounter_id: u32,
    pub title: String,
    pub body: String,
    pub order_index: u32,
    pub parent_id: u32,
    pub first_child_id: u32,
    pub next_sibling_id: u32,
    pub kind: u8,
    pub icon_creature_display_id: u32,
    pub model_scene_id: u32,
    pub spell_id: u32,
    pub icon_file_id: u32,
    pub flags: u32,
    pub icon_flags: u32,
    pub difficulty_mask: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Loot {
    pub id: u32,
    pub encounter_id: u32,
    pub item_id: u32,
    pub faction_mask: i32,
    pub flags: u32,
    pub difficulty_mask: u32,
}

#[derive(Debug, Clone, Default)]
pub struct TierInstance {
    pub tier_id: u32,
    pub tier_order: u32,
    pub instance_id: u32,
    pub order_index: u32,
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub tiers: Vec<Tier>,
    pub instances: Vec<Instance>,
    pub encounters: Vec<Encounter>,
    pub creatures: Vec<Creature>,
    pub sections: Vec<Section>,
    pub loot: Vec<Loot>,
    pub tier_instances: Vec<TierInstance>,
}
impl Catalog {
    pub fn tier_by_order(&self, order: u32) -> Option<&Tier> {
        self.tiers.iter().find(|t| t.order == order)
    }

    pub fn instance_by_id(&self, id: u32) -> Option<&Instance> {
        self.instances.iter().find(|row| row.id == id)
    }

    pub fn encounter_by_id(&self, id: u32) -> Option<&Encounter> {
        self.encounters.iter().find(|e| e.id == id)
    }

    pub fn section_by_id(&self, id: u32) -> Option<&Section> {
        self.sections.iter().find(|row| row.id == id)
    }

    pub fn instances_for_tier(&self, tier_order: u32, is_raid: bool) -> Vec<&Instance> {
        let mut rows: Vec<(&TierInstance, &Instance)> = self
            .tier_instances
            .iter()
            .filter(|t| t.tier_order == tier_order)
            .filter_map(|t| self.instance_by_id(t.instance_id).map(|i| (t, i)))
            .filter(|(_, i)| i.is_raid == is_raid)
            .collect();
        rows.sort_by_key(|(t, _)| t.order_index);
        rows.into_iter().map(|(_, i)| i).collect()
    }

    pub fn encounters_for_instance(&self, instance_id: u32) -> Vec<&Encounter> {
        let mut rows: Vec<&Encounter> = self
            .encounters
            .iter()
            .filter(|e| e.instance_id == instance_id)
            .collect();
        rows.sort_by_key(|e| e.order_index);
        rows
    }

    pub fn creatures_for_encounter(&self, encounter_id: u32) -> Vec<&Creature> {
        let mut rows: Vec<&Creature> = self
            .creatures
            .iter()
            .filter(|c| c.encounter_id == encounter_id)
            .collect();
        rows.sort_by_key(|c| c.order_index);
        rows
    }

    pub fn loot_for_encounter(&self, encounter_id: u32) -> Vec<&Loot> {
        self.loot
            .iter()
            .filter(|l| l.encounter_id == encounter_id)
            .collect()
    }
}
