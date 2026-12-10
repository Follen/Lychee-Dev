// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/text/style.rs, GPL-3.0-only).
use super::*;

pub(super) fn set_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_type = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let enabled = matches!(stack_val(state, 3), Val::Bool(true));
    let fields = get_or_create_frame_fields(state, id);
    let key = format!("__indented_word_wrap_{text_type}");
    table_set(state, fields, &key, Val::Bool(enabled));
    Ok(0)
}

pub(super) fn get_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_type = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let fields = get_or_create_frame_fields(state, id);
    let key = format!("__indented_word_wrap_{text_type}");
    let enabled = table_get(state, fields, &key) == Val::Bool(true);
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn set_fixed_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fixed = matches!(stack_val(state, 2), Val::Bool(true));
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.text_color_fixed = fixed;
    }
    Ok(0)
}

pub(super) fn set_desaturate_embedded_textures(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturate = <bool as crate::bridge::FromStack>::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.desaturate_embedded_textures = desaturate;
    }
    Ok(0)
}

pub(super) fn set_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 2), 0.0);
    let g = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 3), 0.0);
    let b = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 4), 0.0);
    let a = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 5), 1.0);
    let new_color = crate::widget::Color::new(r, g, b, a);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_color = new_color;
    }
    Ok(0)
}

pub(super) fn get_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (r, g, b, a) = sim
        .widgets
        .get(id)
        .map(|f| {
            (
                f.shadow_color.r,
                f.shadow_color.g,
                f.shadow_color.b,
                f.shadow_color.a,
            )
        })
        .unwrap_or((0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32));
    drop(sim);
    state.push(Val::Num(r as f64));
    state.push(Val::Num(g as f64));
    state.push(Val::Num(b as f64));
    state.push(Val::Num(a as f64));
    Ok(4)
}

pub(super) fn set_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 2), 0.0);
    let y = super::text_attribute_event_helpers::val_to_f32(stack_val(state, 3), 0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_offset = (x, y);
    }
    Ok(0)
}

pub(super) fn get_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (x, y) = sim
        .widgets
        .get(id)
        .map(|f| f.shadow_offset)
        .unwrap_or((0.0_f32, 0.0_f32));
    drop(sim);
    state.push(Val::Num(x as f64));
    state.push(Val::Num(y as f64));
    Ok(2)
}

pub(super) fn set_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let word_wrap = matches!(stack_val(state, 2), Val::Bool(true));
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.word_wrap = word_wrap;
    }
    Ok(0)
}

pub(super) fn get_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let max_lines = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.max_lines)
        .unwrap_or(0);
    state.push(Val::Num(max_lines as f64));
    Ok(1)
}

pub(super) fn set_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let max_lines = match stack_val(state, 2) {
        Val::Num(value) if value >= 0.0 => value as u32,
        _ => 0,
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.max_lines = max_lines;
    }
    Ok(0)
}

pub(super) fn get_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let word_wrap = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.word_wrap)
        .unwrap_or(true);
    state.push(Val::Bool(word_wrap));
    Ok(1)
}

pub(super) fn set_scale_animation_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // Simulator validation policy; native coercion is unverified.
    let mode = match stack_val(state, 2) {
        Val::Num(value) if value == 0.0 || value == 1.0 => value as u8,
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "FontStringScaleAnimationMode (0 or 1) expected",
            ));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?;
    frame.font_string_scale_animation_mode = mode;
    Ok(0)
}

pub(super) fn get_scale_animation_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?
            .font_string_scale_animation_mode
    };
    state.push(Val::Num(mode as f64));
    Ok(1)
}

pub(super) fn get_smooth_scaling(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?
        .font_string_smooth_scaling;
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn get_text_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    state.push(Val::Num(
        super::text_attribute_event_text::frame_text_scale_value(state, id),
    ));
    Ok(1)
}

pub(super) fn set_text_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_scale = match stack_val(state, 2) {
        Val::Num(value) => value.max(0.0),
        _ => return Ok(0),
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.text_scale = text_scale;
    }
    Ok(0)
}

pub(super) fn can_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = readable_font_string(state)?;
    let word_wrap = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.word_wrap)
        .unwrap_or(true);
    state.push(Val::Bool(word_wrap));
    Ok(1)
}

pub(super) fn set_non_space_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = matches!(stack_val(state, 2), Val::Bool(true));
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.attributes.insert(
            "__non_space_wrap".into(),
            crate::widget::AttributeValue::Boolean(enabled),
        );
    }
    Ok(0)
}

pub(super) fn can_non_space_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = readable_font_string(state)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.attributes.get("__non_space_wrap"))
        .is_some_and(|value| matches!(value, crate::widget::AttributeValue::Boolean(true)));
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn readable_font_string(state: &LuaState) -> LuaResult<u64> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|f| f.forbidden)
    {
        return Err(lychee_lua_vm::runtime_error("forbidden font string"));
    }
    Ok(id)
}
