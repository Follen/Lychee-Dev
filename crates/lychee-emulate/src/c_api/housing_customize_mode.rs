// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/exterior.rs, GPL-3.0-only).
use crate::{bridge::IntoStack, lua_api::sim};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HousingCustomizeMode",
        &[("IsHouseExteriorDoorHovered", |s| {
            let value = sim(s)?.gameplay.housing.exterior_door_hovered;
            value.into_stack(s)
        })],
    )
}
