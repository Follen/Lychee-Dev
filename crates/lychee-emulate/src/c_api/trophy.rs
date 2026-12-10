// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_trophy.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Clone, Default)]
pub struct MonumentState {
    pub trophies: Vec<MonumentTrophy>,
    pub saved_id: Option<u32>,
    pub preview_id: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MonumentTrophy {
    pub id: u32,
    pub name: Option<String>,
    pub lock_code: i32,
    pub lock_reason: u32,
}

pub const MATCH_CONDITION_SUCCESS: i32 = 57;

fn load_list(state: &mut LuaState) -> LuaResult<u32> {
    event(state, "GARRISON_MONUMENT_LIST_LOADED", &[])?;
    Ok(0)
}

fn load_selected(state: &mut LuaState) -> LuaResult<u32> {
    event(state, "GARRISON_MONUMENT_SELECTED_TROPHY_ID_LOADED", &[])?;
    Ok(0)
}

fn count(state: &mut LuaState) -> LuaResult<u32> {
    let count = sim(state)?.gameplay.monument.trophies.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn selected(state: &mut LuaState) -> LuaResult<u32> {
    let selected = sim(state)?.gameplay.monument.saved_id;
    state.push(selected.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let row = {
        let sim = sim(state)?;
        index
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| sim.gameplay.monument.trophies.get(i))
            .cloned()
    };
    let Some(row) = row else {
        state.push(Val::Num(0.0));
        state.push(Val::Num(f64::from(MATCH_CONDITION_SUCCESS)));
        return Ok(2);
    };
    state.push(Val::Num(f64::from(row.id)));
    state.push(Val::Num(f64::from(row.lock_code)));
    state.push(Val::Num(f64::from(row.lock_reason)));
    let name = row
        .name
        .as_deref()
        .map_or(Val::Nil, |name| create_string(state, name));
    state.push(name);
    Ok(4)
}

fn change_preview(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut sim = sim_mut(state)?;
    if id == 0
        || sim
            .gameplay
            .monument
            .trophies
            .iter()
            .any(|row| row.id == id)
    {
        sim.gameplay.monument.preview_id = Some(id);
    }
    Ok(0)
}

fn save_selection(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut sim = sim_mut(state)?;
    if id == 0
        || sim
            .gameplay
            .monument
            .trophies
            .iter()
            .any(|row| row.id == id && row.lock_code == MATCH_CONDITION_SUCCESS)
    {
        sim.gameplay.monument.saved_id = Some(id);
        sim.gameplay.monument.preview_id = Some(id);
    }
    Ok(0)
}

fn revert_preview(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    sim.gameplay.monument.preview_id = sim.gameplay.monument.saved_id;
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Trophy",
        &[
            ("MonumentLoadList", load_list),
            ("MonumentLoadSelectedTrophyID", load_selected),
            ("MonumentGetCount", count),
            ("MonumentGetSelectedTrophyID", selected),
            ("MonumentGetTrophyInfoByIndex", info_by_index),
            ("MonumentChangeAppearanceToTrophyID", change_preview),
            ("MonumentSaveSelection", save_selection),
            ("MonumentRevertAppearanceToSaved", revert_preview),
        ],
    )
}
