// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/statusbar.rs, GPL-3.0-only).
use super::*;
use crate::widget::WidgetType;
const TIMER_DURATION_FIELD: &str = "__statusbar_timer_duration";

pub(super) fn statusbar_child_id(sim: &crate::lua_api::SimState, id: u64) -> Option<u64> {
    let bar_id = sim.widgets.get(id)?.statusbar_bar_id?;
    sim.widgets
        .get(bar_id)
        .is_some_and(|f| f.parent_id == Some(id))
        .then_some(bar_id)
}

pub(super) fn apply_bar_texture_rotation(bar: &mut crate::widget::Frame, rotates: bool) {
    bar.tex_coords_quad = rotates.then_some([0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
}

pub(super) fn set_status_bar_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = super::widgets_shared::val_to_f64(stack_val(state, 2)) as f32;
    let g = super::widgets_shared::val_to_f64(stack_val(state, 3)) as f32;
    let b = super::widgets_shared::val_to_f64(stack_val(state, 4)) as f32;
    let a = super::widgets_shared::opt_f32(state, 5).unwrap_or(1.0);
    let color = crate::widget::Color::new(r, g, b, a);
    let mut sim = borrow_state_mut(state)?;
    let bar_id = statusbar_child_id(&sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.statusbar_color = Some(color);
    }
    if let Some(bar_id) = bar_id
        && let Some(bar) = sim.widgets.get_mut_visual(bar_id)
    {
        bar.vertex_color = Some(color);
    }
    Ok(0)
}

pub(super) fn get_status_bar_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let bar_id = statusbar_child_id(&sim, id);
    let (r, g, b, a) = bar_id
        .and_then(|bid| sim.widgets.get(bid))
        .and_then(|f| f.vertex_color)
        .or_else(|| sim.widgets.get(id)?.statusbar_color)
        .map(|c| (c.r as f64, c.g as f64, c.b as f64, c.a as f64))
        .unwrap_or((1.0, 1.0, 1.0, 1.0));
    drop(sim);
    (r, g, b, a).into_stack(state)
}

pub(super) fn set_color_fill(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(color) = super::widgets_shared::rgba_from_stack(state, 2) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get(id)
        && frame.widget_type == WidgetType::StatusBar
    {
        let _ = frame;
        let bar_id = statusbar_child_id(&sim, id);
        if let Some(bar_id) = bar_id
            && let Some(bar) = sim.widgets.get_mut_visual(bar_id)
        {
            bar.vertex_color = Some(color);
        }
        return Ok(0);
    }
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.color_texture = Some(color);
        frame.texture = None;
        frame.texture_file_data_id = None;
        frame.atlas = None;
        frame.atlas_tex_coords = None;
    }
    Ok(0)
}

pub(super) fn get_status_bar_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let bar_id = {
        let sim = borrow_state(state)?;
        statusbar_child_id(&sim, id)
    };
    match bar_id {
        Some(bar_id) => {
            let bar = frame_ref(state, bar_id)?;
            state.push(bar);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn set_orientation(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let axis = String::from_stack(s, 2)?;
    let axis = if axis.eq_ignore_ascii_case("VERTICAL") {
        "VERTICAL"
    } else if axis.eq_ignore_ascii_case("HORIZONTAL") {
        "HORIZONTAL"
    } else {
        return Err(lychee_lua_vm::runtime_error(
            "expected HORIZONTAL or VERTICAL",
        ));
    };
    if let Some(frame) = borrow_state_mut(s)?.widgets.get_mut_visual(id) {
        frame.statusbar_orientation = axis.into();
    }
    Ok(0)
}
pub(super) fn get_orientation(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let value = borrow_state(s)?
        .widgets
        .get(id)
        .map(|f| f.statusbar_orientation.clone());
    value.into_stack(s)
}

pub(super) fn set_fill_style(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let style = match stack_val(state, 2) {
        Val::Num(value) if (0.0..=3.0).contains(&value) && value.fract() == 0.0 => value as u8,
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "SetFillStyle requires a numeric StatusBarFillStyle (0..3)",
            ));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut_visual(id)
        .ok_or_else(|| lychee_lua_vm::runtime_error("StatusBar frame no longer exists"))?;
    frame.statusbar_fill_style = style;
    Ok(0)
}

pub(super) fn get_fill_style(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let style = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .ok_or_else(|| lychee_lua_vm::runtime_error("StatusBar frame no longer exists"))?
            .statusbar_fill_style
    };
    state.push(Val::Num(f64::from(style)));
    Ok(1)
}

pub(super) fn set_reverse_fill(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let reverse = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.statusbar_reverse_fill = reverse;
    }
    Ok(0)
}

pub(super) fn get_interpolated_value(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.statusbar_interpolated_value)
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn is_interpolating(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .and_then(|f| f.statusbar_interpolation_target)
        .is_some();
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_to_target_value(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id)
        && let Some(target) = f.statusbar_interpolation_target.take()
    {
        f.statusbar_interpolated_value = target;
    }
    Ok(0)
}

pub(super) fn get_timer_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let fields = get_or_create_frame_fields(state, id);
    let duration = table_get_static(state, fields, TIMER_DURATION_FIELD);
    state.push(duration);
    Ok(1)
}

pub(super) fn set_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desat = super::widgets_shared::val_to_bool(stack_val(state, 2));
    apply_desaturation(state, id, if desat { 1.0 } else { 0.0 });
    Ok(0)
}

pub(super) fn get_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.statusbar_desaturation > 0.0)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desat = super::widgets_shared::val_to_f64(stack_val(state, 2));
    apply_desaturation(state, id, desat);
    Ok(0)
}

pub(super) fn get_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.statusbar_desaturation)
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn apply_desaturation(state: &mut LuaState, id: u64, desaturation: f64) {
    let clamped = desaturation.clamp(0.0, 1.0);
    let Ok(mut sim) = borrow_state_mut(state) else {
        return;
    };
    let child_id = sim.widgets.get(id).and_then(|f| f.statusbar_bar_id);
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.statusbar_desaturation = clamped;
    }
    if let Some(child_id) = child_id {
        let is_desat = sim
            .widgets
            .get(id)
            .map(|f| f.statusbar_desaturation > 0.0)
            .unwrap_or(false);
        if let Some(child) = sim.widgets.get_mut_visual(child_id) {
            child.desaturated = is_desat;
        }
    }
}

pub(super) fn get_rotates_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let rotates = sim
        .widgets
        .get(id)
        .is_some_and(|f| f.statusbar_rotates_texture);
    drop(sim);
    rotates.into_stack(state)
}

pub(super) fn set_rotates_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let rotates = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    set_statusbar_rotation(&mut sim, id, rotates);
    Ok(0)
}

pub(super) fn set_statusbar_rotation(sim: &mut crate::lua_api::SimState, id: u64, rotates: bool) {
    let bar_id = statusbar_child_id(sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.statusbar_rotates_texture = rotates;
    }
    if let Some(bar_id) = bar_id
        && let Some(bar) = sim.widgets.get_mut_visual(bar_id)
    {
        apply_bar_texture_rotation(bar, rotates);
    }
}

pub(super) fn is_status_bar_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    get_desaturated(state)
}

pub(super) fn get_status_bar_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    get_desaturation(state)
}

pub(super) fn get_status_bar_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    get_desaturated(state)
}

pub(super) fn set_render_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::methods::frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let value = crate::bridge::stack_val(state, 2);
    let mode = crate::lua_api::methods::val_to_string(state, value)
        .map(|mode| crate::lua_api::methods::create_string(state, &mode))
        .unwrap_or(value);
    crate::lua_api::methods::table_set(state, fields, "__statusBarRenderMode", mode);
    Ok(0)
}

pub(super) fn get_render_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::methods::frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let mode = crate::lua_api::methods::table_get(state, fields, "__statusBarRenderMode");
    if matches!(mode, Val::Nil) {
        let default_mode = crate::lua_api::methods::create_string(state, "Standard");
        state.push(default_mode);
    } else {
        state.push(mode);
    }
    Ok(1)
}
