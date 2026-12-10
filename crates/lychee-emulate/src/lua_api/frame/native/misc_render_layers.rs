// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/render_layers.rs, GPL-3.0-only).
use super::*;
use crate::widget::Frame;
const WINDOW_FIELD: &str = "__window";

pub(super) fn get_effectively_flattens_render_layers(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = any_ancestor_flattens(&borrow_state(state)?.widgets, id);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn any_ancestor_flattens(widgets: &crate::widget::WidgetRegistry, start: u64) -> bool {
    let mut current = Some(start);
    while let Some(fid) = current {
        let Some(f) = widgets.get(fid) else { break };
        if f.flattens_render_layers {
            return true;
        }
        current = f.parent_id;
    }
    false
}

pub(super) fn get_flattens_render_layers(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.flattens_render_layers)
}

pub(super) fn push_frame_bool(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(read)
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn get_dont_save_position(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.dont_save_position)
}

pub(super) fn set_dont_save_position(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = matches!(stack_val(state, 2), Val::Bool(true));
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.dont_save_position = value;
    }
    Ok(0)
}

pub(super) fn get_window(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let window = table_get(state, fields, WINDOW_FIELD);
    state.push(window);
    Ok(1)
}

pub(super) fn set_window(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = stack_val(state, 2);
    let fields = get_or_create_frame_fields(state, id);
    table_set(state, fields, WINDOW_FIELD, value);
    let mut sim = borrow_state_mut(state)?;
    if sim.profile.source_family.is_mainline_family()
        && let Some(frame) = sim.widgets.get_mut(id)
        && frame.has_frame_carrier()
    {
        frame.has_window_movement_context = matches!(value, Val::Table(_));
    }
    Ok(0)
}
