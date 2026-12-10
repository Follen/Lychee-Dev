// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_azerite_empowered_item.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct AzeriteEmpoweredItemState {
    pub respec_cost: i64,
    pub heart_equipped: bool,
    pub spec_available: BTreeMap<(i32, i32), bool>,
    pub empowered_items: BTreeSet<i32>,
}

fn get_azerite_empowered_item_respec_cost(state: &mut LuaState) -> LuaResult<u32> {
    let cost = sim(state)?.gameplay.azerite_empowered.respec_cost;
    state.push(Val::Num(cost as f64));
    Ok(1)
}

fn is_heart_of_azeroth_equipped(state: &mut LuaState) -> LuaResult<u32> {
    let equipped = sim(state)?.gameplay.azerite_empowered.heart_equipped;
    state.push(Val::Bool(equipped));
    Ok(1)
}

fn is_power_available_for_spec(state: &mut LuaState) -> LuaResult<u32> {
    let power_id = i32::from_stack(state, 1)?;
    let spec_id = i32::from_stack(state, 2)?;
    let available = sim(state)?
        .gameplay
        .azerite_empowered
        .spec_available
        .get(&(power_id, spec_id))
        .copied()
        .unwrap_or(true);
    state.push(Val::Bool(available));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_AzeriteEmpoweredItem",
        &[
            ("IsAzeriteEmpoweredItemByID", |s| {
                let id = i32::from_stack(s, 1)?;
                let found = sim(s)?
                    .gameplay
                    .azerite_empowered
                    .empowered_items
                    .contains(&id);
                s.push(Val::Bool(found));
                Ok(1)
            }),
            (
                "GetAzeriteEmpoweredItemRespecCost",
                get_azerite_empowered_item_respec_cost,
            ),
            ("IsHeartOfAzerothEquipped", is_heart_of_azeroth_equipped),
            ("IsPowerAvailableForSpec", is_power_available_for_spec),
        ],
    )
}
