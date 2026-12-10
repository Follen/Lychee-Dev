// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_stable_info, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;
use std::collections::BTreeMap;
#[derive(Default, Clone, Serialize)]
pub struct PetSpec {
    #[serde(rename = "specID")]
    pub id: u32,
    #[serde(rename = "specIndex")]
    pub index: u32,
    #[serde(rename = "specializationName")]
    pub name: String,
}
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pet {
    #[serde(rename = "slotID")]
    pub slot: u32,
    pub icon: u32,
    pub name: String,
    pub level: u32,
    pub family_name: String,
    pub specialization: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub pet_abilities: Vec<u32>,
    pub spec_abilities: Vec<u32>,
    #[serde(rename = "displayID")]
    pub display: u32,
    pub is_favorite: bool,
    pub is_exotic: bool,
    #[serde(rename = "uiModelSceneID")]
    pub scene: u32,
    pub pet_number: u32,
    #[serde(rename = "creatureID")]
    pub creature: u32,
    #[serde(rename = "specID")]
    pub spec: u32,
    pub loyalty_level: u32,
    #[serde(skip)]
    pub food: Vec<String>,
}
#[derive(Default)]
pub struct Stable {
    pub active: BTreeMap<u32, Pet>,
    pub stabled: BTreeMap<u32, Pet>,
    pub specs: Vec<PetSpec>,
    pub slots: u32,
    pub at_master: bool,
    pub bonus: bool,
    pub slot_cost: u32,
}
fn list(s: &mut LuaState, active: bool) -> LuaResult<u32> {
    let h = sim(s)?;
    let st = &h.gameplay.stable;
    let pets = if active { &st.active } else { &st.stabled };
    let rows = serde_json::json!(pets.values().collect::<Vec<_>>());
    drop(h);
    json_to_lua_value(s, rows).into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        s,
        "C_StableInfo",
        &[
            ("GetAvailablePetSpecInfos", |s| {
                let rows = serde_json::json!(sim(s)?.gameplay.stable.specs);
                json_to_lua_value(s, rows).into_stack(s)
            }),
            ("GetActivePetList", |s| list(s, true)),
            ("GetStabledPetList", |s| list(s, false)),
            ("GetNumActivePets", |s| {
                let n = sim(s)?.gameplay.stable.active.len() as u32;
                n.into_stack(s)
            }),
            ("GetNumStablePets", |s| {
                let n = sim(s)?.gameplay.stable.stabled.len() as u32;
                n.into_stack(s)
            }),
            ("GetStablePetInfo", |s| {
                let slot = u32::from_stack(s, 1)?;
                let h = sim(s)?;
                let st = &h.gameplay.stable;
                let value =
                    serde_json::json!(st.active.get(&slot).or_else(|| st.stabled.get(&slot)));
                drop(h);
                json_to_lua_value(s, value).into_stack(s)
            }),
            ("GetStablePetFoodTypes", |s| {
                let slot = u32::from_stack(s, 1)?;
                let h = sim(s)?;
                let st = &h.gameplay.stable;
                let food = st
                    .active
                    .get(&slot)
                    .or_else(|| st.stabled.get(&slot))
                    .map(|p| p.food.as_slice())
                    .unwrap_or_default();
                let value = serde_json::json!(food);
                drop(h);
                json_to_lua_value(s, value).into_stack(s)
            }),
            ("GetNumStableSlots", |s| {
                let n = sim(s)?.gameplay.stable.slots;
                n.into_stack(s)
            }),
            ("GetNextStableSlotCost", |s| {
                let n = sim(s)?.gameplay.stable.slot_cost;
                n.into_stack(s)
            }),
            ("IsAtStableMaster", |s| {
                let v = sim(s)?.gameplay.stable.at_master;
                v.into_stack(s)
            }),
            ("IsBonusPetSlotAvailable", |s| {
                let v = sim(s)?.gameplay.stable.bonus;
                v.into_stack(s)
            }),
            ("IsPetFavorite", |s| {
                let slot = u32::from_stack(s, 1)?;
                let h = sim(s)?;
                let st = &h.gameplay.stable;
                let v = st
                    .active
                    .get(&slot)
                    .or_else(|| st.stabled.get(&slot))
                    .is_some_and(|p| p.is_favorite);
                drop(h);
                v.into_stack(s)
            }),
        ],
    )
}
