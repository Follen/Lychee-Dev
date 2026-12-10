// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/alpha.rs, GPL-3.0-only).
use super::*;

pub(super) fn get_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 128)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).map(|f| f.alpha).unwrap_or(1.0);
    drop(sim);
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn get_effective_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 128)?;
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|f| f.effective_alpha)
        .unwrap_or(1.0);
    drop(sim);
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn set_alpha_from_boolean(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let flag = arg_bool(state, 2);
    let alpha_if_true = opt_f32_or(state, 3, 1.0);
    let alpha_if_false = opt_f32_or(state, 4, 0.0);
    let new_alpha = if flag { alpha_if_true } else { alpha_if_false }.clamp(0.0, 1.0);
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .map(|f| f.alpha != new_alpha)
        .unwrap_or(false);
    if !changed {
        return Ok(0);
    }
    let parent_eff = parent_effective_alpha(&sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.alpha = new_alpha;
    }
    sim.widgets.propagate_effective_alpha(id, parent_eff);
    Ok(0)
}

pub(super) fn opt_f32_or(state: &LuaState, index: i32, default: f32) -> f32 {
    match crate::bridge::stack_val(state, index) {
        Val::Num(n) => n as f32,
        _ => default,
    }
}

pub(super) fn set_ignore_parent_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let ignore = arg_bool(state, 2);
    let mut sim = borrow_state_mut(state)?;
    let parent_eff = parent_effective_alpha(&sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.ignore_parent_alpha = ignore;
    }
    sim.widgets.propagate_effective_alpha(id, parent_eff);
    Ok(0)
}

pub(super) fn get_ignore_parent_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|f| f.ignore_parent_alpha)
        .unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_ignoring_parent_alpha(state: &mut LuaState) -> LuaResult<u32> {
    get_ignore_parent_alpha(state)
}

pub(super) fn parent_effective_alpha(sim: &crate::lua_api::SimState, id: u64) -> f32 {
    sim.widgets
        .get(id)
        .and_then(|f| f.parent_id)
        .and_then(|pid| sim.widgets.get(pid))
        .map(|p| p.effective_alpha)
        .unwrap_or(1.0)
}
