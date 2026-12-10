// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/action_bar_api.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
c_ns_fns! { install, "C_ActionBar";
    "SetActionBarPage" => set_action_bar_page,
    "GetExtraBarIndex" => lua_get!(|state| 13),
    "GetMultiCastBarIndex" => lua_get!(|state| 7),
    "GetVehicleBarIndex" => sim_get!(gameplay.action_bar.pages.vehicle_bar_index),
    "GetOverrideBarIndex" => sim_get!(gameplay.action_bar.pages.override_bar_index),
    "GetTempShapeshiftBarIndex" => sim_get!(gameplay.action_bar.pages.temp_shapeshift_bar_index),
    "GetBonusBarIndex" => sim_get!(gameplay.action_bar.pages.bonus_bar_index),
    "GetBonusBarOffset" => lua_get!(|state| (current_bonus_bar_index(state) - 6).max(0)),
    "GetOverrideBarSkin" => sim_get!(gameplay.action_bar.pages.override_bar_skin),
    "HasVehicleActionBar" => sim_get!(gameplay.action_bar.pages.has_vehicle_action_bar),
    "HasOverrideActionBar" => sim_get!(gameplay.action_bar.pages.has_override_action_bar),
    "HasBonusActionBar" => sim_get!(gameplay.action_bar.pages.has_bonus_action_bar),
    "HasTempShapeshiftActionBar" => sim_get!(gameplay.action_bar.pages.has_temp_shapeshift_action_bar),
    "HasExtraActionBar" => sim_get!(gameplay.action_bar.pages.extra_spell.is_some()),
    "IsPossessBarVisible" => sim_get!(gameplay.action_bar.pages.possess_bar_visible),
    "ShouldOverrideBarShowHealthBar" => sim_get!(gameplay.action_bar.pages.override_bar_shows_health_bar),
    "ShouldOverrideBarShowManaBar" => sim_get!(gameplay.action_bar.pages.override_bar_shows_mana_bar),
}
fn set_action_bar_page(state: &mut LuaState) -> LuaResult<u32> {
    let page = some_or_return!(Option::<u32>::from_stack(state, 1)?, Ok(0));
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

fn current_bonus_bar_index(state: &mut LuaState) -> i32 {
    let namespace = table_get(state, Val::Table(state.global), "C_ActionBar");
    let get_bonus_bar_index = table_get(state, namespace, "GetBonusBarIndex");
    match call_function_state(state, get_bonus_bar_index, &[]) {
        Ok(Val::Num(n)) => n as i32,
        _ => 0,
    }
}
