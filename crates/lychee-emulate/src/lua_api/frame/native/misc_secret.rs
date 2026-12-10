// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/secret.rs, GPL-3.0-only).
use super::*;

pub(super) fn has_secret_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?.widgets.get(id).is_some_and(|frame| {
        frame.prevent_secret_values
            || frame.explicit_secret_aspects != 0
            || frame.secret_text
            || frame.secret_shown
            || frame.secret_texture
            || frame.secret_vertex_color
    });
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn is_anchoring_restricted(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = { frame_is_anchoring_restricted(&borrow_state(state)?.widgets, id) };
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn is_preventing_secret_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = {
        borrow_state(state)?
            .widgets
            .get(id)
            .map(|f| f.prevent_secret_values)
            .unwrap_or(false)
    };
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn set_prevent_secret_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let prevent = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.prevent_secret_values = prevent;
    }
    Ok(0)
}

pub(super) fn frame_is_anchoring_restricted(
    widgets: &crate::widget::WidgetRegistry,
    id: u64,
) -> bool {
    widgets
        .get(id)
        .map(|f| f.forbidden || f.is_protected)
        .unwrap_or(false)
}
