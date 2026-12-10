// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_cinematic_list.rs, GPL-3.0-only).
use crate::c_api::set_table_array;
use crate::lua_api::methods::{create_string, create_table, table_set};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct UiCinematic {
    pub expansion: i32,
    pub movie_ids: Vec<i32>,
    pub button_up_atlas: String,
    pub button_down_atlas: String,
    pub title: Option<String>,
    pub disable_auto_play: bool,
    pub order_id: i32,
}

fn project_catalog(state: &mut LuaState) -> LuaResult<u32> {
    let entries = sim(state)?.gameplay.ui_cinematics.clone();
    let catalog = create_table(state);
    for (index, entry) in entries.iter().enumerate() {
        let row = project_cinematic(state, entry);
        set_table_array(state, catalog, index as i64 + 1, row);
    }
    state.push(catalog);
    Ok(1)
}

fn project_cinematic(state: &mut LuaState, entry: &UiCinematic) -> Val {
    let row = create_table(state);
    table_set(
        state,
        row,
        "expansion",
        Val::Num(f64::from(entry.expansion)),
    );
    table_set(state, row, "orderID", Val::Num(f64::from(entry.order_id)));
    table_set(
        state,
        row,
        "disableAutoPlay",
        Val::Bool(entry.disable_auto_play),
    );
    let up = create_string(state, &entry.button_up_atlas);
    let down = create_string(state, &entry.button_down_atlas);
    table_set(state, row, "buttonUpAtlas", up);
    table_set(state, row, "buttonDownAtlas", down);
    if let Some(title) = &entry.title {
        let title = create_string(state, title);
        table_set(state, row, "title", title);
    }
    let ids = create_table(state);
    for (index, id) in entry.movie_ids.iter().enumerate() {
        set_table_array(state, ids, index as i64 + 1, Val::Num(f64::from(*id)));
    }
    table_set(state, row, "movieIDs", ids);
    row
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_CinematicList",
        &[("GetUICinematicList", project_catalog)],
    )
}
