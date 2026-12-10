// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal.rs, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use mutations::selected;
mod abilities;
mod links;
mod loadout;
mod mutations;
mod queries;
mod summon;
#[derive(Debug, Clone)]
pub struct PetData {
    pub pet_id: String,
    pub species_id: u32,
    pub name: String,
    pub icon: u32,
    /// Zero-based BattlePetSpecies type enum.
    pub pet_type: i32,
    /// Supplied one-based journal source index, when known.
    pub source_index: Option<i32>,
    pub level: i32,
    pub quality: i32,
    pub is_collected: bool,
    /// Player-assigned name; `None` shows the species name.
    pub custom_name: Option<String>,
    pub is_favorite: bool,
    /// Supplied release eligibility, not a species-derived restriction.
    pub release_allowed: bool,
    /// Species may be assigned to housing decor (12.1.0 `canAttachToDecor`).
    pub can_attach_to_decor: bool,
    /// Species model scale (12.1.0 `creatureModelScale`); `None` when unset.
    pub creature_model_scale: Option<f64>,
}
impl PetData {
    /// This catalog uses the species key as its journal display ID projection.
    /// An owned record without a species key has no display data.
    pub(crate) fn journal_display_id(&self) -> Option<u32> {
        (self.species_id != 0).then_some(self.species_id)
    }

    /// INFERRED R88h75: DB2 BattlePetSpecies.PetTypeEnum is zero-based;
    /// PetJournal's public luaIndex and icon suffix table are one-based.
    pub fn pet_type_index(&self) -> i32 {
        self.pet_type + 1
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]

pub struct PetFilters {
    collection: [bool; 4],
    families: [bool; 10],
    sources: [bool; 10],
}

impl Default for PetFilters {
    fn default() -> Self {
        Self {
            collection: [true; 4],
            families: [true; 10],
            sources: [true; 10],
        }
    }
}

impl PetFilters {
    pub(super) fn includes(&self, pet: &PetData) -> bool {
        let collection_filter = if pet.is_collected { 0 } else { 1 };
        let battle_filter = if pet.quality > 0 { 2 } else { 3 };
        self.collection[collection_filter]
            && self.collection[battle_filter]
            && selected(&self.families, pet.pet_type_index())
            && pet.source_index.map_or_else(
                || self.sources.iter().any(|flag| *flag),
                |index| selected(&self.sources, index),
            )
    }
}
#[derive(Default)]
pub struct PetJournal {
    pub loadout: [Option<loadout::LoadoutPet>; 3],
    pub pending_fanfare: std::collections::BTreeSet<String>,
    pub retired_ids: std::collections::BTreeSet<String>,
    pub entries: Vec<PetData>,
    pub summoned: Option<String>,
    pub filters: PetFilters,
    pub search: String,
    pub sort_parameter: i32,
    pub species_limits: std::collections::BTreeMap<u32, u32>,
}
fn displayed_pets(sim: &SimState) -> impl Iterator<Item = &PetData> {
    let journal = &sim.gameplay.pets;
    let mut pets: Vec<_> = journal
        .entries
        .iter()
        .filter(|pet| {
            journal.filters.includes(pet) && pet.name.to_lowercase().contains(&journal.search)
        })
        .collect();
    sort_pets(&mut pets, journal.sort_parameter);
    pets.into_iter()
}
fn set_search_filter(state: &mut LuaState) -> LuaResult<u32> {
    let v = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let search = val_to_string(state, v)
        .ok_or_else(|| lychee_lua_vm::runtime_error("expected a search string"))?
        .trim()
        .to_lowercase();
    let mut host = borrow_state_mut(state)?;
    if host.gameplay.pets.search != search {
        host.gameplay.pets.search = search;
        drop(host);
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?
    }
    Ok(0)
}
fn search_filter(state: &mut LuaState) -> LuaResult<u32> {
    let s = borrow_state(state)?.gameplay.pets.search.clone();
    s.into_stack(state)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    links::install(state)?;
    abilities::install(state)?;
    loadout::install(state)?;
    super::register_namespace(
        state,
        "C_PetJournal",
        &[
            ("GetNumPetsNeedingFanfare", |s| {
                let n = crate::lua_api::sim(s)?.gameplay.pets.pending_fanfare.len() as u32;
                crate::bridge::IntoStack::into_stack(n, s)
            }),
            ("GetNumPets", queries::pet_get_num_pets),
            ("GetNumPetTypes", queries::pet_get_num_pet_types),
            ("GetNumPetSources", queries::pet_get_num_pet_sources),
            ("GetNumCollectedInfo", queries::pet_get_num_collected_info),
            ("GetPetInfoByIndex", queries::pet_get_info_by_index),
            ("GetPetInfoByPetID", queries::pet_get_info_by_pet_id),
            ("GetPetInfoBySpeciesID", queries::pet_get_info_by_species_id),
            (
                "GetPetModelSceneInfoBySpeciesID",
                queries::pet_get_model_scene_info_by_species_id,
            ),
            ("GetPetStats", queries::pet_get_stats),
            ("SetSearchFilter", set_search_filter),
            ("GetSearchFilter", search_filter),
            ("PetCanBeReleased", pet_can_be_released),
            ("GetOwnedBattlePetString", owned_pet_string),
            ("IsCurrentlySummoned", is_currently_summoned),
            ("GetOwnedPetIDs", get_owned_pet_ids),
            ("GetPetInfoTableByPetID", pet_get_info_table_by_pet_id),
            (
                "GetPetInfoTableBySpeciesID",
                pet_get_info_table_by_species_id,
            ),
            ("FindPetIDByName", summon::find_pet_id_by_name),
            ("PetIsSummonable", summon::is_summonable),
            ("GetSummonedPetGUID", summon::summoned_guid),
            ("SummonPetByGUID", summon::summon_pet),
            ("SummonRandomPet", summon::summon_random_pet),
            ("DismissSummonedPet", summon::dismiss_pet),
            ("PickupPet", pickup_pet),
            ("PickupSummonRandomPet", pickup_random_pet),
            ("SetFavorite", mutations::set_favorite),
            ("PetIsFavorite", mutations::is_favorite),
            ("HasFavoritePets", mutations::has_favorites),
            ("SetCustomName", mutations::set_custom_name),
            ("SetFilterChecked", mutations::set_filter),
            ("IsFilterChecked", mutations::is_filter_checked),
            ("SetDefaultFilters", mutations::reset_filters),
            ("IsUsingDefaultFilters", mutations::uses_default_filters),
            ("IsPetTypeChecked", mutations::is_family),
            ("IsPetSourceChecked", mutations::is_source),
            ("SetPetTypeFilter", mutations::set_family),
            ("SetPetSourceChecked", mutations::set_source),
            ("SetAllPetTypesChecked", mutations::set_all_families),
            ("SetAllPetSourcesChecked", mutations::set_all_sources),
            ("GetPetSortParameter", mutations::get_sort),
            ("SetPetSortParameter", mutations::set_sort),
        ],
    )
}
fn sort_pets(pets: &mut [&PetData], parameter: i32) {
    pets.sort_by(|a, b| match parameter {
        1 => a.name.cmp(&b.name),
        2 => b.level.cmp(&a.level),
        3 => b.quality.cmp(&a.quality),
        4 => a.pet_type.cmp(&b.pet_type),
        _ => std::cmp::Ordering::Equal,
    });
}

fn pet_can_be_released(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = val_to_string(state, stack_val(state, 1))
        .and_then(|guid| find_pet_by_pet_id(state, &guid))
        .is_some_and(|pet| pet.is_collected && pet.release_allowed);
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn owned_pet_string(state: &mut LuaState) -> LuaResult<u32> {
    let species = u32::from_stack(state, 1)?;
    let (count, limit) = {
        let sim = borrow_state(state)?;
        let Some(&limit) = sim.gameplay.pets.species_limits.get(&species) else {
            return Ok(0);
        };
        let count = sim
            .gameplay
            .pets
            .entries
            .iter()
            .filter(|p| p.species_id == species && p.is_collected)
            .count();
        (count, limit)
    };
    let template = table_get(state, Val::Table(state.global), "ITEM_PET_KNOWN");
    let template = val_to_string(state, template)
        .ok_or_else(|| lychee_lua_vm::runtime_error("missing ITEM_PET_KNOWN"))?;
    let text = template
        .replacen("%d", &count.to_string(), 1)
        .replacen("%d", &limit.to_string(), 1);
    let value = create_string(state, &text);
    state.push(value);
    Ok(1)
}

fn is_currently_summoned(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let pet_guid = val_to_string(state, value).ok_or_else(|| {
        lychee_lua_vm::runtime_error("C_PetJournal.IsCurrentlySummoned requires a petID")
    })?;
    let is_summoned =
        borrow_state(state)?.gameplay.pets.summoned.as_deref() == Some(pet_guid.as_str());
    state.push(lychee_lua_vm::Val::Bool(is_summoned));
    Ok(1)
}

fn get_owned_pet_ids(state: &mut LuaState) -> LuaResult<u32> {
    use crate::lua_api::methods::{create_string, create_table};
    let ids = borrow_state(state)?
        .gameplay
        .pets
        .entries
        .iter()
        .filter(|pet| pet.is_collected)
        .map(|pet| pet.pet_id.clone())
        .collect::<Vec<_>>();
    let result = create_table(state);
    for (index, id) in ids.iter().enumerate() {
        let guid = create_string(state, id);
        super::set_table_array(state, result, index as i64 + 1, guid);
    }
    state.push(result);
    Ok(1)
}

pub(crate) fn custom_name_val(state: &mut LuaState, pet: &PetData) -> Val {
    match &pet.custom_name {
        Some(name) => create_string(state, name),
        None => Val::Nil,
    }
}

pub(crate) fn find_pet_by_pet_id(state: &LuaState, pet_id: &str) -> Option<PetData> {
    if pet_id.is_empty() {
        return None;
    }
    let st = borrow_state(state).ok()?;
    st.gameplay
        .pets
        .entries
        .iter()
        .find(|pet| pet.pet_id == pet_id)
        .cloned()
}

pub(crate) fn find_pet_by_species_id(state: &LuaState, species_id: u32) -> Option<PetData> {
    let st = borrow_state(state).ok()?;
    st.gameplay
        .pets
        .entries
        .iter()
        .find(|pet| pet.species_id == species_id)
        .cloned()
}

fn push_pet_info_table(state: &mut LuaState, pet: &PetData, owned: bool) -> u32 {
    let info = create_table(state);
    state.push(info);
    encode_species_fields(state, info, pet);
    if owned {
        encode_owned_fields(state, info, pet);
    }
    1
}

fn pet_get_info_table_by_species_id(state: &mut LuaState) -> LuaResult<u32> {
    let species_id = u32::from_stack(state, 1)?;
    let Some(pet) = find_pet_by_species_id(state, species_id) else {
        return Ok(0);
    };
    Ok(push_pet_info_table(state, &pet, false))
}

fn pet_get_info_table_by_pet_id(state: &mut LuaState) -> LuaResult<u32> {
    let pet_id = String::from_stack(state, 1)?;
    let Some(pet) = find_pet_by_pet_id(state, &pet_id) else {
        return Ok(0);
    };
    Ok(push_pet_info_table(state, &pet, true))
}

fn encode_species_fields(state: &mut LuaState, info: Val, pet: &PetData) {
    let name = create_string(state, &pet.name);
    table_set(state, info, "name", name);
    // INFERRED: no display/creature/source data is modeled; the legacy
    // GetPetInfoByPetID returns use speciesID and empty strings the same way.
    for field in ["sourceText", "description"] {
        let empty = create_string_static(state, "");
        table_set(state, info, field, empty);
    }
    for (field, value) in [
        ("speciesID", f64::from(pet.species_id)),
        ("displayID", f64::from(pet.species_id)),
        ("creatureID", f64::from(pet.species_id)),
        ("icon", f64::from(pet.icon)),
        ("petType", f64::from(pet.pet_type_index())),
    ] {
        table_set(state, info, field, Val::Num(value));
    }
    encode_species_flags(state, info, pet);
}

fn encode_species_flags(state: &mut LuaState, info: Val, pet: &PetData) {
    for (field, value) in [
        ("canBattle", pet.quality > 0),
        // INFERRED: trade/uniqueness flags are not modeled per species.
        ("tradable", false),
        ("unique", false),
        ("obtainable", true),
        ("canAttachToDecor", pet.can_attach_to_decor),
    ] {
        table_set(state, info, field, Val::Bool(value));
    }
    if let Some(scale) = pet.creature_model_scale {
        table_set(state, info, "creatureModelScale", Val::Num(scale));
    }
}

fn encode_owned_fields(state: &mut LuaState, info: Val, pet: &PetData) {
    let custom_name = custom_name_val(state, pet);
    table_set(state, info, "customName", custom_name);
    for (field, value) in [
        ("petLevel", f64::from(pet.level)),
        ("xp", PET_XP),
        ("maxXP", PET_MAX_XP),
    ] {
        table_set(state, info, field, Val::Num(value));
    }
    table_set(state, info, "isFavorite", Val::Bool(pet.is_favorite));
    // INFERRED: only owned, non-wild pets are modeled.
    table_set(state, info, "isWild", Val::Bool(false));
}

pub(crate) fn pet_stats(pet: &PetData) -> (i32, i32, i32, i32) {
    let level = pet.level.max(1);
    let rarity = pet.quality.max(1);
    let max_health =
        BASE_PET_HEALTH + (level * PET_HEALTH_PER_LEVEL) + (rarity * PET_HEALTH_PER_RARITY);
    let attack = BASE_PET_ATTACK + (level * PET_ATTACK_PER_LEVEL) + rarity;
    let speed = BASE_PET_SPEED + level + rarity;
    (max_health, attack, speed, rarity)
}
pub(crate) const PET_XP: f64 = 0.0;
pub(crate) const PET_MAX_XP: f64 = 100.0;
const BASE_PET_HEALTH: i32 = 100;
const PET_HEALTH_PER_LEVEL: i32 = 20;
const PET_HEALTH_PER_RARITY: i32 = 10;
const BASE_PET_ATTACK: i32 = 10;
const PET_ATTACK_PER_LEVEL: i32 = 2;
const BASE_PET_SPEED: i32 = 10;

fn pickup_pet(s: &mut LuaState) -> LuaResult<u32> {
    use crate::lua_api::globals::cursor::{Cursor, place};
    let id = String::from_stack(s, 1)?;
    if find_pet_by_pet_id(s, &id).is_some_and(|pet| pet.is_collected) {
        place(s, Some(Cursor::BattlePet(id)))?;
    }
    Ok(0)
}
fn pickup_random_pet(s: &mut LuaState) -> LuaResult<u32> {
    use crate::lua_api::globals::cursor::{Cursor, place};
    if borrow_state(s)?
        .gameplay
        .pets
        .entries
        .iter()
        .any(|p| p.is_collected)
    {
        place(
            s,
            Some(Cursor::Spell {
                spell_id: 243819,
                book_slot: 0,
            }),
        )?;
    }
    Ok(0)
}
