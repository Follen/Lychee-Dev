// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/vertex_color.rs, GPL-3.0-only).
use super::*;

pub(super) fn animation_set_start_color(state: &mut LuaState) -> LuaResult<u32> {
    let color = read_rgba_argument(state)?;
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| animation.start_color = color,
    )?;
    Ok(0)
}

pub(super) fn animation_set_end_color(state: &mut LuaState) -> LuaResult<u32> {
    let color = read_rgba_argument(state)?;
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| animation.end_color = color,
    )?;
    Ok(0)
}

pub(super) fn read_rgba_argument(state: &mut LuaState) -> LuaResult<[f64; 4]> {
    let input = stack_val(state, 2);
    if !matches!(input, Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "colorRGBA must be a table with numeric RGBA channels",
        ));
    }
    let mut color = [0.0; 4];
    for (index, channel) in ["r", "g", "b", "a"].iter().enumerate() {
        let Val::Num(value) = table_get(state, input, channel) else {
            return Err(lychee_lua_vm::runtime_error(format!(
                "colorRGBA.{channel} must be numeric"
            )));
        };
        color[index] = value;
    }
    Ok(color)
}
