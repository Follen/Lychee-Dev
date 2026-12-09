// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/draw_layer.rs, GPL-3.0-only).
use super::*;

pub(super) fn disable_draw_layer(state: &mut LuaState) -> LuaResult<u32> {
    set_draw_layer_enabled(state, false)
}

pub(super) fn enable_draw_layer(state: &mut LuaState) -> LuaResult<u32> {
    set_draw_layer_enabled(state, true)
}

pub(super) fn set_draw_layer_enabled(state: &mut LuaState, enabled: bool) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let layer_name = String::from_stack(state, 2)?;
    let Some(layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.set_draw_layer_enabled(layer, enabled);
    }
    Ok(0)
}
