// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_lfg_list_roles.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{encoding::json_to_lua_value, methods::table_get, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
const KEYS: [&str; 3] = ["tank", "healer", "dps"];
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::super::register_namespace(
        s,
        "C_LFGListRoles",
        &[
            ("GetRoles", |s| get(s, false)),
            ("GetSavedRoles", |s| get(s, true)),
            ("SetRoles", set),
        ],
    )
}
fn get(s: &mut LuaState, saved: bool) -> LuaResult<u32> {
    let h = sim(s)?;
    let g = &h.gameplay.group_finder;
    let [tank, healer, dps] = if saved {
        g.saved_list_roles
    } else {
        g.list_roles
    };
    drop(h);
    json_to_lua_value(
        s,
        serde_json::json!({"tank":tank,"healer":healer,"dps":dps}),
    )
    .into_stack(s)
}
fn set(s: &mut LuaState) -> LuaResult<u32> {
    let table = stack_val(s, 1);
    let mut roles = [false; 3];
    for (slot, key) in roles.iter_mut().zip(KEYS) {
        let Val::Bool(v) = table_get(s, table, key) else {
            return Err(lychee_lua_vm::runtime_error(format!(
                "roles.{key} must be boolean"
            )));
        };
        *slot = v;
    }
    if Option::<bool>::from_stack(s, 2)?.unwrap_or(false) {
        let allowed = crate::lua_api::globals::character::unit_roles(&*sim(s)?, "player");
        for (value, allow) in roles.iter_mut().zip(allowed) {
            *value &= allow;
        }
    }
    {
        let mut h = sim_mut(s)?;
        let g = &mut h.gameplay.group_finder;
        g.list_roles = roles;
        g.saved_list_roles = roles;
    }
    crate::lua_api::frame::event(s, "LFG_LIST_ROLE_UPDATE", &[])?;
    true.into_stack(s)
}
