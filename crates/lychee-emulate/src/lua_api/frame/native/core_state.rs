use super::*;
use crate::lua_api::SimState;
use crate::widget::Frame;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/alpha.rs, GPL-3.0-only).

pub(super) fn get_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 128)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).map(|f| f.alpha).unwrap_or(1.0);
    drop(sim);
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn get_effective_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 128)?;
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|f| f.effective_alpha)
        .unwrap_or(1.0);
    drop(sim);
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn set_alpha_from_boolean(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let flag = arg_bool(state, 2);
    let alpha_if_true = opt_f32_or(state, 3, 1.0);
    let alpha_if_false = opt_f32_or(state, 4, 0.0);
    let new_alpha = if flag { alpha_if_true } else { alpha_if_false }.clamp(0.0, 1.0);
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .map(|f| f.alpha != new_alpha)
        .unwrap_or(false);
    if !changed {
        return Ok(0);
    }
    let parent_eff = parent_effective_alpha(&sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.alpha = new_alpha;
    }
    sim.widgets.propagate_effective_alpha(id, parent_eff);
    Ok(0)
}

pub(super) fn opt_f32_or(state: &LuaState, index: i32, default: f32) -> f32 {
    match crate::bridge::stack_val(state, index) {
        Val::Num(n) => n as f32,
        _ => default,
    }
}

pub(super) fn set_ignore_parent_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let ignore = arg_bool(state, 2);
    let mut sim = borrow_state_mut(state)?;
    let parent_eff = parent_effective_alpha(&sim, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.ignore_parent_alpha = ignore;
    }
    sim.widgets.propagate_effective_alpha(id, parent_eff);
    Ok(0)
}

frame_get!(get_ignore_parent_alpha, |f| f.ignore_parent_alpha);

pub(super) fn parent_effective_alpha(sim: &crate::lua_api::SimState, id: u64) -> f32 {
    sim.widgets
        .get(id)
        .and_then(|f| f.parent_id)
        .and_then(|pid| sim.widgets.get(pid))
        .map(|p| p.effective_alpha)
        .unwrap_or(1.0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/identity.rs, GPL-3.0-only).

pub(super) fn get_debug_name(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let debug_name = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|frame| {
                frame
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("{}:{id}", frame.widget_type.as_str()))
            })
            .unwrap_or_else(|| format!("Frame:{id}"))
    };
    let debug_name_val = create_string(state, &debug_name);
    state.push(debug_name_val);
    Ok(1)
}

pub(super) fn set_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let user_id = i32::from_stack(state, 2)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetID");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut(id) {
        f.user_id = user_id;
    }
    Ok(0)
}

frame_get!(get_id, |f| f.user_id as f64);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/input.rs, GPL-3.0-only).

frame_get!(is_mouse_enabled, |frame| frame.mouse_enabled
    || frame.mouse_motion_enabled);

frame_get!(is_mouse_wheel_enabled, |frame| frame.mouse_wheel_enabled);

frame_get!(is_keyboard_enabled, |frame| frame.keyboard_enabled);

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

frame_get!(is_mouse_motion_enabled, |frame| frame.mouse_motion_enabled);

frame_get!(is_mouse_click_enabled, |frame| frame.mouse_enabled);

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

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/region.rs, GPL-3.0-only).

frame_get!(is_rect_valid, |f| f.rect_valid);

pub(super) fn is_object_loaded(state: &mut LuaState) -> LuaResult<u32> {
    let _id = frame_id(state, 1)?;
    state.push(Val::Bool(true));
    Ok(1)
}

pub(super) fn stop_animating(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    crate::lua_api::animation_runtime::stop_owner(state, id)?;
    Ok(0)
}

pub(super) fn intersects(state: &mut LuaState) -> LuaResult<u32> {
    let this_id = frame_id(state, 1)?;
    let other_val = stack_val(state, 2);
    let Some(other_id) = extract_frame_id(state, other_val) else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    {
        let mut sim = borrow_state_mut(state)?;
        sim.resolve_rect_if_dirty(this_id);
        sim.resolve_rect_if_dirty(other_id);
    }
    let sim = borrow_state(state)?;
    let Some(this_rect) = sim.widgets.get(this_id).and_then(|f| f.layout_rect) else {
        drop(sim);
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let Some(other_rect) = sim.widgets.get(other_id).and_then(|f| f.layout_rect) else {
        drop(sim);
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let result = layout_rects_intersect(this_rect, other_rect);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn layout_rects_intersect(a: crate::UiRect, b: crate::UiRect) -> bool {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    right > left && bottom > top
}

pub(super) fn is_draw_layer_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let layer_name = String::from_stack(state, 2)?;
    let Some(layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|frame| frame.is_draw_layer_enabled(layer))
        .unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn set_draw_layer_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let layer_name = String::from_stack(state, 2)?;
    let enabled = arg_bool(state, 3);
    let Some(layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.set_draw_layer_enabled(layer, enabled);
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/round_layout.rs, GPL-3.0-only).

frame_get!(get_round_layout, |f| f.round_layout_to_nearest_pixel);

pub(super) fn set_round_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let enabled = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetRoundLayoutToNearestPixel");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get_mut_visual(id) else {
        return Ok(0);
    };
    frame.round_layout_to_nearest_pixel = enabled;
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/scale.rs, GPL-3.0-only).

frame_get!(get_scale, |f| f.scale as f64);

frame_get!(get_effective_scale, |f| f.effective_scale as f64);

pub(super) fn set_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let scale = match stack_val(state, 2) {
        Val::Num(n) => n as f32,
        _ => return Ok(0),
    };
    if scale <= 0.0 {
        return handle_non_positive_scale(state, id);
    }
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetScale");
        return Ok(0);
    }
    apply_scale_change(state, id, scale)?;
    Ok(0)
}

pub(super) fn apply_scale_change(state: &LuaState, id: u64, scale: f32) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get(id) else {
        return Ok(());
    };
    if frame.scale == scale {
        return Ok(());
    }

    let parent_eff_scale = frame
        .parent_id
        .and_then(|parent_id| sim.widgets.get(parent_id))
        .map(|parent| parent.effective_scale)
        .unwrap_or(1.0);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.scale = scale;
    }
    sim.widgets.propagate_effective_scale(id, parent_eff_scale);
    sim.widgets.mark_rect_dirty(id);
    Ok(())
}

pub(super) fn handle_non_positive_scale(state: &mut LuaState, id: u64) -> LuaResult<u32> {
    let sim = borrow_state(state)?;
    if is_map_canvas_scroll_child(&sim, id) {
        return Ok(0);
    }
    Err(runtime_error(non_positive_scale_message(&sim, id)))
}

pub(super) fn non_positive_scale_message(sim: &SimState, id: u64) -> String {
    let frame = sim.widgets.get(id);
    let frame_name = frame
        .and_then(|frame| frame.name.as_deref())
        .unwrap_or("<unnamed>");
    let frame_type = frame
        .map(|frame| format!("{:?}", frame.widget_type))
        .unwrap_or_else(|| "<missing>".to_string());
    let parent_name = ancestor_name(sim, frame.and_then(|frame| frame.parent_id), "<no-parent>");
    let grandparent_id = frame
        .and_then(|frame| frame.parent_id)
        .and_then(|parent_id| sim.widgets.get(parent_id))
        .and_then(|parent| parent.parent_id);
    let grandparent_name = ancestor_name(sim, grandparent_id, "<no-grandparent>");
    let size = frame
        .map(|frame| format!("{}x{}", frame.width, frame.height))
        .unwrap_or_else(|| "<missing>".to_string());
    format!(
        "Frame:SetScale(): Scale must be > 0 on {frame_name} [{frame_type}] parent={parent_name} grandparent={grandparent_name} size={size}"
    )
}

pub(super) fn ancestor_name(sim: &SimState, id: Option<u64>, fallback: &str) -> String {
    id.and_then(|id| sim.widgets.get(id))
        .and_then(|frame| frame.name.as_deref())
        .unwrap_or(fallback)
        .to_string()
}

pub(super) fn is_map_canvas_scroll_child(sim: &SimState, id: u64) -> bool {
    let Some(frame) = sim.widgets.get(id) else {
        return false;
    };
    let Some(parent_id) = frame.parent_id else {
        return false;
    };
    let Some(parent) = sim.widgets.get(parent_id) else {
        return false;
    };
    if parent.children_keys.get("Child") != Some(&id) {
        return false;
    }
    let Some(grandparent_id) = parent.parent_id else {
        return false;
    };
    let Some(grandparent) = sim.widgets.get(grandparent_id) else {
        return false;
    };
    grandparent.children_keys.get("ScrollContainer") == Some(&parent_id)
}

pub(super) fn set_ignore_parent_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let ignore = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetIgnoreParentScale");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .map(|f| f.ignore_parent_scale != ignore)
        .unwrap_or(false);
    if !changed {
        return Ok(0);
    }
    let parent_eff_scale = sim
        .widgets
        .get(id)
        .and_then(|f| f.parent_id)
        .and_then(|pid| sim.widgets.get(pid))
        .map(|p| p.effective_scale)
        .unwrap_or(1.0);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.ignore_parent_scale = ignore;
    }
    sim.widgets.propagate_effective_scale(id, parent_eff_scale);
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}

frame_get!(get_ignore_parent_scale, |f| f.ignore_parent_scale);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/strata_level.rs, GPL-3.0-only).

pub(super) fn get_frame_strata(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let strata = frame_strata_name(state, id)?;
    let val = create_string(state, strata);
    state.push(val);
    Ok(1)
}

pub(super) fn frame_strata_name(state: &mut LuaState, id: u64) -> LuaResult<&'static str> {
    let sim = borrow_state(state)?;
    let strata = sim
        .widgets
        .get(id)
        .map(|frame| frame.frame_strata.as_str())
        .unwrap_or("MEDIUM");
    Ok(strata)
}

pub(super) fn set_fixed_frame_strata(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fixed = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetFixedFrameStrata");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.has_fixed_frame_strata = fixed;
    }
    Ok(0)
}

frame_get!(has_fixed_frame_strata, |frame| frame.has_fixed_frame_strata);

frame_get!(get_frame_level, |f| f.frame_level as f64);

pub(super) fn set_fixed_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fixed = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetFixedFrameLevel");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.has_fixed_frame_level = fixed;
    }
    Ok(0)
}

frame_get!(has_fixed_frame_level, |frame| frame.has_fixed_frame_level);

frame_get!(is_toplevel, |frame| frame.toplevel);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/visibility.rs, GPL-3.0-only).

pub(super) fn set_collapses_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let val = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetCollapsesLayout");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.collapses_layout = val;
    }
    Ok(0)
}

frame_get!(collapses_layout, |f| f.collapses_layout);

pub(super) fn is_collapsed(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = is_collapsed_impl(&sim, id);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_menu_open(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let has_menu = crate::lua_api::methods::table_get(state, fields, "menu") != Val::Nil;
    state.push(Val::Bool(has_menu));
    Ok(1)
}

pub(super) fn is_collapsed_impl(state: &crate::lua_api::SimState, id: u64) -> bool {
    let frame = match state.widgets.get(id) {
        Some(f) => f,
        None => return false,
    };
    if !frame.collapses_layout {
        return false;
    }
    let mut visible = frame.visible;
    let mut cur_parent = frame.parent_id;
    while visible {
        match cur_parent.and_then(|pid| state.widgets.get(pid)) {
            Some(p) if p.visible => cur_parent = p.parent_id,
            Some(_) => {
                visible = false;
            }
            None => break,
        }
    }
    !visible
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/highlight.rs, GPL-3.0-only).

pub(super) fn desaturate_hierarchy(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturation = f64::from_stack(state, 2)?;
    let exclude_root = Option::<bool>::from_stack(state, 3)?.unwrap_or(false);
    let mut sim = borrow_state_mut(state)?;
    let ids = collect_descendants(&sim.widgets, id, exclude_root);
    let desaturated = desaturation > 0.0;
    for fid in ids {
        if let Some(f) = sim.widgets.get_mut_visual(fid) {
            f.desaturated = desaturated;
        }
    }
    Ok(0)
}

pub(crate) fn collect_descendants(
    widgets: &crate::widget::WidgetRegistry,
    root_id: u64,
    exclude_root: bool,
) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut stack = vec![root_id];
    while let Some(fid) = stack.pop() {
        if !(exclude_root && fid == root_id) {
            ids.push(fid);
        }
        if let Some(f) = widgets.get(fid) {
            stack.extend(f.children.iter().rev().copied());
        }
    }
    ids
}

frame_get!(is_highlight_locked, |frame| frame.highlight_locked);

frame_get!(is_ignoring_children_for_bounds, |frame| frame
    .ignoring_children_for_bounds);

frame_set!(
    set_ignoring_children_for_bounds,
    |state| bool::from_stack(state, 2)?,
    |f, value| f.ignoring_children_for_bounds = value,
    get_mut
);

fn set_highlight(state: &mut LuaState, locked: bool) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.highlight_locked = locked;
    }
    // Scene emission combines this flag with pointer hover for attached highlight textures.
    Ok(0)
}
pub(super) fn lock_highlight(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, true)
}
pub(super) fn unlock_highlight(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, false)
}
pub(super) fn set_highlight_locked(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, bool::from_stack(s, 2)?)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/frame_level.rs, GPL-3.0-only).

pub(super) fn get_highest_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let iterate_all = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
    let level = highest_frame_level(&borrow_state(state)?.widgets, id, iterate_all);
    state.push(Val::Num(level as f64));
    Ok(1)
}

pub(super) fn highest_frame_level(
    widgets: &crate::widget::WidgetRegistry,
    root_id: u64,
    iterate_all_children: bool,
) -> i32 {
    let Some(root) = widgets.get(root_id) else {
        return 0;
    };
    if !iterate_all_children {
        return root.frame_level;
    }
    let mut highest = root.frame_level;
    let mut queue = root.children.clone();
    while let Some(child_id) = queue.pop() {
        let Some(child) = widgets.get(child_id) else {
            continue;
        };
        highest = highest.max(child.frame_level);
        queue.extend(child.children.iter().copied());
    }
    highest
}

pub(super) fn is_using_parent_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // IsUsingParentLevel is only true when useParentLevel / SetUsingParentLevel
    // was explicitly requested — NOT for every non-fixed frame. A bare XML
    // frameLevel is non-fixed yet reports false (XmlFrameLevelProbe, 12.0.5).
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.uses_parent_level)
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn set_using_parent_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let using_parent_level = bool::from_stack(state, 2)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetUsingParentLevel");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let inherited_level = inherited_parent_level(&sim.widgets, id);
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.has_fixed_frame_level = !using_parent_level;
        // uses_parent_level is the explicit flag IsUsingParentLevel() reports —
        // set it only here and via XML useParentLevel, NOT for every non-fixed
        // frame (a bare frameLevel is non-fixed yet reports false).
        frame.uses_parent_level = using_parent_level;
        if let Some(level) = inherited_level.filter(|_| using_parent_level) {
            frame.frame_level = level;
        }
    }
    super::hierarchy_anchors::recalculate_strata_level_pub(&mut sim.widgets, id);
    Ok(0)
}

pub(super) fn inherited_parent_level(
    widgets: &crate::widget::WidgetRegistry,
    id: u64,
) -> Option<i32> {
    let frame = widgets.get(id)?;
    let parent_level = widgets.get(frame.parent_id?)?.frame_level;
    Some(parent_level + frame.frame_level_offset.unwrap_or(1))
}

pub(super) fn raise(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "Raise");
        return Ok(0);
    }
    borrow_state_mut(state)?.raise_frame(id);
    Ok(0)
}
pub(super) fn lower(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "Lower");
        return Ok(0);
    }
    borrow_state_mut(state)?.lower_frame(id);
    Ok(0)
}
pub(super) fn get_raised_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // Native top-level controls gain a shared raised level on Show/Raise;
    // ordinary sibling Raise/Lower retains zero and its separate tie-breaker.
    let level = borrow_state(state)?.raised_frame_level(id);
    state.push(Val::Num(level as f64));
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/frame_buffer.rs, GPL-3.0-only).

frame_get!(is_frame_buffer, |f| f.is_frame_buffer);

pub(super) fn rotate_textures(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let radians = match stack_val(state, 2) {
        Val::Num(n) => n as f32,
        _ => 0.0,
    };
    let mut sim = borrow_state_mut(state)?;
    rotate_descendant_textures(&mut sim, id, radians);
    Ok(0)
}

pub(super) fn rotate_descendant_textures(
    sim: &mut crate::lua_api::SimState,
    frame_id: u64,
    radians: f32,
) {
    let mut pending = vec![frame_id];
    while let Some(current_id) = pending.pop() {
        let Some(frame) = sim.widgets.get(current_id) else {
            continue;
        };
        let child_ids = frame.children.clone();
        pending.extend(child_ids.iter().copied());
        for child_id in child_ids {
            if let Some(child) = sim.widgets.get_mut_visual(child_id)
                && child.widget_type == crate::widget::WidgetType::Texture
            {
                child.rotation = radians;
            }
        }
    }
}

frame_set!(
    set_is_frame_buffer,
    |state| bool::from_stack(state, 2)?,
    |f, value| f.is_frame_buffer = value,
    get_mut
);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/gamepad.rs, GPL-3.0-only).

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

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/propagation.rs, GPL-3.0-only).

frame_get!(does_hyperlink_propagate_to_parent, |frame| frame
    .propagate_hyperlinks_to_parent);

pub(super) fn set_propagation(
    state: &mut LuaState,
    method: &str,
    apply: fn(&mut Frame, bool),
) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = bool::from_stack(state, 2)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, method);
        return Ok(0);
    }
    if let Some(f) = borrow_state_mut(state)?.widgets.get_mut(id) {
        apply(f, value)
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/render_layers.rs, GPL-3.0-only).
const WINDOW_FIELD: &str = "__window";

pub(super) fn get_effectively_flattens_render_layers(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = any_ancestor_flattens(&borrow_state(state)?.widgets, id);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn any_ancestor_flattens(widgets: &crate::widget::WidgetRegistry, start: u64) -> bool {
    let mut current = Some(start);
    while let Some(fid) = current {
        let Some(f) = widgets.get(fid) else { break };
        if f.flattens_render_layers {
            return true;
        }
        current = f.parent_id;
    }
    false
}

frame_get!(get_flattens_render_layers, |frame| frame
    .flattens_render_layers);

frame_get!(get_dont_save_position, |frame| frame.dont_save_position);

frame_visual_set!(
    set_dont_save_position,
    |state| matches!(stack_val(state, 2), Val::Bool(true)),
    |f, value| f.dont_save_position = value
);

pub(super) fn get_window(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let window = table_get(state, fields, WINDOW_FIELD);
    state.push(window);
    Ok(1)
}

pub(super) fn set_window(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = stack_val(state, 2);
    let fields = get_or_create_frame_fields(state, id);
    table_set(state, fields, WINDOW_FIELD, value);
    let mut sim = borrow_state_mut(state)?;
    if sim.profile.source_family.is_mainline_family()
        && let Some(frame) = sim.widgets.get_mut(id)
        && frame.has_frame_carrier()
    {
        frame.has_window_movement_context = matches!(value, Val::Table(_));
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/alpha_gradient.rs, GPL-3.0-only).

frame_get!(has_alpha_gradient, |f| f.alpha_gradient.is_some());

pub(super) fn get_alpha_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let gradient = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.alpha_gradient.as_deref().copied());
    let (start, length) = gradient
        .map(|gradient| (gradient.start, gradient.length))
        .unwrap_or((0.0, 0.0));
    state.push(Val::Num(start as f64));
    state.push(Val::Num(length as f64));
    Ok(2)
}

pub(super) fn clear(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if let Some(f) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        f.alpha_gradient = None
    }
    Ok(0)
}
pub(super) fn set_gradient_colors(state: &mut LuaState) -> LuaResult<u32> {
    use crate::c_api::string_encoding::hyperlinks::{StripHyperlinksOptions, strip_hyperlinks};
    let id = frame_id_from_stack(state, 1)?;
    let start = match stack_val(state, 2) {
        Val::Num(v) => v as f32,
        _ => 0.,
    };
    let length = match stack_val(state, 3) {
        Val::Num(v) => v as f32,
        point @ Val::Table(_) => match table_get(state, point, "y") {
            Val::Num(v) => v as f32,
            _ => 1.,
        },
        _ => 1.,
    };
    let mut host = borrow_state_mut(state)?;
    let mut continuing = true;
    if let Some(f) = host.widgets.get_mut_visual(id) {
        if f.widget_type == crate::widget::WidgetType::FontString {
            let text = strip_hyperlinks(
                f.text.as_deref().unwrap_or_default(),
                &StripHyperlinksOptions {
                    maintain_brackets: true,
                    ..Default::default()
                },
            );
            continuing = start < text.chars().count() as f32;
        }
        f.alpha_gradient = Some(Box::new(crate::widget::AlphaGradient {
            start,
            length: length.max(0.),
        }));
    }
    drop(host);
    continuing.into_stack(state)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/draw_layer.rs, GPL-3.0-only).

pub(super) fn toggle_draw_layer(state: &mut LuaState, enabled: bool) -> LuaResult<u32> {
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

pub(super) fn push_frame_bool(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    read_frame(state, read)?.into_stack(state)
}
