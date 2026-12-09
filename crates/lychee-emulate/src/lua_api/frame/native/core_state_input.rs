// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/input.rs, GPL-3.0-only).
use super::*;
use crate::widget::Frame;

pub(super) fn is_mouse_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_input_flag(state, |frame| {
        frame.mouse_enabled || frame.mouse_motion_enabled
    })
}

pub(super) fn push_frame_input_flag(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).map(read).unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_mouse_wheel_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_input_flag(state, |frame| frame.mouse_wheel_enabled)
}

pub(super) fn is_keyboard_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_input_flag(state, |frame| frame.keyboard_enabled)
}

pub(super) fn register_for_mouse(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let buttons = collect_mouse_registration_args(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "RegisterForMouse");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.registered_mouse_buttons = buttons;
    }
    Ok(0)
}

pub(super) fn collect_mouse_registration_args(
    state: &mut LuaState,
    start: i32,
) -> std::collections::HashSet<String> {
    let mut buttons = std::collections::HashSet::new();
    let mut index = start;
    loop {
        let value = stack_val(state, index);
        if value == Val::Nil {
            break;
        }
        if let Some(button) = val_to_string(state, value) {
            buttons.insert(button);
        }
        index += 1;
    }
    buttons
}

pub(super) fn is_mouse_motion_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_input_flag(state, |frame| frame.mouse_motion_enabled)
}

pub(super) fn is_mouse_click_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_input_flag(state, |frame| frame.mouse_enabled)
}

pub(super) fn enable_mouse(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "EnableMouse", Frame::set_mouse_enabled)
}
pub(super) fn enable_keyboard(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "EnableKeyboard", |frame, enable| {
        frame.keyboard_enabled = enable
    })
}
pub(super) fn enable_mouse_wheel(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "EnableMouseWheel", |frame, enable| {
        frame.mouse_wheel_enabled = enable
    })
}
pub(super) fn enable_mouse_motion(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "EnableMouseMotion", |frame, enable| {
        frame.mouse_motion_enabled = enable
    })
}
pub(super) fn set_mouse_motion_enabled(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "SetMouseMotionEnabled", |frame, enable| {
        frame.mouse_motion_enabled = enable
    })
}
pub(super) fn set_mouse_click_enabled(state: &mut LuaState) -> LuaResult<u32> {
    set_frame_input_flag(state, "SetMouseClickEnabled", |frame, enable| {
        frame.mouse_enabled = enable
    })
}
fn set_frame_input_flag(
    state: &mut LuaState,
    method: &str,
    apply: impl FnOnce(&mut Frame, bool),
) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let enable = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, method);
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        let was_mouse_eligible = frame.has_hit_grid_input();
        apply(frame, enable);
        let is_mouse_eligible = frame.has_hit_grid_input();
        if was_mouse_eligible != is_mouse_eligible {
            sim.widgets.mark_rect_dirty(id);
        }
    }
    Ok(0)
}
