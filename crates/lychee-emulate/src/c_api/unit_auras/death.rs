// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_death_info.rs, GPL-3.0-only).
use crate::c_api::gameplay::SelfResurrectOption;
use crate::{
    SourceFamily,
    bridge::{FromStack, table_set_rust_fn_static},
    lua_api::{methods::*, sim, sim_mut},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    let family = sim(state)?.profile.source_family;
    if family.is_mainline_family() {
        c_ns!(state, "C_DeathInfo", {
            "GetSelfResurrectOptions" => query_options,
            "UseSelfResurrectOption" => use_option,
        })?;
        table_set_rust_fn_static(state, state.global, "CannotBeResurrected", cannot_resurrect)?;
    }
    if family.is_mainline_family() || family == SourceFamily::Mists {
        c_ns!(state, "C_DeathInfo", { "GetCorpseMapPosition" => query_corpse_position })?;
    }
    Ok(())
}
pub(super) fn cannot_resurrect(state: &mut LuaState) -> LuaResult<u32> {
    let blocked = sim(state)?.gameplay.resurrection_blocked;
    lua_values!(state, Val::Bool(blocked))
}

fn use_option(state: &mut LuaState) -> LuaResult<u32> {
    let kind = i32::from_stack(state, 1)?;
    let id = i32::from_stack(state, 2)?;
    let revived = revive_with_option(&mut *sim_mut(state)?, kind, id);
    if revived {
        crate::lua_api::frame::event(state, "PLAYER_ALIVE", &[])?;
    }
    Ok(0)
}

fn revive_with_option(sim: &mut crate::lua_api::SimState, kind: i32, id: i32) -> bool {
    let Some(player) = sim.world.units.get_mut("player") else {
        return false;
    };
    if player.health > 0 || sim.gameplay.resurrection_blocked {
        return false;
    }
    let option = sim
        .gameplay
        .self_resurrect_options
        .iter_mut()
        .find(|option| option.option_type == kind && option.id == id && option.can_use);
    let Some(option) = option else { return false };
    if option.is_limited {
        option.can_use = false;
    }
    player.health = player.max_health;
    sim.gameplay.player_is_ghost = false;
    sim.gameplay.corpse_map_positions.clear();
    true
}

fn query_options(state: &mut LuaState) -> LuaResult<u32> {
    let options = sim(state)?.gameplay.self_resurrect_options.clone();
    if options.is_empty() {
        return Ok(0);
    }
    let list = create_table(state);
    for (index, option) in options.iter().enumerate() {
        let row = push_option(state, option);
        if let Val::Table(t) = list {
            table_set_num(state, t, (index + 1) as f64, row);
        }
    }
    lua_values!(state, list)
}

fn push_option(state: &mut LuaState, option: &SelfResurrectOption) -> Val {
    let row = lua_obj!(state, {
        "name" => create_string(state, &option.name),
    });
    for (key, value) in [
        ("optionType", option.option_type),
        ("id", option.id),
        ("priority", option.priority),
    ] {
        table_set(state, row, key, Val::Num(f64::from(value)));
    }
    lua_fields!(state, row, {
        "canUse" => Val::Bool(option.can_use),
        "isLimited" => Val::Bool(option.is_limited),
    });
    row
}

fn query_corpse_position(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = i32::from_stack(state, 1)?;
    let position = {
        let sim = sim(state)?;
        let has_corpse = sim.world.units.get("player").is_some_and(|p| p.health <= 0);
        has_corpse
            .then(|| sim.gameplay.corpse_map_positions.get(&map_id).copied())
            .flatten()
    };
    let (x, y) = some_or_return!(position, lua_values!(state, Val::Nil));
    let factory = state.get_global_val("CreateVector2D");
    lua_values!(
        state,
        call_function_state(state, factory, &[Val::Num(x), Val::Num(y)])?
    )
}
