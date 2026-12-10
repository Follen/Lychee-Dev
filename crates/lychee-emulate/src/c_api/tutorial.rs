// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/tutorial.rs and c_api/forever_tutorial_and_names.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

fn acknowledge_tutorial(state: &mut LuaState) -> LuaResult<u32> {
    let tutorial_id = u32::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.tutorial_flags.insert(tutorial_id);
    Ok(0)
}
fn tutorial_id(state: &mut LuaState) -> LuaResult<Option<u32>> {
    let Val::Num(value) = stack_val(state, 1) else {
        return Err(runtime_error("Usage: Trigger(\"tutorial\")"));
    };
    let value = value.trunc();
    if !(1.0..=65.0).contains(&value) {
        return Ok(None);
    }
    Ok(Some(value as u32))
}
pub(crate) fn set_tutorial_flag(state: &mut LuaState) -> LuaResult<u32> {
    let Some(tutorial_id) = tutorial_id(state)? else {
        return Ok(0);
    };
    let flagged = Option::<bool>::from_stack(state, 2)?.unwrap_or(true);
    let mut sim = sim_mut(state)?;
    if flagged {
        sim.gameplay.tutorial_flags.insert(tutorial_id);
    } else {
        sim.gameplay.tutorial_flags.remove(&tutorial_id);
    }
    Ok(0)
}
fn seen(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let seen = sim(state)?.gameplay.tutorial_flags.contains(&id);
    state.push(Val::Bool(seen));
    Ok(1)
}
fn submit_tutorial_choice(state: &mut LuaState) -> LuaResult<u32> {
    let skip = bool::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.tutorial_start_choices.push(skip);
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Tutorial",
        &[
            ("AcknowledgeTutorial", acknowledge_tutorial),
            ("HasSeenTutorial", seen),
            ("GetTutorialStatus", seen),
            ("SetTutorialFlag", set_tutorial_flag),
        ],
    )?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        super::register_namespace(
            state,
            "C_Tutorial",
            &[("SendTutorialStartButtonTelem", submit_tutorial_choice)],
        )?;
    }
    Ok(())
}
