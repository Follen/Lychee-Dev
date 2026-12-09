// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/alpha_gradient.rs, GPL-3.0-only).
use super::*;

pub(super) fn has_alpha_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.alpha_gradient.is_some())
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn get_alpha_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let gradient = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.alpha_gradient.as_deref().copied());
    let (start, length) = gradient
        .map(|gradient| (gradient.start, gradient.length))
        .unwrap_or((0.0, 0.0));
    state.push(Val::Num(start as f64));
    state.push(Val::Num(length as f64));
    Ok(2)
}
