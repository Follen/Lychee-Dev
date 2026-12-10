// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/color.rs, GPL-3.0-only).
use super::*;

pub(super) fn set_color_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(color) = super::widgets_shared::rgba_from_stack(state, 2) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.color_texture = Some(color);
        clear_texture_sources(frame);
    }
    Ok(0)
}

pub(super) fn clear_texture_sources(frame: &mut crate::widget::Frame) {
    frame.secret_texture = false;
    frame.texture = None;
    frame.texture_source_dimensions = None;
    frame.texture_file_data_id = None;
    frame.atlas = None;
    frame.atlas_tex_coords = None;
}

pub(super) fn set_vertex_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let secret =
        (2..=5).any(|i| lychee_lua_vm::table_security::is_secret_value(state, stack_val(state, i)));
    let color = if secret {
        if borrow_state(state)?
            .widgets
            .get(id)
            .is_some_and(|f| f.prevent_secret_values)
        {
            return Err(runtime_error("widget prevents secret values"));
        }
        let mut channels = [1.0; 4];
        for (offset, channel) in channels.iter_mut().enumerate() {
            let value = lychee_lua_vm::table_security::unwrap_secret(
                state,
                stack_val(state, 2 + offset as i32),
            )?;
            match value {
                Val::Num(n) => *channel = n as f32,
                Val::Nil if offset == 3 => {}
                _ => return Err(runtime_error("expected a color channel")),
            }
        }
        crate::widget::Color::new(channels[0], channels[1], channels[2], channels[3])
    } else if let Some(color) = super::widgets_shared::rgba_from_stack(state, 2) {
        color
    } else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .map(|frame| frame.vertex_color != Some(color) || frame.secret_vertex_color != secret)
        .unwrap_or(false);
    if changed && let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.secret_vertex_color = secret;
        frame.vertex_color = Some(color);
    }
    Ok(0)
}

pub(super) fn set_vertex_color_from_boolean(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Val::Bool(condition) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error("boolean expected"));
    };
    // Simulator validation policy; native coercion and error order are unverified.
    let when_true = require_rgba_color(state, 3)?;
    let when_false = require_rgba_color(state, 4)?;
    let color = if condition { when_true } else { when_false };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.vertex_color = Some(color);
        frame.secret_vertex_color = false;
    }
    Ok(0)
}

pub(super) fn require_rgba_color(
    state: &mut LuaState,
    index: i32,
) -> LuaResult<crate::widget::Color> {
    let value = stack_val(state, index);
    if !matches!(value, Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error("color table expected"));
    }
    let mut channels = [0.0; 4];
    for (channel, name) in channels.iter_mut().zip(["r", "g", "b", "a"]) {
        let Val::Num(number) = table_get(state, value, name) else {
            return Err(lychee_lua_vm::runtime_error(
                "color must contain numeric RGBA channels",
            ));
        };
        *channel = number as f32;
    }
    Ok(crate::widget::Color::new(
        channels[0],
        channels[1],
        channels[2],
        channels[3],
    ))
}

pub(super) fn get_vertex_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 2048)?;
    let (r, g, b, a) = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.vertex_color)
        .map(|c| (c.r as f64, c.g as f64, c.b as f64, c.a as f64))
        .unwrap_or((1.0, 1.0, 1.0, 1.0));
    let secret = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|f| f.secret_vertex_color);
    if secret {
        for n in [r, g, b, a] {
            let value = lychee_lua_vm::table_security::wrap_host_secret_number(state, n);
            state.push(value);
        }
        Ok(4)
    } else {
        (r, g, b, a).into_stack(state)
    }
}

pub(super) fn set_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturated = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    write_desaturated(&mut sim.widgets, id, desaturated);
    Ok(0)
}

pub(super) fn write_desaturated(
    widgets: &mut crate::widget::WidgetRegistry,
    id: u64,
    desaturated: bool,
) {
    let changed = widgets
        .get(id)
        .is_some_and(|frame| frame.desaturated != desaturated);
    if changed && let Some(frame) = widgets.get_mut_visual(id) {
        frame.desaturated = desaturated;
    }
}

pub(super) fn is_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturated = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.desaturated)
        .unwrap_or(false);
    state.push(Val::Bool(desaturated));
    Ok(1)
}

pub(super) fn set_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturated = super::widgets_shared::val_to_f64(stack_val(state, 2)) > 0.0;
    let mut sim = borrow_state_mut(state)?;
    write_desaturated(&mut sim.widgets, id, desaturated);
    Ok(0)
}

pub(super) fn get_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturation = if borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.desaturated)
        .unwrap_or(false)
    {
        1.0
    } else {
        0.0
    };
    state.push(Val::Num(desaturation));
    Ok(1)
}

pub(super) fn color_from_table(state: &mut LuaState, val: Val) -> crate::widget::Color {
    let r = f32_from_table_field(state, val, "r");
    let g = f32_from_table_field(state, val, "g");
    let b = f32_from_table_field(state, val, "b");
    let a = f32_from_table_field_or(state, val, "a", 1.0);
    crate::widget::Color::new(r, g, b, a)
}

pub(super) fn f32_from_table_field(state: &mut LuaState, table: Val, key: &str) -> f32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as f32,
        _ => 0.0,
    }
}

pub(super) fn f32_from_table_field_or(
    state: &mut LuaState,
    table: Val,
    key: &str,
    default: f32,
) -> f32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as f32,
        _ => default,
    }
}
