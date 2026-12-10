// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/warband_scene.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::methods::{create_string, create_table, table_get};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Clone)]
pub struct WarbandSceneData {
    pub warband_scene_id: u32,
    pub name: String,
    pub description: String,
    pub source: String,
    pub quality: i32,
    pub texture_kit: String,
    pub is_collected: bool,
    pub is_favorite: bool,
    pub has_fanfare: bool,
    pub source_type: i32,
}

const RANDOM_WARBAND_SCENE_ID: u32 = 0;

fn get_warband_scene_entry(state: &mut LuaState) -> LuaResult<u32> {
    let warband_scene_id = i32::from_stack(state, 1)? as u32;
    let entry = if warband_scene_id == RANDOM_WARBAND_SCENE_ID {
        Some(random_entry())
    } else {
        let sim = sim(state)?;
        sim.gameplay
            .warband_scenes
            .iter()
            .find(|entry| entry.warband_scene_id == warband_scene_id)
            .cloned()
    };

    let entry = some_or_return!(entry, Ok(0));
    lua_values!(state, entry_to_table(state, &entry))
}

fn has_warband_scene(state: &mut LuaState) -> LuaResult<u32> {
    let warband_scene_id = i32::from_stack(state, 1)? as u32;
    let has = if warband_scene_id == RANDOM_WARBAND_SCENE_ID {
        true
    } else {
        let sim = sim(state)?;
        sim.gameplay
            .warband_scenes
            .iter()
            .find(|entry| entry.warband_scene_id == warband_scene_id)
            .map(|entry| entry.is_collected)
            .unwrap_or(false)
    };
    lua_values!(state, Val::Bool(has))
}

fn is_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let warband_scene_id = i32::from_stack(state, 1)? as u32;
    let favorite = if warband_scene_id == RANDOM_WARBAND_SCENE_ID {
        false
    } else {
        let sim = sim(state)?;
        sim.gameplay
            .warband_scenes
            .iter()
            .find(|entry| entry.warband_scene_id == warband_scene_id)
            .map(|entry| entry.is_favorite)
            .unwrap_or(false)
    };
    lua_values!(state, Val::Bool(favorite))
}

fn search_warband_scene_entries(state: &mut LuaState) -> LuaResult<u32> {
    let (owned_only, favorites_only) = parse_search_filters(state, stack_val(state, 1));
    let entry_ids = {
        let sim = sim(state)?;
        sim.gameplay
            .warband_scenes
            .iter()
            .filter(|entry| !owned_only || entry.is_collected)
            .filter(|entry| !favorites_only || entry.is_favorite)
            .map(|entry| entry.warband_scene_id as f64)
            .collect::<Vec<_>>()
    };

    lua_values!(
        state,
        lua_array!(state, warband_scene_id in entry_ids.iter() => Val::Num(*warband_scene_id)),
    )
}

fn set_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let warband_scene_id = i32::from_stack(state, 1)? as u32;
    let favorite = bool::from_stack(state, 2)?;
    if warband_scene_id == RANDOM_WARBAND_SCENE_ID {
        return Ok(0);
    }

    let mut changed = false;
    {
        let mut sim = sim_mut(state)?;
        if let Some(entry) = sim
            .gameplay
            .warband_scenes
            .iter_mut()
            .find(|entry| entry.warband_scene_id == warband_scene_id)
        {
            let next_favorite = favorite && entry.is_collected;
            if entry.is_favorite != next_favorite {
                entry.is_favorite = next_favorite;
                changed = true;
            }
        }

        if changed {
            sim.events.push(Event {
                name: "WARBAND_SCENE_FAVORITES_UPDATED".to_string(),
                args: vec![],
            });
        }
    }

    Ok(0)
}

fn parse_search_filters(state: &mut LuaState, search_params: Val) -> (bool, bool) {
    let owned_only = matches!(
        table_get(state, search_params, "ownedOnly"),
        Val::Bool(true)
    );
    let favorites_only = matches!(
        table_get(state, search_params, "favoritesOnly"),
        Val::Bool(true)
    );
    (owned_only, favorites_only)
}

fn entry_to_table(state: &mut LuaState, entry: &WarbandSceneData) -> Val {
    let table = create_table(state);
    let name = create_string(state, &entry.name);
    let description = create_string(state, &entry.description);
    let source = create_string(state, &entry.source);
    let texture_kit = create_string(state, &entry.texture_kit);
    lua_fields!(state, table, {
        "warbandSceneID" => Val::Num(entry.warband_scene_id as f64),
        "name" => name,
        "description" => description,
        "source" => source,
        "quality" => Val::Num(entry.quality as f64),
        "textureKit" => texture_kit,
        "isFavorite" => Val::Bool(entry.is_favorite),
        "hasFanfare" => Val::Bool(entry.has_fanfare),
        "sourceType" => Val::Num(entry.source_type as f64),
    });
    table
}

fn random_entry() -> WarbandSceneData {
    WarbandSceneData {
        warband_scene_id: RANDOM_WARBAND_SCENE_ID,
        name: "Random Campsite".to_string(),
        description: "Use a random owned campsite.".to_string(),
        source: String::new(),
        quality: 1,
        texture_kit: "campcollection-bg-random".to_string(),
        is_collected: true,
        is_favorite: false,
        has_fanfare: false,
        source_type: 0,
    }
}
c_ns_fns! { install, "C_WarbandScene";
    "GetRandomEntryID" => lua_get!(|state| Val::Num(RANDOM_WARBAND_SCENE_ID as f64)),
    "GetWarbandSceneEntry" => get_warband_scene_entry,
    "HasWarbandScene" => has_warband_scene,
    "IsFavorite" => is_favorite,
    "SearchWarbandSceneEntries" => search_warband_scene_entries,
    "SetFavorite" => set_favorite,
}

use crate::event::Event;
