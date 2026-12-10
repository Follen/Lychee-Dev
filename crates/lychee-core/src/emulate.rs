//! Client-data records shared by the offline reader and the emulator's provider port.

pub mod journal;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSceneRecord {
    pub scene_type: i32,
    pub cameras: Vec<u32>,
    pub actors: Vec<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstantItemRecord {
    pub class_id: u32,
    pub subclass_id: u32,
    pub class_name: String,
    pub subclass_name: String,
    pub inventory_type: u8,
    pub icon_id: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FogOfWarInfo {
    pub background_atlas: Option<String>,
    pub mask_atlas: Option<String>,
    pub mask_scalar: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecializationRecord {
    pub id: u32,
    pub class_id: u32,
    pub order: u32,
    pub name: String,
    pub female_name: String,
    pub description: String,
    pub icon: u32,
    pub role: u8,
    pub primary_stat: u32,
    pub mastery_spells: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetAbilityRecord {
    pub name: String,
    pub icon: u32,
    pub pet_type: i32,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PetAbilityCatalog {
    pub abilities: std::collections::BTreeMap<u32, PetAbilityRecord>,
    pub species: std::collections::BTreeMap<u32, Vec<(u32, u32)>>,
}
