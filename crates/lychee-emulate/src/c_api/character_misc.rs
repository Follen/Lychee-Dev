use crate::{
    bridge::stack_val,
    lua_api::{frame::event, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_artifact_relic_forge_ui.rs, GPL-3.0-only).

c_ns_fns! { artifact_relic_forge_ui, "C_ArtifactRelicForgeUI";
    "IsAtForge" => sim_get!(|h| h.gameplay.relic_forge_at_forge),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_player_interaction_manager.rs, GPL-3.0-only).

c_ns_fns! { covenant_preview, "C_CovenantPreview";
    "CloseFromUI" => |s| {
        const COVENANT_PREVIEW: i32 = 46;
        if sim_mut(s)?
            .gameplay
            .active_player_interactions
            .remove(&COVENANT_PREVIEW)
        {
            event(
                s,
                "PLAYER_INTERACTION_MANAGER_FRAME_HIDE",
                &[Val::Num(COVENANT_PREVIEW.into())],
            )?;
        }
        Ok(0)
    },
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/level_link.rs, GPL-3.0-only).

fn is_action_slot_locked(state: &LuaState) -> LuaResult<bool> {
    let Val::Num(slot) = stack_val(state, 1) else {
        return Ok(false);
    };
    Ok(sim(state)?
        .gameplay
        .locked_action_slots
        .contains(&(slot as i32)))
}

fn is_spell_locked(state: &mut LuaState) -> LuaResult<u32> {
    let id = spell_id(state);

    let locked = match id {
        Some(id) => sim(state)?.gameplay.level_link_locked_spells.contains(&id),
        None => false,
    };
    lua_values!(state, Val::Bool(locked))
}

fn spell_id(state: &LuaState) -> Option<i32> {
    let number = match stack_val(state, 1) {
        Val::Num(number) => Some(number),
        Val::Str(key) => state.gc.string_arena.get(key).and_then(|value| {
            std::str::from_utf8(value.data())
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()
        }),
        _ => None,
    }?;

    (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&number)
        .then_some(number as i32)
}
c_ns_fns! { level_link, "C_LevelLink";
    "IsActionLocked" => lua_get!(|state| is_action_slot_locked(state)?),
    "IsSpellLocked" => is_spell_locked,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_timerunning_ui.rs, GPL-3.0-only).

c_ns_fns! { timerunning_ui, "C_TimerunningUI";
    "GetActiveTimerunningSeasonID" => sim_get!(|h| f64::from(h.gameplay.active_timerunning_season_id)),
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_toy_box_info.rs, GPL-3.0-only).
c_ns_fns! { toy_box_info, "C_ToyBoxInfo";
    "NeedsFanfare" => sim_get!(|h, item_id: u32| h.gameplay.toy_fanfare.contains(&item_id)),
    "ClearFanfare" => sim_set!(|h, item_id: u32| h.gameplay.toy_fanfare.remove(&item_id)),
}
