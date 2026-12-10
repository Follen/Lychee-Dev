// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_perks_program.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

use crate::lua_api::methods::create_table;

#[derive(Debug, Default)]
pub struct PerksProgramState {
    pub vendor_items: Vec<serde_json::Value>,
    pub categories: Vec<SuppliedCategory>,
    pub currency_amount: i64,
    pub pending_chest_rewards: Vec<serde_json::Value>,
    pub feature_enabled: bool,
    pub client_available: bool,
    pub frozen_item: Option<u32>,
    pub dragged_item: Option<u32>,
    pub attack_toggle: bool,
    pub mount_toggle: bool,
    pub requests: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuppliedCategory {
    #[serde(rename = "ID")]
    pub id: i32,
    pub display_name: String,
    #[serde(rename = "defaultUIModelSceneID")]
    pub default_ui_model_scene_id: u32,
}

fn frozen_item_info(state: &mut LuaState) -> LuaResult<u32> {
    let info = {
        let sim = sim(state)?;
        let model = &sim.gameplay.perks_program;
        model
            .frozen_item
            .and_then(|id| {
                model
                    .vendor_items
                    .iter()
                    .find(|item| vendor_item_id(item) == Some(id))
            })
            .cloned()
    };
    let Some(info) = info else { return Ok(0) };
    push_vendor_item_info(state, &info)
}

fn is_frozen_item(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let frozen = sim(state)?.gameplay.perks_program.frozen_item == Some(id);
    state.push(Val::Bool(frozen));
    Ok(1)
}

fn vendor_item_id(item: &serde_json::Value) -> Option<u32> {
    u32::try_from(item.get("perksVendorItemID")?.as_u64()?).ok()
}

fn dragged_item(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?.gameplay.perks_program.dragged_item.unwrap_or(0);
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}

fn reset_held_item(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.perks_program.dragged_item = None;
    Ok(0)
}

fn read_vendor_item_ids(state: &mut LuaState) -> LuaResult<u32> {
    let vendor_items = sim(state)?.gameplay.perks_program.vendor_items.clone();
    let values = vendor_items
        .iter()
        .filter_map(|item| {
            item.get("perksVendorItemID")
                .and_then(serde_json::Value::as_f64)
        })
        .map(Val::Num)
        .collect();
    push_sequence(state, values)
}

fn find_vendor_item_info(state: &mut LuaState) -> LuaResult<u32> {
    let vendor_item_id = f64::from_stack(state, 1)?;
    let vendor_items = sim(state)?.gameplay.perks_program.vendor_items.clone();
    let info = vendor_items.iter().find(|item| {
        item.get("perksVendorItemID")
            .and_then(serde_json::Value::as_f64)
            == Some(vendor_item_id)
    });
    match info {
        Some(info) => push_vendor_item_info(state, info),
        None => Ok(0),
    }
}

fn push_vendor_item_info(state: &mut LuaState, item: &serde_json::Value) -> LuaResult<u32> {
    let value = crate::lua_api::encoding::json_to_lua_value(state, item.clone());
    state.push(value);
    Ok(1)
}

fn read_currency_amount(state: &mut LuaState) -> LuaResult<u32> {
    let amount = sim(state)?.gameplay.perks_program.currency_amount;
    state.push(Val::Num(amount as f64));
    Ok(1)
}

fn read_pending_chest_rewards(state: &mut LuaState) -> LuaResult<u32> {
    let rewards = sim(state)?
        .gameplay
        .perks_program
        .pending_chest_rewards
        .clone();
    push_json_sequence(state, &rewards)
}

fn request_pending_chest_rewards(state: &mut LuaState) -> LuaResult<u32> {
    let (feature_enabled, client_available) = {
        let state = sim(state)?;
        (
            state.gameplay.perks_program.feature_enabled,
            state.gameplay.perks_program.client_available,
        )
    };
    if !client_available {
        return Ok(0);
    }
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever && !feature_enabled {
        return Ok(0);
    }

    dispatch_event(state, "CHEST_REWARDS_UPDATED_FROM_SERVER")?;
    dispatch_event(state, "PERKS_PROGRAM_DATA_REFRESH")?;
    Ok(0)
}

fn dispatch_event(state: &mut LuaState, event: &'static str) -> LuaResult<()> {
    crate::lua_api::frame::event(state, event, &[])
}

fn push_sequence(state: &mut LuaState, values: Vec<Val>) -> LuaResult<u32> {
    let sequence = create_table(state);
    let Val::Table(table) = sequence else {
        unreachable!("new Lua table must be a table")
    };
    for (index, value) in values.into_iter().enumerate() {
        crate::lua_api::methods::table_set_num(state, table, (index + 1) as f64, value);
    }
    state.push(sequence);
    Ok(1)
}

fn push_json_sequence(state: &mut LuaState, values: &[serde_json::Value]) -> LuaResult<u32> {
    let sequence = create_table(state);
    let Val::Table(table) = sequence else {
        unreachable!("new Lua table must be a table")
    };
    for (index, value) in values.iter().enumerate() {
        let value = crate::lua_api::encoding::json_to_lua_value(state, value.clone());
        crate::lua_api::methods::table_set_num(state, table, (index + 1) as f64, value);
    }
    state.push(sequence);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_PerksProgram",
        &[
            ("GetAvailableVendorItemIDs", read_vendor_item_ids),
            ("GetVendorItemInfo", find_vendor_item_info),
            ("GetCurrencyAmount", read_currency_amount),
            ("GetPendingChestRewards", read_pending_chest_rewards),
            ("RequestPendingChestRewards", request_pending_chest_rewards),
            ("GetFrozenPerksVendorItemInfo", frozen_item_info),
            ("GetDraggedPerksVendorItem", dragged_item),
            ("IsFrozenPerksVendorItem", is_frozen_item),
            ("ResetHeldItemDragAndDrop", reset_held_item),
        ],
    )
}
