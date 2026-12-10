// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/cooldown.rs, GPL-3.0-only).
use super::*;
const FORMATTER_ROOTS: &str = "__cooldown_countdown_formatter_roots";

pub(super) fn set_from_duration_object(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    if !super::can_change_protected_state_for(s, id) {
        super::emit_addon_action_blocked(s, id, "SetCooldownFromDurationObject");
        return Ok(0);
    }
    let clear = if stack_val(s, 3).is_nil() {
        true
    } else {
        bool::from_stack(s, 3)?
    };
    crate::c_api::duration::apply_to_cooldown(s, id, clear)?;
    Ok(0)
}
pub(super) fn get_countdown_formatter(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let roots = crate::lua_api::methods::registry_get(state, FORMATTER_ROOTS);
    let formatter = table_get(state, roots, &id.to_string());
    state.push(formatter);
    Ok(1)
}

pub(super) fn get_cooldown_times(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let (s, d) = sim
        .widgets
        .get(id)
        .map(|f| (f.cooldown_start * 1000.0, f.cooldown_duration * 1000.0))
        .unwrap_or((0.0, 0.0));
    drop(sim);
    (s, d).into_stack(state)
}

pub(super) fn get_cooldown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_duration * 1000.0 * f.cooldown_mod_rate)
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn get_cooldown_display_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_timing_readable(state, id)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_display_duration_ms)
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn pause(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(group_id) = super::widgets_shared::animation_group_id_for_frame(&sim, id)
        && let Some(group) = sim.animation_groups.get_mut(&group_id)
    {
        group.paused = true;
        group.playing = false;
        return Ok(0);
    }
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_paused = true;
    }
    Ok(0)
}

pub(super) fn resume(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(group_id) = super::widgets_shared::animation_group_id_for_frame(&sim, id)
        && let Some(group) = sim.animation_groups.get_mut(&group_id)
    {
        group.paused = false;
        group.playing = true;
        return Ok(0);
    }
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_paused = false;
    }
    Ok(0)
}

pub(super) fn is_paused(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    if let Some(group_id) = super::widgets_shared::animation_group_id_for_frame(&sim, id) {
        let paused = sim
            .animation_groups
            .get(&group_id)
            .map(|group| group.paused)
            .unwrap_or(false);
        drop(sim);
        return paused.into_stack(state);
    }
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_paused)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_draw_swipe(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let draw = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_draw_swipe = draw;
    }
    Ok(0)
}

pub(super) fn get_draw_swipe(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_draw_swipe)
        .unwrap_or(true);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_draw_edge(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let draw = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_draw_edge = draw;
    }
    Ok(0)
}

pub(super) fn get_draw_edge(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_draw_edge)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_draw_bling(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let draw = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_draw_bling = draw;
    }
    Ok(0)
}

pub(super) fn get_draw_bling(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_draw_bling)
        .unwrap_or(true);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_reverse(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let rev = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_reverse = rev;
    }
    Ok(0)
}

pub(super) fn get_reverse(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_reverse)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_hide_countdown_numbers(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let hide = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_hide_countdown = hide;
    }
    Ok(0)
}

pub(super) fn get_hide_countdown_numbers(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_hide_countdown)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_edge_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_edge_scale = scale;
    }
    Ok(0)
}

pub(super) fn get_edge_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_edge_scale)
        .unwrap_or(1.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_minimum_countdown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let ms = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_min_countdown_duration_ms = ms;
    }
    Ok(0)
}

pub(super) fn get_minimum_countdown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_min_countdown_duration_ms)
        .unwrap_or(0.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_use_aura_display_time(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_use_aura_display_time = enabled;
    }
    Ok(0)
}

pub(super) fn get_use_aura_display_time(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_use_aura_display_time)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_use_circular_edge(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_use_circular_edge = enabled;
    }
    Ok(0)
}

pub(super) fn set_countdown_abbrev_threshold(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let threshold = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_countdown_abbrev_threshold_seconds = threshold;
    }
    Ok(0)
}

pub(super) fn get_countdown_abbrev_threshold(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let threshold = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_countdown_abbrev_threshold_seconds)
        .unwrap_or(0.0);
    drop(sim);
    threshold.into_stack(state)
}

pub(super) fn set_countdown_milliseconds_threshold(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let threshold = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut(id) {
        f.cooldown_countdown_milliseconds_threshold_seconds = threshold;
    }
    Ok(0)
}

pub(super) fn get_countdown_milliseconds_threshold(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let threshold = sim
        .widgets
        .get(id)
        .map(|f| f.cooldown_countdown_milliseconds_threshold_seconds)
        .unwrap_or(0.0);
    drop(sim);
    threshold.into_stack(state)
}

pub(super) fn set_swipe_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::widgets_shared::opt_string(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_swipe_texture = path;
    }
    Ok(0)
}

pub(super) fn set_bling_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::widgets_shared::opt_string(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_bling_texture = path;
    }
    Ok(0)
}

pub(super) fn set_edge_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::widgets_shared::opt_string(state, 2);
    let tint = super::widgets_shared::rgba_from_stack(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_edge_texture = path;
        if let Some(tint) = tint {
            f.cooldown_edge_color = tint;
        }
    }
    Ok(0)
}

pub(super) fn set_swipe_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = super::widgets_shared::val_to_f64(stack_val(state, 2)) as f32;
    let g = super::widgets_shared::val_to_f64(stack_val(state, 3)) as f32;
    let b = super::widgets_shared::val_to_f64(stack_val(state, 4)) as f32;
    let a = super::widgets_shared::val_to_f64(stack_val(state, 5)) as f32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.attributes.insert(
            "__swipe_color".to_string(),
            crate::widget::AttributeValue::String(format!("{},{},{},{}", r, g, b, a)),
        );
    }
    Ok(0)
}

pub(super) fn set_edge_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = super::widgets_shared::val_to_f64(stack_val(state, 2)) as f32;
    let g = super::widgets_shared::val_to_f64(stack_val(state, 3)) as f32;
    let b = super::widgets_shared::val_to_f64(stack_val(state, 4)) as f32;
    let a = super::widgets_shared::val_to_f64(stack_val(state, 5)) as f32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_edge_color = crate::widget::Color::new(r, g, b, a);
    }
    Ok(0)
}

pub(super) fn vector2_from_stack(state: &mut LuaState, index: i32) -> Option<(f32, f32)> {
    let vector = stack_val(state, index);
    vector2_from_xy_fields(state, vector).or_else(|| vector2_from_get_xy(state, vector))
}

pub(super) fn vector2_from_xy_fields(state: &mut LuaState, vector: Val) -> Option<(f32, f32)> {
    let Val::Num(x) = table_get(state, vector, "x") else {
        return None;
    };
    let Val::Num(y) = table_get(state, vector, "y") else {
        return None;
    };
    Some((x as f32, y as f32))
}

pub(super) fn vector2_from_get_xy(state: &mut LuaState, vector: Val) -> Option<(f32, f32)> {
    let get_xy = table_get(state, vector, "GetXY");
    let values = call_function_state_multi(state, get_xy, &[vector]).ok()?;
    let [Val::Num(x), Val::Num(y), ..] = values.as_slice() else {
        return None;
    };
    Some((*x as f32, *y as f32))
}

pub(super) fn set_tex_coord_range(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some((low_x, low_y)) = vector2_from_stack(state, 2) else {
        return Ok(0);
    };
    let Some((high_x, high_y)) = vector2_from_stack(state, 3) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.cooldown_tex_coord_range = Some((low_x, low_y, high_x, high_y));
    }
    Ok(0)
}

fn countdown_label(state: &mut LuaState, parent: u64) -> LuaResult<u64> {
    if let Some(child) = borrow_state(state)?
        .widgets
        .get(parent)
        .and_then(|f| f.cooldown_countdown_font_string_id)
    {
        return Ok(child);
    }
    let (child, _) = crate::lua_api::frame::allocate(state, "FontString", None, Some(parent))?;
    borrow_state_mut(state)?
        .widgets
        .get_mut(parent)
        .unwrap()
        .cooldown_countdown_font_string_id = Some(child);
    Ok(child)
}
pub(super) fn set_countdown_font(state: &mut LuaState) -> LuaResult<u32> {
    let parent = frame_id_from_stack(state, 1)?;
    let name = String::from_stack(state, 2)?;
    let child = countdown_label(state, parent)?;
    let reference = crate::lua_api::frame::reference(state, child);
    let style = table_get(state, Val::Table(state.global), &name);
    if !style.is_nil() {
        let key = create_string(state, "SetFontObject");
        let method = state.gettable(reference, key)?;
        call_function_state(state, method, &[reference, style])?;
    }
    borrow_state_mut(state)?
        .widgets
        .get_mut_visual(child)
        .unwrap()
        .font = Some(name);
    Ok(0)
}
pub(super) fn get_countdown_font_string(state: &mut LuaState) -> LuaResult<u32> {
    let parent = frame_id_from_stack(state, 1)?;
    let child = countdown_label(state, parent)?;
    let value = crate::lua_api::frame::reference(state, child);
    value.into_stack(state)
}
