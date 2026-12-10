// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/action_bar_api.rs, GPL-3.0-only).
use crate::c_api::register_namespace;
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    register_namespace(
        state,
        "C_ActionBar",
        &[
            ("SetActionBarPage", set_action_bar_page),
            ("GetExtraBarIndex", get_extra_bar_index),
            ("GetMultiCastBarIndex", get_multicast_bar_index),
            ("GetVehicleBarIndex", get_vehicle_bar_index),
            ("GetOverrideBarIndex", get_override_bar_index),
            ("GetTempShapeshiftBarIndex", get_temp_shapeshift_bar_index),
            ("GetBonusBarIndex", get_bonus_bar_index),
            ("GetBonusBarOffset", get_bonus_bar_offset),
            ("GetOverrideBarSkin", get_override_bar_skin),
            ("HasVehicleActionBar", has_vehicle_action_bar),
            ("HasOverrideActionBar", has_override_action_bar),
            ("HasBonusActionBar", has_bonus_action_bar),
            ("HasTempShapeshiftActionBar", has_temp_shapeshift_action_bar),
            ("HasExtraActionBar", has_extra_action_bar),
            ("IsPossessBarVisible", is_possess_bar_visible),
            (
                "ShouldOverrideBarShowHealthBar",
                should_override_bar_show_health_bar,
            ),
            (
                "ShouldOverrideBarShowManaBar",
                should_override_bar_show_mana_bar,
            ),
        ],
    )
}
fn set_action_bar_page(state: &mut LuaState) -> LuaResult<u32> {
    let Some(page) = Option::<u32>::from_stack(state, 1)? else {
        return Ok(0);
    };
    if page < 1 || page as i32 > 6 {
        return Ok(0);
    }
    let changed = {
        let mut sim = crate::lua_api::sim_mut(state)?;
        let was = sim.gameplay.action_bar.page;
        sim.gameplay.action_bar.page = page;
        was != page
    };
    if changed {
        crate::lua_api::frame::event(state, "ACTIONBAR_PAGE_CHANGED", &[])?;
    }
    Ok(0)
}

fn get_extra_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    (13).into_stack(state)
}

fn get_multicast_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    (7).into_stack(state)
}

fn get_vehicle_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .vehicle_bar_index;
    (index).into_stack(state)
}

fn get_override_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .override_bar_index;
    (index).into_stack(state)
}

fn get_temp_shapeshift_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .temp_shapeshift_bar_index;
    (index).into_stack(state)
}

fn get_bonus_bar_index(state: &mut LuaState) -> LuaResult<u32> {
    let bonus_bar_index = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .bonus_bar_index;
    (bonus_bar_index).into_stack(state)
}

fn get_bonus_bar_offset(state: &mut LuaState) -> LuaResult<u32> {
    let bonus_bar_index = current_bonus_bar_index(state);
    ((bonus_bar_index - 6).max(0)).into_stack(state)
}

fn get_override_bar_skin(state: &mut LuaState) -> LuaResult<u32> {
    let override_bar_skin = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .override_bar_skin;
    match override_bar_skin {
        Some(skin) => (skin).into_stack(state),
        None => Val::Nil.into_stack(state),
    }
}

fn has_vehicle_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let has_vehicle_action_bar = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .has_vehicle_action_bar;
    (has_vehicle_action_bar).into_stack(state)
}

fn has_override_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let has_override_action_bar = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .has_override_action_bar;
    (has_override_action_bar).into_stack(state)
}

fn has_bonus_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let has_bonus_action_bar = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .has_bonus_action_bar;
    (has_bonus_action_bar).into_stack(state)
}

fn has_temp_shapeshift_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let has_temp_shapeshift_action_bar = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .has_temp_shapeshift_action_bar;
    (has_temp_shapeshift_action_bar).into_stack(state)
}

fn has_extra_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let granted = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .extra_spell
        .is_some();
    (granted).into_stack(state)
}

fn is_possess_bar_visible(state: &mut LuaState) -> LuaResult<u32> {
    let visible = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .possess_bar_visible;
    (visible).into_stack(state)
}

fn should_override_bar_show_health_bar(state: &mut LuaState) -> LuaResult<u32> {
    let shows = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .override_bar_shows_health_bar;
    (shows).into_stack(state)
}

fn should_override_bar_show_mana_bar(state: &mut LuaState) -> LuaResult<u32> {
    let shows = borrow_state(state)?
        .gameplay
        .action_bar
        .pages
        .override_bar_shows_mana_bar;
    (shows).into_stack(state)
}

fn current_bonus_bar_index(state: &mut LuaState) -> i32 {
    let namespace = table_get(state, Val::Table(state.global), "C_ActionBar");
    let get_bonus_bar_index = table_get(state, namespace, "GetBonusBarIndex");
    match call_function_state(state, get_bonus_bar_index, &[]) {
        Ok(Val::Num(n)) => n as i32,
        _ => 0,
    }
}
