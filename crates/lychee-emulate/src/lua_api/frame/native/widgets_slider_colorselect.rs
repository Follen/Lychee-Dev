// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/colorselect.rs, GPL-3.0-only).
use super::*;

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
    let h = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let s = super::widgets_shared::val_to_f64(stack_val(state, 3));
    let v = super::widgets_shared::val_to_f64(stack_val(state, 4));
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
    let a = super::widgets_shared::val_to_f64(stack_val(state, 2));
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
        super::widgets_shared::val_to_f64(stack_val(state, 2)),
        super::widgets_shared::val_to_f64(stack_val(state, 3)),
        super::widgets_shared::val_to_f64(stack_val(state, 4)),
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
