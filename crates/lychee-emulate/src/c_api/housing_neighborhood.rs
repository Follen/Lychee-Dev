// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/location.rs, GPL-3.0-only).
use crate::lua_api::methods::create_string;
use crate::lua_api::sim;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Clone, Debug, Default)]
pub struct LocationState {
    pub inside_plot: bool,
    pub on_neighborhood_map: bool,
    pub current_neighborhood_guid: Option<String>,
    pub current_neighborhood_name: String,
}

fn current_neighborhood_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = sim(state)?
        .gameplay
        .housing
        .location
        .current_neighborhood_name
        .clone();
    let value = create_string(state, &name);
    state.push(value);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HousingNeighborhood",
        &[
            ("IsNeighborhoodManager", |s| {
                let value = sim(s)?.gameplay.housing.neighborhood_manager;
                crate::bridge::IntoStack::into_stack(value, s)
            }),
            ("GetNeighborhoodName", current_neighborhood_name),
        ],
    )
}
