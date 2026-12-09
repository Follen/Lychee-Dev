// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/gamepad.rs, GPL-3.0-only).
use super::*;

pub(super) fn should_button_pass_through(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let button = String::from_stack(state, 2)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame_has_pass_through_button(frame, &button))
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn frame_has_pass_through_button(frame: &crate::widget::Frame, button: &str) -> bool {
    if button.bytes().all(|byte| !byte.is_ascii_uppercase()) {
        return frame.pass_through_buttons.contains(button);
    }

    frame
        .pass_through_buttons
        .contains(&button.to_ascii_lowercase())
}

enum GamePadControl {
    Button,
    Stick,
}

fn set_game_pad_enabled(state: &mut LuaState, control: GamePadControl) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = bool::from_stack(state, 2)?;
    if !can_change_protected_state_for(state, id) {
        let method = match control {
            GamePadControl::Button => "EnableGamePadButton",
            GamePadControl::Stick => "EnableGamePadStick",
        };
        emit_addon_action_blocked(state, id, method);
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        match control {
            GamePadControl::Button => frame.gamepad_button_enabled = enabled,
            GamePadControl::Stick => frame.gamepad_stick_enabled = enabled,
        }
    }
    Ok(0)
}

fn push_game_pad_enabled(state: &mut LuaState, control: GamePadControl) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| match control {
            GamePadControl::Button => frame.gamepad_button_enabled,
            GamePadControl::Stick => frame.gamepad_stick_enabled,
        })
        .unwrap_or(false);
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn enable_game_pad_button(state: &mut LuaState) -> LuaResult<u32> {
    set_game_pad_enabled(state, GamePadControl::Button)
}
pub(super) fn enable_game_pad_stick(state: &mut LuaState) -> LuaResult<u32> {
    set_game_pad_enabled(state, GamePadControl::Stick)
}
pub(super) fn is_game_pad_button_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_game_pad_enabled(state, GamePadControl::Button)
}
pub(super) fn is_game_pad_stick_enabled(state: &mut LuaState) -> LuaResult<u32> {
    push_game_pad_enabled(state, GamePadControl::Stick)
}
