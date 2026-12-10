// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_district_utils.rs, GPL-3.0-only).
use crate::lua_api::methods::{create_string, create_table, table_set};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Clone, Default)]
pub struct SuperDistrictInfo {
    pub super_district_id: i32,
    pub display_name: String,
    pub description: String,
    pub icon_file_data_id: u32,
    pub disallow_login: bool,
    pub no_realms_available: bool,
    pub override_bg_atlas: String,
    pub override_bg_glow_atlas: String,
}

fn available_superdistricts(state: &mut LuaState) -> LuaResult<u32> {
    let sim = sim(state)?;
    let districts: Vec<_> = sim
        .gameplay
        .available_super_district_ids
        .iter()
        .filter_map(|id| sim.gameplay.super_district_info_by_id.get(id).cloned())
        .collect();
    drop(sim);
    let result = create_table(state);
    state.push(result);
    for (index, info) in districts.iter().enumerate() {
        let record = create_table(state);
        crate::c_api::set_table_array(state, result, index as i64 + 1, record);
        populate_super_district_info(state, record, info);
    }
    Ok(1)
}

fn populate_super_district_info(state: &mut LuaState, result: Val, info: &SuperDistrictInfo) {
    set_super_district_identity_fields(state, result, info);
    set_super_district_access_fields(state, result, info);
    set_super_district_background_fields(state, result, info);
}

fn set_super_district_identity_fields(state: &mut LuaState, table: Val, info: &SuperDistrictInfo) {
    table_set(
        state,
        table,
        "superDistrictID",
        Val::Num(f64::from(info.super_district_id)),
    );
    set_string_field(state, table, "displayName", &info.display_name);
    set_string_field(state, table, "description", &info.description);
    table_set(
        state,
        table,
        "iconFileDataID",
        Val::Num(f64::from(info.icon_file_data_id)),
    );
}

fn set_super_district_access_fields(state: &mut LuaState, table: Val, info: &SuperDistrictInfo) {
    table_set(
        state,
        table,
        "disallowLogin",
        Val::Bool(info.disallow_login),
    );
    table_set(
        state,
        table,
        "noRealmsAvailable",
        Val::Bool(info.no_realms_available),
    );
}

fn set_super_district_background_fields(
    state: &mut LuaState,
    table: Val,
    info: &SuperDistrictInfo,
) {
    set_string_field(state, table, "overrideBgAtlas", &info.override_bg_atlas);
    set_string_field(
        state,
        table,
        "overrideBgGlowAtlas",
        &info.override_bg_glow_atlas,
    );
}

fn set_string_field(state: &mut LuaState, table: Val, field: &str, value: &str) {
    let value = create_string(state, value);
    table_set(state, table, field, value);
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_DistrictUtils",
        &[("GetAvailableSuperDistricts", available_superdistricts)],
    )
}
