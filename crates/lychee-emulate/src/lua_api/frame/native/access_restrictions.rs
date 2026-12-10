// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/access_restrictions.rs, GPL-3.0-only).
use super::*;
pub(super) fn add_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let restrictions = u32::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| runtime_error("invalid frame"))?;
    frame.access_restrictions |= restrictions;
    Ok(0)
}
pub(super) fn stored_restrictions(state: &LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let sim = borrow_state(state)?;
    let frame = sim
        .widgets
        .get(id)
        .ok_or_else(|| runtime_error("invalid frame"))?;
    Ok(frame.access_restrictions)
}
pub(super) fn get_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let restrictions = stored_restrictions(state)?;
    state.push(Val::Num(f64::from(restrictions)));
    Ok(1)
}
pub(super) fn has_any_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let restrictions = stored_restrictions(state)?;
    let has_any = if matches!(stack_val(state, 2), Val::Nil) {
        restrictions != 0
    } else {
        let filter = u32::from_stack(state, 2)?;
        restrictions & filter != 0
    };
    state.push(Val::Bool(has_any));
    Ok(1)
}
pub(super) fn has_any_forbidden_aspects(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let filter = Option::<u32>::from_stack(state, 2)?.map_or(u64::MAX, u64::from);
    let any = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.forbidden_aspects & filter != 0);
    any.into_stack(state)
}
pub(super) fn has_access_constraints(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let constrained = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.forbidden || frame.access_restrictions != 0);
    constrained.into_stack(state)
}
pub(super) fn can_be_accessed_in_context(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let accessible = super::super::super::methods::frame_accessible(state, id)?;
    accessible.into_stack(state)
}
