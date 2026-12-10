// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_quest_log/portrait.rs, GPL-3.0-only).
use super::log::QuestLogPortrait;
use crate::{
    SimState,
    bridge::stack_val,
    c_api::specialization::pvp::read_untainted_signed32_argument,
    lua_api::methods::{borrow_state, create_string},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
fn lookup(sim: &SimState, index: Option<i32>) -> Option<&QuestLogPortrait> {
    let log = &sim.gameplay.quest_log;
    let id = match index {
        Some(i) => {
            log.entries
                .get(usize::try_from(i.checked_sub(1)?).ok()?)?
                .quest_id?
        }
        None => log
            .selected
            .filter(|id| log.entries.iter().any(|row| row.quest_id == Some(*id)))?,
    };
    log.portrait_givers.get(&id)
}
pub(crate) fn get_portrait(state: &mut LuaState) -> LuaResult<u32> {
    let index = if matches!(stack_val(state, 1), Val::Nil) {
        None
    } else {
        Some(read_untainted_signed32_argument(
            state,
            1,
            "GetQuestLogPortraitGiver",
            "questLogIndex",
        )?)
    };
    let portrait = lookup(&*borrow_state(state)?, index).cloned();
    Ok(portrait.map_or(0, |portrait| push_portrait(state, portrait)))
}

pub(crate) fn get_offer_portrait(state: &mut LuaState) -> LuaResult<u32> {
    let portrait = {
        let sim = borrow_state(state)?;
        sim.gameplay.quest_offer.as_ref().and_then(|offer| {
            sim.gameplay
                .quest_log
                .portrait_givers
                .get(&offer.quest_id)
                .cloned()
        })
    };
    if let Some(portrait) = portrait {
        return Ok(push_portrait(state, portrait));
    }
    // Mainline/QuestFrame.lua:585–591 uses zero to omit the portrait.
    state.push(Val::Num(0.0));
    Ok(1)
}

fn push_portrait(state: &mut LuaState, portrait: QuestLogPortrait) -> u32 {
    state.push(Val::Num(f64::from(portrait.display_id)));
    let text = create_string(state, &portrait.text);
    state.push(text);
    let name = create_string(state, &portrait.name);
    state.push(name);
    state.push(Val::Num(f64::from(portrait.mount_display_id)));
    state.push(
        portrait
            .model_scene_id
            .map_or(Val::Nil, |id| Val::Num(f64::from(id))),
    );
    5
}

pub(crate) fn should_show(state: &mut LuaState) -> LuaResult<u32> {
    let show = lookup(&*borrow_state(state)?, None).is_some_and(|row| row.display_id != 0);
    state.push(Val::Bool(show));
    Ok(1)
}
