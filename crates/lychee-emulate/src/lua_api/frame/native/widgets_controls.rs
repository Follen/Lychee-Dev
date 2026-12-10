use super::*;
use crate::widget::AttributeValue;
use crate::widget::WidgetType;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider.rs, GPL-3.0-only).

frame_get!(get_value_step, |f| f.slider_step);

pub(super) fn set_orientation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let orientation = widgets_shared::opt_string(state, 2)
        .map(|s| s.to_uppercase())
        .unwrap_or_else(|| "HORIZONTAL".to_string());
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.slider_orientation = orientation;
    }
    if sim
        .widgets
        .get(id)
        .is_some_and(|f| f.widget_type == WidgetType::Slider)
    {
        sim.widgets.mark_rect_dirty(id);
    }
    Ok(0)
}

pub(super) fn get_orientation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let orientation = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| f.slider_orientation.clone())
            .unwrap_or_else(|| "HORIZONTAL".to_string())
    };
    let val = crate::lua_api::methods::create_string(state, &orientation);
    val.into_stack(state)
}

frame_bool_prop!(
    slider_obey_step_on_drag,
    get_obey_step_on_drag,
    set_obey_step_on_drag
);

frame_prop!(
    slider_steps_per_page,
    get_steps_per_page,
    set_steps_per_page,
    |state| number_arg(state, 2) as i32
);

pub(super) fn shared_get_value(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| match f.widget_type {
            WidgetType::Slider => f.slider_value,
            WidgetType::StatusBar => f.statusbar_value,
            _ => 0.0,
        })
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn shared_get_min_max_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let (min, max) = sim
        .widgets
        .get(id)
        .map(|f| match f.widget_type {
            WidgetType::Slider => (f.slider_min, f.slider_max),
            WidgetType::StatusBar => (f.statusbar_min, f.statusbar_max),
            _ => (0.0, 1.0),
        })
        .unwrap_or((0.0, 1.0));
    drop(sim);
    (min, max).into_stack(state)
}

pub(super) fn scroll_viewport_size(sim: &crate::lua_api::SimState, id: u64) -> (f32, f32) {
    let rect = crate::layout::compute_frame_rect(
        &sim.widgets,
        id,
        sim.viewport.width,
        sim.viewport.height,
    );
    (rect.width, rect.height)
}

pub(super) fn scroll_ranges(sim: &crate::lua_api::SimState, id: u64) -> (f64, f64) {
    let size = sim
        .widgets
        .get(id)
        .and_then(|frame| frame.scroll_child_rect_size);
    let (width, height) = scroll_viewport_size(sim, id);
    scroll_ranges_from_size(size, width, height)
}

pub(super) fn scroll_ranges_from_size(
    scroll_child_rect_size: Option<(f32, f32)>,
    own_width: f32,
    own_height: f32,
) -> (f64, f64) {
    let Some((child_width, child_height)) = scroll_child_rect_size else {
        return (0.0, 0.0);
    };
    (
        (child_width as f64 - own_width as f64).max(0.0),
        (child_height as f64 - own_height as f64).max(0.0),
    )
}

pub(super) fn get_horizontal_scroll_range(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let range = scroll_ranges(&*borrow_state(state)?, id).0;
    state.push(Val::Num(range));
    Ok(1)
}

pub(super) fn get_vertical_scroll_range(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let range = scroll_ranges(&*borrow_state(state)?, id).1;
    state.push(Val::Num(range));
    Ok(1)
}

pub(super) fn get_scroll_child(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let child_id = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|frame| frame.scroll_child_id)
    };
    match child_id {
        Some(child_id) => {
            let child = frame_ref(state, child_id)?;
            state.push(child);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/checkbutton.rs, GPL-3.0-only).

pub(super) fn checkbutton_set_checked(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // Original Wrath FrameXML/ActionButton.lua:302-310 uses SetChecked(1/0).
    // Numeric flags are a bounded simulator contract, not generic Lua truthiness.
    let checked = match stack_val(state, 2) {
        Val::Bool(value) => value,
        Val::Num(value) => value != 0.0,
        _ => false,
    };
    let mut sim = borrow_state_mut(state)?;
    apply_checkbutton_checked(&mut sim, id, checked);
    Ok(0)
}

pub(super) fn apply_checkbutton_checked(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    checked: bool,
) {
    if checkbutton_already_checked(sim, id, checked) {
        return;
    }

    set_checkbutton_checked(sim, id, checked);
    sync_checkbutton_checked_textures(sim, id, checked);
}

pub(super) fn checkbutton_already_checked(
    sim: &crate::lua_api::SimState,
    id: u64,
    checked: bool,
) -> bool {
    checkbutton_checked(sim, id) == checked
}

pub(super) fn checkbutton_checked(sim: &crate::lua_api::SimState, id: u64) -> bool {
    sim.widgets
        .get(id)
        .and_then(|f| f.attributes.get("__checked"))
        .map(|v| matches!(v, AttributeValue::Boolean(true)))
        .unwrap_or(false)
}

pub(super) fn set_checkbutton_checked(sim: &mut crate::lua_api::SimState, id: u64, checked: bool) {
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.attributes
            .insert("__checked".to_string(), AttributeValue::Boolean(checked));
    }
}

pub(super) fn sync_checkbutton_checked_textures(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    checked: bool,
) {
    for key in ["CheckedTexture", "DisabledCheckedTexture"] {
        let visible = sim
            .widgets
            .get(id)
            .map(|frame| checkbutton_texture_visible(frame, key, checked))
            .unwrap_or(false);
        if let Some(tex_id) = sim
            .widgets
            .get(id)
            .and_then(|frame| frame.children_keys.get(key).copied())
        {
            sim.widgets.set_visible(tex_id, visible);
        }
    }
}

pub(super) fn checkbutton_texture_visible(
    frame: &crate::widget::Frame,
    key: &str,
    checked: bool,
) -> bool {
    let enabled = frame
        .attributes
        .get("__enabled")
        .and_then(|value| match value {
            AttributeValue::Boolean(flag) => Some(*flag),
            _ => None,
        })
        .unwrap_or(true);
    match key {
        "CheckedTexture" => enabled && checked,
        "DisabledCheckedTexture" => !enabled && checked,
        _ => false,
    }
}

frame_get!(checkbutton_get_checked, |f| f
    .attributes
    .get("__checked")
    .map(|v| matches!(v, AttributeValue::Boolean(true)))
    .unwrap_or(false));

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/colorselect.rs, GPL-3.0-only).

pub(super) fn read_color_component(
    state: &mut LuaState,
    id: u64,
    key: &'static str,
    default: f64,
) -> f64 {
    let fields = get_or_create_frame_fields(state, id);
    match table_get_static(state, fields, key) {
        Val::Num(value) => value,
        _ => default,
    }
}

pub(super) fn write_color_components(state: &mut LuaState, id: u64, rgba: (f64, f64, f64, f64)) {
    let fields = get_or_create_frame_fields(state, id);
    table_set_static(state, fields, "__color_r", Val::Num(rgba.0));
    table_set_static(state, fields, "__color_g", Val::Num(rgba.1));
    table_set_static(state, fields, "__color_b", Val::Num(rgba.2));
    table_set_static(state, fields, "__color_a", Val::Num(rgba.3));
}

pub(super) fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    let sat = if max == 0.0 { 0.0 } else { delta / max };
    (hue, sat, max)
}

pub(super) fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0).rem_euclid(2.0)) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h.rem_euclid(360.0) {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r1 + m, g1 + m, b1 + m)
}

pub(super) fn colorselect_get_color_rgb(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = read_color_component(state, id, "__color_r", 1.0);
    let g = read_color_component(state, id, "__color_g", 1.0);
    let b = read_color_component(state, id, "__color_b", 1.0);
    state.push(Val::Num(r));
    state.push(Val::Num(g));
    state.push(Val::Num(b));
    Ok(3)
}

fn sync_color_select_hsv(state: &mut LuaState, id: u64, hsv: (f32, f32, f32)) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .is_some_and(|f| f.color_select_hsv != hsv);
    if changed && let Some(f) = sim.widgets.get_mut_visual(id) {
        f.color_select_hsv = hsv;
    }
    Ok(())
}

pub(crate) fn set_color_select_hsv(
    state: &mut LuaState,
    id: u64,
    hsv: (f64, f64, f64),
    notify_hsv_change: bool,
) -> LuaResult<()> {
    let old_rgb = (
        read_color_component(state, id, "__color_r", 1.0),
        read_color_component(state, id, "__color_g", 1.0),
        read_color_component(state, id, "__color_b", 1.0),
    );
    let alpha = read_color_component(state, id, "__color_a", 1.0);
    let h = hsv.0.rem_euclid(360.0);
    let s = hsv.1.clamp(0.0, 1.0);
    let v = hsv.2.clamp(0.0, 1.0);
    let (r, g, b) = hsv_to_rgb(h, s, v);
    write_color_components(state, id, (r, g, b, alpha));
    sync_color_select_hsv(state, id, (h as f32, s as f32, v as f32))?;
    if notify_hsv_change || (r, g, b) != old_rgb {
        crate::lua_api::frame::fire(
            state,
            id,
            "OnColorSelect",
            &[Val::Num(r), Val::Num(g), Val::Num(b)],
        )?;
    }
    Ok(())
}

pub(super) fn colorselect_set_color_hsv(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [h, s, v] = [2, 3, 4].map(|i| number_arg(state, i));
    set_color_select_hsv(state, id, (h, s, v), false)?;
    Ok(0)
}

pub(super) fn colorselect_get_color_hsv(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (h, s, v) = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| {
                (
                    f64::from(f.color_select_hsv.0),
                    f64::from(f.color_select_hsv.1),
                    f64::from(f.color_select_hsv.2),
                )
            })
            .unwrap_or_else(|| (0.0, 0.0, 1.0))
    };
    state.push(Val::Num(h));
    state.push(Val::Num(s));
    state.push(Val::Num(v));
    Ok(3)
}

pub(super) fn colorselect_set_color_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = read_color_component(state, id, "__color_r", 1.0);
    let g = read_color_component(state, id, "__color_g", 1.0);
    let b = read_color_component(state, id, "__color_b", 1.0);
    let a = number_arg(state, 2);
    write_color_components(state, id, (r, g, b, a));
    Ok(0)
}

pub(super) fn colorselect_get_color_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let alpha = read_color_component(state, id, "__color_a", 1.0);
    state.push(Val::Num(alpha));
    Ok(1)
}

pub(super) fn colorselect_set_color_rgb(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let old_rgb = (
        read_color_component(state, id, "__color_r", 1.0),
        read_color_component(state, id, "__color_g", 1.0),
        read_color_component(state, id, "__color_b", 1.0),
    );
    let rgb = (
        number_arg(state, 2),
        number_arg(state, 3),
        number_arg(state, 4),
    );
    let alpha = read_color_component(state, id, "__color_a", 1.0);
    write_color_components(state, id, (rgb.0, rgb.1, rgb.2, alpha));
    let (h, s, v) = rgb_to_hsv(rgb.0, rgb.1, rgb.2);
    sync_color_select_hsv(state, id, (h as f32, s as f32, v as f32))?;
    if rgb != old_rgb {
        crate::lua_api::frame::fire(
            state,
            id,
            "OnColorSelect",
            &[Val::Num(rgb.0), Val::Num(rgb.1), Val::Num(rgb.2)],
        )?;
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/scroll_controller.rs, GPL-3.0-only).

frame_get!(get_scroll_percentage, |f| f.slider_scroll_percentage);

frame_visual_set!(
    set_visible_extent_percentage,
    |state| number_arg(state, 2).clamp(0.0, 1.0),
    |f, value| f.slider_visible_extent_percentage = value
);

frame_get!(get_visible_extent_percentage, |f| f
    .slider_visible_extent_percentage);

frame_visual_set!(
    set_pan_extent_percentage,
    |state| number_arg(state, 2).clamp(0.0, 1.0),
    |f, value| f.slider_pan_extent_percentage = value
);

frame_get!(get_pan_extent_percentage, |f| f
    .slider_pan_extent_percentage);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/thumb_texture.rs, GPL-3.0-only).

pub(super) fn get_named_child_texture_id(state: &LuaState, id: u64, key: &str) -> Option<u64> {
    borrow_state(state)
        .ok()?
        .widgets
        .get(id)
        .and_then(|frame| frame.children_keys.get(key).copied())
}

pub(super) fn get_thumb_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    match get_named_child_texture_id(state, id, "ThumbTexture") {
        Some(child_id) => {
            let thumb = frame_ref(state, child_id)?;
            state.push(thumb);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/statusbar.rs, GPL-3.0-only).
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
    let [r, g, b] = [2, 3, 4].map(|i| number_arg(state, i) as f32);
    let a = widgets_shared::opt_f32(state, 5).unwrap_or(1.0);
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
    let Some(color) = widgets_shared::rgba_from_stack(state, 2) else {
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

pub(super) fn set_statusbar_orientation(s: &mut LuaState) -> LuaResult<u32> {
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
pub(super) fn get_statusbar_orientation(s: &mut LuaState) -> LuaResult<u32> {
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

frame_visual_set!(
    set_reverse_fill,
    |state| strict_bool_arg(state, 2),
    |f, value| f.statusbar_reverse_fill = value
);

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

frame_get!(is_interpolating, |f| f
    .statusbar_interpolation_target
    .is_some());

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
    let desat = strict_bool_arg(state, 2);
    apply_desaturation(state, id, if desat { 1.0 } else { 0.0 });
    Ok(0)
}

frame_get!(get_desaturated, |f| f.statusbar_desaturation > 0.0);

pub(super) fn set_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desat = number_arg(state, 2);
    apply_desaturation(state, id, desat);
    Ok(0)
}

frame_get!(get_desaturation, |f| f.statusbar_desaturation);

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

frame_get!(get_rotates_texture, |f| f.statusbar_rotates_texture);

pub(super) fn set_rotates_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let rotates = strict_bool_arg(state, 2);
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

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/buttons.rs, GPL-3.0-only).

pub(super) fn register_for_clicks(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let buttons = super::core_state::collect_mouse_registration_args(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "RegisterForClicks");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.registered_click_buttons = buttons;
    }
    Ok(0)
}

pub(super) fn is_down(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let down = sim
        .widgets
        .get(id)
        .is_some_and(|frame| frame.button_state == 1 || sim.is_pressed(id));
    drop(sim);
    down.into_stack(state)
}

pub(super) fn is_over(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let is_over = borrow_state(state)?.is_hovered(id);
    state.push(Val::Bool(is_over));
    Ok(1)
}

pub(super) fn is_down_over(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let is_down = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|frame| frame.button_state == 1 || sim.is_pressed(id))
            .unwrap_or(false)
    };
    let is_over = borrow_state(state)?.is_hovered(id);
    state.push(Val::Bool(is_down && is_over));
    Ok(1)
}

pub(super) fn set_item_button_scale(state: &mut LuaState) -> LuaResult<u32> {
    let self_table = stack_val(state, 1);
    if let Some(self_id) = extract_frame_id(state, self_table) {
        let fields = get_or_create_frame_fields(state, self_id);
        let override_fn = table_get(state, fields, "SetItemButtonScale");
        if matches!(override_fn, Val::Function(_)) {
            let arg_count = state.top.saturating_sub(state.base) as i32;
            let args: Vec<Val> = (1..=arg_count)
                .map(|index| stack_val(state, index))
                .collect();
            let _ = call_function_state(state, override_fn, &args)?;
            return Ok(0);
        }
        table_set(state, fields, "itemButtonScale", stack_val(state, 2));
    }
    let scale = f64::from_stack(state, 2)?;
    let count = table_get(state, self_table, "Count");
    if let Some(count_id) = extract_frame_id(state, count) {
        let mut sim = borrow_state_mut(state)?;
        if let Some(frame) = sim.widgets.get_mut_visual(count_id) {
            frame.scale = scale as f32;
        }
    }
    Ok(0)
}

pub(super) fn calculate_action(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let result = {
        let sim = borrow_state(state)?;
        let frame = sim.widgets.get(id);
        let button_id = frame.map(|widget| widget.user_id).unwrap_or(0);
        if button_id > 0 {
            button_id
        } else {
            frame
                .and_then(|widget| widget.attributes.get("action"))
                .and_then(|value| match value {
                    crate::widget::AttributeValue::Number(number) => Some(*number as i32),
                    _ => None,
                })
                .unwrap_or(1)
        }
    };
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn get_or_create_button_font_store(state: &mut LuaState) -> Val {
    registry_table_or_create(state, "__button_font_objects")
}

pub(super) fn get_normal_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:normal"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn get_highlight_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:highlight"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn get_disabled_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:disabled"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn set_pushed_text_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = f64::from_stack(state, 2)? as f32;
    let y = f64::from_stack(state, 3)? as f32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.pushed_text_offset = (x, y);
    }
    Ok(0)
}

pub(super) fn get_pushed_text_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (x, y) = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| f.pushed_text_offset)
            .unwrap_or((0.0, 0.0))
    };
    (x as f64, y as f64).into_stack(state)
}

fn resolve_font_object_arg(state: &mut LuaState, index: i32) -> Val {
    let raw = stack_val(state, index);
    if let Val::Str(_) = raw
        && let Ok(name) = String::from_stack(state, index)
    {
        let resolved = table_get(state, Val::Table(state.global), &name);
        if matches!(resolved, Val::Table(_)) {
            return resolved;
        }
    }
    raw
}

pub(super) fn set_button_font_object(state: &mut LuaState, slot: &str) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let font_object = resolve_font_object_arg(state, 2);
    let store = get_or_create_button_font_store(state);
    table_set(state, store, &format!("{id}:{slot}"), font_object);

    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/font_strings.rs, GPL-3.0-only).

pub(super) fn set_font_string(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fontstring_val = stack_val(state, 2);
    let fs_id_opt = extract_frame_id(state, fontstring_val);
    if let Some(fs_id) = fs_id_opt {
        attach_font_string_to_button(state, id, fs_id)?;
    } else {
        let mut sim = borrow_state_mut(state)?;
        if let Some(btn) = sim.widgets.get_mut_visual(id) {
            btn.children_keys.remove("Text");
        }
    }
    Ok(0)
}

pub(super) fn attach_font_string_to_button(
    state: &mut LuaState,
    id: u64,
    fs_id: u64,
) -> LuaResult<()> {
    {
        let mut sim = borrow_state_mut(state)?;
        super::hierarchy_anchors::reparent_widget(&mut sim.widgets, fs_id, Some(id));
        if let Some(btn) = sim.widgets.get_mut_visual(id) {
            btn.children_keys.insert("Text".to_string(), fs_id);
        }
        if let Some(fs) = sim.widgets.get_mut_visual(fs_id) {
            fs.parent_key = Some("Text".to_string());
            if fs.anchors.is_empty() {
                super::hierarchy_anchors::set_all_points_anchors_pub(fs, id);
                sim.widgets.add_anchor_dependent(id, fs_id);
                sim.widgets.mark_rect_dirty(fs_id);
            }
        }
    }
    let _ = sync_child_to_rilua(state, id, "Text", fs_id);
    Ok(())
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/tooltip/owner.rs, GPL-3.0-only).

pub(super) fn get_owner(state: &mut LuaState) -> LuaResult<u32> {
    let tooltip_id = frame_id_from_stack(state, 1)?;
    let owner_id = {
        let sim = borrow_state(state)?;
        sim.widgets.get(tooltip_id).and_then(|f| f.tooltip_owner_id)
    };
    let val = match owner_id {
        Some(id) => frame_ref(state, id)?,
        None => Val::Nil,
    };
    state.push(val);
    Ok(1)
}

pub(super) fn is_owned(state: &mut LuaState) -> LuaResult<u32> {
    let tooltip_id = frame_id_from_stack(state, 1)?;
    let candidate_id = frame_id_from_stack(state, 2).ok();
    let matched = {
        let sim = borrow_state(state)?;
        let tooltip_owner = sim.widgets.get(tooltip_id).and_then(|f| f.tooltip_owner_id);
        match (tooltip_owner, candidate_id) {
            (Some(owner), Some(candidate)) => owner == candidate,
            _ => false,
        }
    };
    state.push(Val::Bool(matched));
    Ok(1)
}
