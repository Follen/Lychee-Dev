// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_cinematic_list.rs, GPL-3.0-only).
use crate::lua_api::methods::{create_string, table_set};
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
    lua_values!(
        state,
        lua_array!(state, entry in entries.iter() => project_cinematic(state, entry))
    )
}

fn project_cinematic(state: &mut LuaState, entry: &UiCinematic) -> Val {
    let row = lua_obj!(state, {
        "expansion" => Val::Num(f64::from(entry.expansion)),
        "orderID" => Val::Num(f64::from(entry.order_id)),
        "disableAutoPlay" => Val::Bool(entry.disable_auto_play),
    });
    let up = create_string(state, &entry.button_up_atlas);
    let down = create_string(state, &entry.button_down_atlas);
    lua_fields!(state, row, {
        "buttonUpAtlas" => up,
        "buttonDownAtlas" => down,
    });
    if let Some(title) = &entry.title {
        let title = create_string(state, title);
        table_set(state, row, "title", title);
    }
    let ids = lua_array!(state, id in entry.movie_ids.iter() => Val::Num(f64::from(*id)));
    table_set(state, row, "movieIDs", ids);
    row
}
c_ns_fns! { install, "C_CinematicList";
    "GetUICinematicList" => project_catalog,
}
