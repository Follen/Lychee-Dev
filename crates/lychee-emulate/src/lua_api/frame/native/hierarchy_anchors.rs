use super::*;
use crate::ResizeAnchor;
use crate::widget::Anchor;
use crate::widget::AnchorPoint;
use crate::widget::Frame;
use crate::widget::FrameStrata;
use crate::widget::WidgetRegistry;
use crate::widget::clamp_geometry::COORDINATE_ROOT;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/anchors.rs, GPL-3.0-only).

pub(super) fn get_line_endpoint(state: &mut LuaState, is_start: bool) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let anchor = {
        let sim = borrow_state(state)?;
        let Some(frame) = sim.widgets.get(id) else {
            return Ok(0);
        };
        if frame.widget_type != crate::widget::WidgetType::Line {
            return Ok(0);
        }
        if is_start {
            frame.line_start.clone()
        } else {
            frame.line_end.clone()
        }
    };

    let Some(anchor) = anchor else {
        return Ok(0);
    };

    let point_val = create_string(state, anchor.point.as_str());
    let target_val = match anchor.target_id {
        Some(target_id) => frame_global_or_ref(state, target_id)?,
        None => Val::Nil,
    };
    state.push(point_val);
    state.push(target_val);
    state.push(Val::Num(anchor.x_offset as f64));
    state.push(Val::Num(anchor.y_offset as f64));
    Ok(4)
}

pub(super) fn clear_point(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "ClearPoint");
        return Ok(0);
    }
    let Some(point_name) = val_to_string(state, stack_val(state, 2)) else {
        return Ok(0);
    };
    let Some(point) = AnchorPoint::from_str(&point_name) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let mut removed_targets = Vec::new();
    let mut remaining_targets = std::collections::HashSet::new();
    let mut changed = false;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let before = frame.anchors.len();
        frame.anchors.retain(|anchor| {
            if anchor.point == point {
                if let Some(tid) = anchor.relative_to_id {
                    removed_targets.push(tid as u64);
                }
                false
            } else {
                if let Some(tid) = anchor.relative_to_id {
                    remaining_targets.insert(tid as u64);
                }
                true
            }
        });
        changed = frame.anchors.len() != before;
    }
    if changed {
        for tid in removed_targets {
            if !remaining_targets.contains(&tid) {
                sim.widgets.remove_anchor_dependent(tid, id);
            }
        }
        sim.widgets.mark_anchor_rect_dirty(id);
    }
    Ok(0)
}

pub(super) fn clear_points_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "ClearPointsOffset");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        for anchor in &mut frame.anchors {
            anchor.x_offset = 0.0;
            anchor.y_offset = 0.0;
        }
    }
    sim.widgets.mark_anchor_rect_dirty(id);
    Ok(0)
}

pub(super) fn adjust_points_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x_offset = f64::from_stack(state, 2)? as f32;
    let y_offset = f64::from_stack(state, 3)? as f32;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "AdjustPointsOffset");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_for_anchor_edit(id) {
        for anchor in &mut frame.anchors {
            anchor.x_offset += x_offset;
            anchor.y_offset += y_offset;
        }
    }
    sim.widgets.mark_anchor_rect_dirty(id);
    Ok(0)
}

pub(super) fn get_point_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_geometry_readable(state, id)?;
    let point_name = String::from_stack(state, 2)?;
    let point_upper = point_name.to_uppercase();
    let anchor_data = {
        let sim = borrow_state(state)?;
        let Some(frame) = sim.widgets.get(id) else {
            return Ok(0);
        };
        frame
            .anchors
            .iter()
            .find(|a| a.point.as_str().to_uppercase() == point_upper)
            .map(|a| {
                (
                    a.point,
                    a.relative_to_id,
                    a.relative_point,
                    a.x_offset,
                    a.y_offset,
                )
            })
    };
    let Some((point, relative_to_id, relative_point, x_offset, y_offset)) = anchor_data else {
        return Ok(0);
    };
    push_anchor_values(
        state,
        point,
        relative_to_id,
        relative_point,
        x_offset,
        y_offset,
    )
}

pub(super) fn push_anchor_values(
    state: &mut LuaState,
    point: crate::widget::AnchorPoint,
    relative_to_id: Option<usize>,
    relative_point: crate::widget::AnchorPoint,
    x_offset: f32,
    y_offset: f32,
) -> LuaResult<u32> {
    let point_str = create_string(state, point.as_str());
    state.push(point_str);
    match relative_to_id.filter(|id| *id != COORDINATE_ROOT) {
        Some(rid) => {
            let rel_val = frame_global_or_ref(state, rid as u64)?;
            state.push(rel_val);
        }
        None => state.push(Val::Nil),
    }
    let rel_point_str = create_string(state, relative_point.as_str());
    state.push(rel_point_str);
    state.push(Val::Num(x_offset as f64));
    state.push(Val::Num(y_offset as f64));
    Ok(5)
}

pub(super) fn set_line_endpoint(state: &mut LuaState, is_start: bool) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (point, target_id, x_offset, y_offset) = parse_line_anchor_args(state, id)?;

    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id)
        && frame.widget_type == crate::widget::WidgetType::Line
    {
        let anchor = crate::widget::LineAnchor {
            point,
            target_id,
            x_offset,
            y_offset,
        };
        if is_start {
            frame.line_start = Some(anchor);
        } else {
            frame.line_end = Some(anchor);
        }
        sim.widgets.mark_rect_dirty(id);
    }

    Ok(0)
}

fn parse_line_anchor_args(
    state: &mut LuaState,
    frame_id: u64,
) -> LuaResult<(crate::widget::AnchorPoint, Option<u64>, f32, f32)> {
    let point_name = String::from_stack(state, 2)?;
    let point = crate::widget::AnchorPoint::from_str(&point_name).ok_or_else(|| {
        runtime_error(format!(
            "Line anchor point must be a valid region point, got {point_name}"
        ))
    })?;

    let arg3 = stack_val(state, 3);
    let arg4 = stack_val(state, 4);
    let arg5 = stack_val(state, 5);

    let x = match arg3 {
        Val::Num(n) => Some(n as f32),
        _ => None,
    };
    let y = match arg4 {
        Val::Num(n) => Some(n as f32),
        _ => None,
    };
    if let (Some(x_offset), Some(y_offset)) = (x, y) {
        let target = borrow_state(state)?
            .widgets
            .get(frame_id)
            .and_then(|f| f.parent_id);
        return Ok((point, target, x_offset, y_offset));
    }

    let target_id = extract_frame_id(state, arg3)
        .or_else(|| {
            val_to_string(state, arg3)
                .and_then(|key| borrow_state(state).ok()?.widgets.get_id_by_name(&key))
        })
        .or_else(|| borrow_state(state).ok()?.widgets.get(frame_id)?.parent_id);
    let x_offset = match arg4 {
        Val::Num(n) => n as f32,
        _ => 0.0,
    };
    let y_offset = match arg5 {
        Val::Num(n) => n as f32,
        _ => 0.0,
    };
    Ok((point, target_id, x_offset, y_offset))
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/hierarchy.rs, GPL-3.0-only).

pub(super) fn get_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let key = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|child| {
            child.parent_key.clone().or_else(|| {
                child
                    .parent_id
                    .and_then(|parent_id| find_parent_key_for_child(&sim.widgets, parent_id, id))
            })
        })
    };
    match key {
        Some(k) => {
            let val = create_string(state, &k);
            state.push(val);
            Ok(1)
        }
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
    }
}

pub(super) fn find_parent_key_for_child(
    widgets: &WidgetRegistry,
    parent_id: u64,
    child_id: u64,
) -> Option<String> {
    widgets.get(parent_id).and_then(|parent| {
        parent
            .children_keys
            .iter()
            .find_map(|(key, mapped_id)| (*mapped_id == child_id).then(|| key.clone()))
    })
}

pub(super) fn add_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let Some(mask_id) = extract_frame_id(state, stack_val(state, 2)) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let is_mask = sim.widgets.get(mask_id).map(|f| f.is_mask).unwrap_or(false);
    if !is_mask {
        return Ok(0);
    }
    if let Some(texture) = sim.widgets.get_mut_visual(texture_id) {
        add_mask_texture_id(texture, mask_id);
    }
    Ok(0)
}

pub(super) fn add_mask_texture_id(texture: &mut crate::widget::Frame, mask_id: u64) {
    if texture.mask_textures.contains(&mask_id) {
        return;
    }
    texture.mask_textures.push(mask_id);
}

pub(super) fn remove_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let Some(mask_id) = extract_frame_id(state, stack_val(state, 2)) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(texture) = sim.widgets.get_mut_visual(texture_id) {
        texture.mask_textures.retain(|id| *id != mask_id);
    }
    Ok(0)
}

pub(super) fn get_num_mask_textures(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let count = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(texture_id)
            .map(|f| f.mask_textures.len())
            .unwrap_or(0)
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

pub(super) fn get_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let index = i64::from_stack(state, 2).unwrap_or(1);
    let mask_id = {
        let sim = borrow_state(state)?;
        if index <= 0 {
            None
        } else {
            sim.widgets
                .get(texture_id)
                .and_then(|f| f.mask_textures.get((index - 1) as usize).copied())
        }
    };
    if let Some(mask_id) = mask_id {
        let mask_ref = frame_ref(state, mask_id)?;
        state.push(mask_ref);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

pub(super) fn set_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let key = String::from_stack(state, 2)?;
    let clear_existing = bool::from_stack(state, 3)?;
    let parent_id = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|f| f.parent_id)
    };
    let Some(pid) = parent_id else {
        return Ok(0);
    };

    let aliases_to_clear = update_parent_key_state(state, pid, id, &key, clear_existing)?;

    for alias in aliases_to_clear {
        clear_child_from_rilua_parent_key(state, pid, &alias, id)?;
    }
    crate::lua_api::methods::sync_child_to_rilua(state, pid, &key, id)?;
    Ok(0)
}

pub(super) fn clear_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let child_id = frame_id_from_stack(state, 1)?;
    let parent_id = borrow_state(state)?
        .widgets
        .get(child_id)
        .and_then(|child| child.parent_id);
    let Some(parent_id) = parent_id else {
        return Ok(0);
    };
    let keys = parent_keys_for_child(&borrow_state(state)?.widgets, parent_id, child_id);
    {
        let mut sim = borrow_state_mut(state)?;
        if let Some(parent) = sim.widgets.get_mut_visual(parent_id) {
            parent.children_keys.retain(|_, id| *id != child_id);
        }
        if let Some(child) = sim.widgets.get_mut(child_id) {
            child.parent_key = None;
        }
    }
    for key in keys {
        clear_child_from_rilua_parent_key(state, parent_id, &key, child_id)?;
    }
    Ok(0)
}

fn update_parent_key_state(
    state: &mut LuaState,
    parent_id: u64,
    child_id: u64,
    key: &str,
    clear_existing: bool,
) -> LuaResult<Vec<String>> {
    let mut sim = borrow_state_mut(state)?;
    let existing_key = existing_parent_key_for_child(&sim.widgets, parent_id, child_id);
    let aliases_to_clear = if clear_existing {
        parent_keys_for_child(&sim.widgets, parent_id, child_id)
    } else {
        Vec::new()
    };

    if let Some(parent) = sim.widgets.get_mut_visual(parent_id) {
        if clear_existing {
            parent
                .children_keys
                .retain(|_, mapped_id| *mapped_id != child_id);
        }
        parent.children_keys.insert(key.to_string(), child_id);
    }
    if let Some(child) = sim.widgets.get_mut(child_id) {
        child.parent_key = if clear_existing {
            Some(key.to_string())
        } else {
            existing_key.or_else(|| Some(key.to_string()))
        };
    }
    Ok(aliases_to_clear)
}

fn existing_parent_key_for_child(
    widgets: &WidgetRegistry,
    parent_id: u64,
    child_id: u64,
) -> Option<String> {
    widgets
        .get(child_id)
        .and_then(|child| child.parent_key.clone())
        .or_else(|| find_parent_key_for_child(widgets, parent_id, child_id))
}

fn parent_keys_for_child(widgets: &WidgetRegistry, parent_id: u64, child_id: u64) -> Vec<String> {
    widgets
        .get(parent_id)
        .map(|parent| {
            parent
                .children_keys
                .iter()
                .filter(|(_, mapped_id)| **mapped_id == child_id)
                .map(|(key, _)| key.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn clear_child_from_rilua_parent_key(
    state: &mut LuaState,
    parent: u64,
    key: &str,
    child: u64,
) -> LuaResult<()> {
    let parent = frame_ref(state, parent)?;
    let child = frame_ref(state, child)?;
    if table_get(state, parent, key) == child {
        table_set(state, parent, key, Val::Nil);
    }
    Ok(())
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/methods_hierarchy.rs, GPL-3.0-only).

pub(super) fn reparent_widget(
    widgets: &mut WidgetRegistry,
    child_id: u64,
    new_parent_id: Option<u64>,
) {
    let old_parent_id = widgets.get(child_id).and_then(|frame| frame.parent_id);
    let same_parent = old_parent_id.is_some() && old_parent_id == new_parent_id;

    if !same_parent {
        detach_from_old_parent(widgets, child_id, old_parent_id);
    }

    let parent_props = read_parent_props(widgets, new_parent_id);
    update_child_parent_link(widgets, child_id, new_parent_id, same_parent, parent_props);
    if !same_parent {
        widgets.copy_window_movement_context(child_id, new_parent_id);
        recalculate_strata_level(widgets, child_id);
    }

    widgets.sync_property_subtree(child_id);

    if !same_parent {
        attach_to_new_parent(widgets, child_id, new_parent_id);
    }
}

pub(super) fn detach_from_old_parent(
    widgets: &mut WidgetRegistry,
    child_id: u64,
    old_parent_id: Option<u64>,
) {
    if let Some(old_pid) = old_parent_id
        && let Some(old_parent) = widgets.get_mut_visual(old_pid)
    {
        old_parent.children.retain(|&id| id != child_id);
        old_parent
            .children_keys
            .retain(|_, value| *value != child_id);
    }
    if let Some(child) = widgets.get_mut_visual(child_id) {
        child.parent_key = None;
    }
}

pub(super) fn read_parent_props(
    widgets: &WidgetRegistry,
    new_parent_id: Option<u64>,
) -> Option<(FrameStrata, i32, f32, f32)> {
    new_parent_id.and_then(|pid| {
        widgets.get(pid).map(|parent| {
            (
                parent.frame_strata,
                parent.frame_level,
                parent.effective_alpha,
                parent.effective_scale,
            )
        })
    })
}

pub(super) fn update_child_parent_link(
    widgets: &mut WidgetRegistry,
    child_id: u64,
    new_parent_id: Option<u64>,
    same_parent: bool,
    parent_props: Option<(FrameStrata, i32, f32, f32)>,
) {
    let Some(frame) = widgets.get_mut_visual(child_id) else {
        return;
    };
    frame.parent_id = new_parent_id;
    if same_parent {
        widgets.sync_root_membership(child_id, new_parent_id);
        return;
    }
    if let Some((parent_strata, parent_level, _, _)) = parent_props {
        if !frame.has_fixed_frame_strata {
            frame.frame_strata = parent_strata;
        }
        if !frame.has_fixed_frame_level {
            let offset = frame.frame_level_offset.unwrap_or(1);
            frame.frame_level = parent_level + offset;
        }
    }
    widgets.sync_root_membership(child_id, new_parent_id);
}

pub(super) fn attach_to_new_parent(
    widgets: &mut WidgetRegistry,
    child_id: u64,
    new_parent_id: Option<u64>,
) {
    if let Some(new_pid) = new_parent_id
        && let Some(new_parent) = widgets.get_mut_visual(new_pid)
    {
        new_parent.children.push(child_id);
    }
}

pub(crate) fn recalculate_strata_level_pub(widgets: &mut WidgetRegistry, root_id: u64) {
    recalculate_strata_level(widgets, root_id);
}

pub(super) fn recalculate_strata_level(widgets: &mut WidgetRegistry, root_id: u64) {
    let Some(root) = widgets.get(root_id) else {
        return;
    };
    let root_strata = root.frame_strata;
    let root_level = root.frame_level;
    let mut queue: Vec<(u64, FrameStrata, i32)> = root
        .children
        .iter()
        .map(|&id| (id, root_strata, root_level))
        .collect();

    while let Some((child_id, parent_strata, parent_level)) = queue.pop() {
        let Some(child) = widgets.get_mut_visual(child_id) else {
            continue;
        };
        if !child.has_fixed_frame_strata {
            child.frame_strata = parent_strata;
        }
        if !child.has_fixed_frame_level {
            let offset = child.frame_level_offset.unwrap_or(1);
            child.frame_level = parent_level + offset;
        }
        let child_strata = child.frame_strata;
        let child_level = child.frame_level;
        let children = child.children.clone();
        for &grandchild_id in &children {
            queue.push((grandchild_id, child_strata, child_level));
        }
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/methods_helpers.rs, GPL-3.0-only).

pub(super) fn set_all_points_anchors_pub(frame: &mut Frame, parent_id: u64) {
    frame.anchors.push(Anchor {
        point: AnchorPoint::TopLeft,
        relative_to: None,
        relative_to_id: Some(parent_id as usize),
        relative_point: AnchorPoint::TopLeft,
        x_offset: 0.0,
        y_offset: 0.0,
    });
    frame.anchors.push(Anchor {
        point: AnchorPoint::BottomRight,
        relative_to: None,
        relative_to_id: Some(parent_id as usize),
        relative_point: AnchorPoint::BottomRight,
        x_offset: 0.0,
        y_offset: 0.0,
    });
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/shared.rs, GPL-3.0-only).

pub(super) fn opt_string(state: &LuaState, index: i32) -> Option<String> {
    match stack_val(state, index) {
        Val::Str(_) => String::from_stack(state, index).ok(),
        _ => None,
    }
}

pub(super) fn frame_global_or_ref(state: &mut LuaState, id: u64) -> LuaResult<Val> {
    let frame_name = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|frame| frame.name.clone())
    };
    if let Some(name) = frame_name {
        let key_ref = state.gc.intern_string(name.as_bytes());
        let global = state
            .gc
            .tables
            .get(state.global)
            .map(|table| table.get_str(key_ref, &state.gc.string_arena))
            .unwrap_or(Val::Nil);
        if extract_frame_id(state, global) == Some(id) {
            return Ok(global);
        }
    }
    frame_ref(state, id)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/bounds.rs, GPL-3.0-only).

pub(super) fn get_bounds_rect(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?.widgets.is_rect_dirty(id) {
        borrow_state_mut(state)?.resolve_rect_if_dirty(id);
    }
    let (left, bottom, width, height) = read_bounds_rect(state, id)?;
    (left, bottom, width, height).into_stack(state)
}

pub(super) fn read_bounds_rect(state: &mut LuaState, id: u64) -> LuaResult<(f64, f64, f64, f64)> {
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .and_then(|frame| {
            frame
                .layout_rect
                .map(|rect| (rect, frame.effective_scale.max(1e-6)))
        })
        .map(|(rect, eff_scale)| {
            (
                (rect.x / eff_scale) as f64,
                ((sim.viewport.height - rect.y - rect.height) / eff_scale) as f64,
                (rect.width / eff_scale) as f64,
                (rect.height / eff_scale) as f64,
            )
        })
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    Ok(result)
}

pub(super) fn get_clamp_rect_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (left, right, top, bottom) = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.clamp_rect_insets)
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    for stored in [left, right, top, bottom] {
        state.push(Val::Num(f64::from(
            if borrow_state(state)?.widgets.retail_clamp {
                crate::widget::clamp_geometry::retail_inset_to_public(stored)
            } else {
                stored
            },
        )));
    }
    Ok(4)
}

pub(super) fn set_clamp_rect_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (insets, access_sample) = read_clamp_insets(state)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetClampRectInsets");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if sim.widgets.retail_clamp && access_sample != 0 {
        if let Some(frame) = sim.widgets.get(id)
            && frame.prevent_secret_values
        {
            return Err(clamp_method_error(
                state,
                frame,
                "SetClampRectInsets",
                "SetSecretValues",
                "Attempt to set secret values on an object that prevents secret values",
            ));
        }
        sim.widgets.notify_clamp_inset_secret_value(id);
    }
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let [left, right, top, bottom] = insets;
        frame.clamp_rect_insets = (left, right, top, bottom);
    }
    Ok(0)
}

pub(super) fn read_clamp_insets(state: &LuaState) -> LuaResult<([f32; 4], u8)> {
    let mut access = borrow_state(state)?
        .widgets
        .retail_clamp
        .then(|| borrow_state(state).map(|sim| sim.clamp_inset_access_input.begin()))
        .transpose()?;
    let mut insets = [0.0; 4];
    for (position, inset) in insets.iter_mut().enumerate() {
        // A denied or otherwise failed real read does not mark the host model.
        let v = clamp_dimension(state, position as i32 + 2)?;
        *inset = if access.is_some() {
            crate::widget::clamp_geometry::retail_inset_to_storage(v)
        } else {
            v
        };
        if let Some(access) = &mut access {
            access.accepted_dimension(position);
        }
    }
    let sample = access.map_or(0, |mut access| access.sample_then_restore());
    Ok((insets, sample))
}

pub(super) fn clamp_dimension(state: &LuaState, index: i32) -> LuaResult<f32> {
    if !borrow_state(state)?.widgets.retail_clamp {
        return Ok(f64::from_stack(state, index).unwrap_or(0.0) as f32);
    }
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, index))?;
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .and_then(|s| std::str::from_utf8(s.data()).ok()?.trim().parse().ok()),
        _ => None,
    };
    number.map(|n| n as f32).ok_or_else(|| {
        lychee_lua_vm::runtime_error("Usage: self:SetClampRectInsets(left, right, top, bottom)")
    })
}

pub(super) fn set_points_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = f64::from_stack(state, 2)?;
    let y = f64::from_stack(state, 3)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetPointsOffset");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        for anchor in &mut frame.anchors {
            anchor.x_offset = x as f32;
            anchor.y_offset = y as f32;
        }
    }
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}

pub(super) fn get_resize_bounds(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (min_width, min_height, max_width, max_height) = sim
        .widgets
        .get(id)
        .map(|frame| {
            let (min_width, min_height) = frame.resize_bounds_min;
            let (max_width, max_height) = frame
                .resize_bounds_max
                .map(|(w, h)| (Val::Num(w as f64), Val::Num(h as f64)))
                .unwrap_or((Val::Nil, Val::Nil));
            (min_width, min_height, max_width, max_height)
        })
        .unwrap_or((0.0_f32, 0.0_f32, Val::Nil, Val::Nil));
    drop(sim);
    state.push(Val::Num(min_width as f64));
    state.push(Val::Num(min_height as f64));
    state.push(max_width);
    state.push(max_height);
    Ok(4)
}

pub(super) fn set_min_resize(state: &mut LuaState) -> LuaResult<u32> {
    super::super::properties::guard(state)?;
    let id = frame_id_from_stack(state, 1)?;
    let min_width = read_optional_f32(state, 2);
    let min_height = read_optional_f32(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.resize_bounds_min = (min_width, min_height);
    }
    Ok(0)
}

pub(super) fn set_max_resize(state: &mut LuaState) -> LuaResult<u32> {
    super::super::properties::guard(state)?;
    let id = frame_id_from_stack(state, 1)?;
    let max_width = read_optional_max_f32(state, 2);
    let max_height = read_optional_max_f32(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.resize_bounds_max = max_width.zip(max_height);
    }
    Ok(0)
}

pub(super) fn set_resize_bounds(state: &mut LuaState) -> LuaResult<u32> {
    super::super::properties::guard(state)?;
    let id = frame_id_from_stack(state, 1)?;
    let min_width = read_optional_f32(state, 2);
    let min_height = read_optional_f32(state, 3);
    let max_width = read_optional_max_f32(state, 4);
    let max_height = read_optional_max_f32(state, 5);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.resize_bounds_min = (min_width, min_height);
        frame.resize_bounds_max = max_width.zip(max_height);
    }
    Ok(0)
}

pub(super) fn read_optional_f32(state: &mut LuaState, index: i32) -> f32 {
    match stack_val(state, index) {
        Val::Num(value) => value.max(0.0) as f32,
        _ => 0.0,
    }
}

pub(super) fn read_optional_max_f32(state: &mut LuaState, index: i32) -> Option<f32> {
    match stack_val(state, index) {
        Val::Num(value) => Some(value.max(0.0) as f32),
        _ => None,
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/drag_input.rs, GPL-3.0-only).

pub(super) fn abort_drag(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if sim.active_drag_frame == Some(id) {
        sim.active_drag_frame = None;
    }
    if sim.active_size_frame.is_some_and(|(frame, _)| frame == id) {
        sim.cancel_sizing();
    }
    Ok(0)
}

pub(super) fn intercept_start_drag(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let delegate_val = stack_val(state, 2);
    let delegate_id = extract_frame_id(state, delegate_val);
    let result = resolve_intercept(state, id, delegate_id)?;
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn resolve_intercept(
    state: &mut LuaState,
    id: u64,
    delegate_id: Option<u64>,
) -> LuaResult<bool> {
    let Some(delegate_id) = delegate_id else {
        return Ok(false);
    };
    let mut sim = borrow_state_mut(state)?;
    if sim.active_drag_frame != Some(id) {
        return Ok(false);
    }
    if sim.widgets.get(delegate_id).is_none() {
        return Ok(false);
    }
    sim.active_drag_frame = Some(delegate_id);
    Ok(true)
}

pub(super) fn is_dragging(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let is_dragging = sim.active_drag_frame == Some(id)
        || sim.active_size_frame.is_some_and(|(frame, _)| frame == id);
    drop(sim);
    state.push(Val::Bool(is_dragging));
    Ok(1)
}

frame_visual_set!(
    register_for_drag,
    |state| collect_string_varargs(state, 2),
    |frame, buttons| {
        frame.registered_drag_buttons.clear();
        frame.registered_drag_buttons.extend(buttons);
    }
);

pub(super) fn collect_string_varargs(state: &mut LuaState, start: i32) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = start;
    loop {
        let value = stack_val(state, index);
        if value == Val::Nil {
            break;
        }
        if let Some(s) = val_to_string(state, value) {
            out.push(s);
        }
        index += 1;
    }
    out
}

frame_writes! { get_mut_visual, |state| bool::from_stack(state, 2)?;
    set_movable => movable;
    set_resizable => resizable;
    set_user_placed => user_placed;
}

pub(super) fn start_moving(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StartMoving");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if sim.widgets.get(id).is_some_and(|frame| frame.movable) {
        if sim.widgets.retail_clamp {
            anchor_movement_to_coordinate_root(&mut sim, id);
        }
        if let Some(frame) = sim.widgets.get_mut_visual(id) {
            frame.is_moving = true;
        }
        sim.active_drag_frame = Some(id);
    }
    Ok(0)
}

pub(super) fn start_sizing(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StartSizing");
        return Ok(0);
    }
    let point = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let anchor = ResizeAnchor::from_wow_str(&point);
    let mut sim = borrow_state_mut(state)?;
    if sim.widgets.get(id).is_some_and(|f| f.resizable) {
        sim.cancel_sizing();
        let frame = sim.widgets.get_mut_visual(id).unwrap();
        frame.is_sizing = true;
        frame.sizing_point = anchor.into();
        sim.active_size_frame = Some((id, anchor));
    }
    Ok(0)
}

pub(super) fn stop_moving_or_sizing(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    finish_movement(state, id)?;
    Ok(0)
}

pub(crate) fn finish_movement(state: &mut LuaState, id: u64) -> LuaResult<()> {
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StopMovingOrSizing");
        let mut sim = borrow_state_mut(state)?;
        if sim.active_drag_frame == Some(id) {
            sim.cancel_moving();
        }
        if sim.active_size_frame.is_some_and(|(frame, _)| frame == id) {
            sim.cancel_sizing();
        }
        return Ok(());
    }
    let mut sim = borrow_state_mut(state)?;
    let sizing = sim.active_size_frame.is_some_and(|(frame, _)| frame == id);
    if sim.widgets.retail_clamp
        && (sim.active_drag_frame == Some(id) || sizing)
        && sim
            .widgets
            .get(id)
            .is_some_and(|frame| frame.is_moving || frame.is_sizing)
        && !sim.widgets.has_window_movement_context(Some(id))
    {
        anchor_movement_to_coordinate_root(&mut sim, id);
    }
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        if frame.is_moving || frame.is_sizing {
            frame.user_placed = true;
        }
        frame.is_moving = false;
        frame.is_sizing = false;
    }
    if sim.active_drag_frame == Some(id) {
        sim.active_drag_frame = None;
    }
    if sizing {
        sim.cancel_sizing();
    }
    Ok(())
}

impl From<ResizeAnchor> for AnchorPoint {
    fn from(value: ResizeAnchor) -> Self {
        match value {
            ResizeAnchor::TopLeft => Self::TopLeft,
            ResizeAnchor::Top => Self::Top,
            ResizeAnchor::TopRight => Self::TopRight,
            ResizeAnchor::Right => Self::Right,
            ResizeAnchor::BottomRight => Self::BottomRight,
            ResizeAnchor::Bottom => Self::Bottom,
            ResizeAnchor::BottomLeft => Self::BottomLeft,
            ResizeAnchor::Left => Self::Left,
        }
    }
}

pub(super) fn anchor_movement_to_coordinate_root(sim: &mut crate::lua_api::SimState, id: u64) {
    // Read layout without an eager script/rect notification. Retain its
    // position and size when replacing any opposing anchors with one point.
    let mut cache = crate::layout::LayoutCache::default();
    let layout = crate::layout::compute_frame_rect_cached(
        &sim.widgets,
        id,
        sim.viewport.width,
        sim.viewport.height,
        &mut cache,
    );
    reanchor_resolved_movement(sim, id, layout);
    // Also covers an accepted movement with no resolved geometry. This equal
    // request cannot repeat the suppression write on an already false frame.
    sim.widgets.request_anchor_propagation(id, false);
}

pub(super) fn reanchor_resolved_movement(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    layout: crate::layout::CachedFrameLayout,
) {
    if layout.rect_valid
        && layout.eff_scale.is_finite()
        && layout.eff_scale > 0.0
        && let Some(frame) = sim.widgets.get_mut_for_anchor_edit(id)
    {
        let scale = layout.eff_scale;
        frame.clear_all_points();
        frame.set_size(layout.rect.width / scale, layout.rect.height / scale);
        frame.set_point(
            AnchorPoint::TopLeft,
            Some(COORDINATE_ROOT),
            AnchorPoint::TopLeft,
            layout.rect.x / scale,
            -layout.rect.y / scale,
        );
        sim.widgets.resolve_named_anchor_targets_for_frame(id);
        sim.widgets.mark_anchor_rect_dirty(id);
    }
}

pub(super) fn set_clamped_to_screen(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let retail = borrow_state(state)?.widgets.retail_clamp;
    let clamped = clamp_enable_argument(state, retail)?;
    if retail {
        return set_retail_clamp_enabled(state, id, clamped);
    }
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetClampedToScreen");
        return Ok(0);
    }

    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.clamped_to_screen = clamped;
    }
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}

pub(super) fn set_retail_clamp_enabled(state: &LuaState, id: u64, clamped: bool) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get(id) else {
        return Ok(0);
    };
    if frame.effective_screen_clamp(true) == clamped {
        return Ok(0);
    }
    // Q4.5 identifies the Frame-carrier policy state as geometry propagation.
    // It is not suppression, enablement, combat, protection or forbidden state.
    if clamped && frame.anchor_propagation && frame.has_frame_carrier() {
        return Err(clamp_method_error(
            state,
            frame,
            "SetClampedToScreen",
            "ClampedToScreen",
            "Can't clamp restricted regions",
        ));
    }
    sim.widgets.set_screen_clamp_enabled(id, clamped);
    Ok(0)
}

pub(super) fn clamp_method_error(
    state: &LuaState,
    frame: &crate::widget::Frame,
    method: &str,
    action: &str,
    reason: &str,
) -> lychee_lua_vm::LuaError {
    let frame_type = frame.widget_type.as_str();
    let name = frame.name.as_deref().unwrap_or(frame_type);
    let origin = lychee_lua_vm::api::stack_taint_origin(state)
        .map(|source| format!("Lua Taint: {source}"))
        .unwrap_or_else(|| "No Lua Taint".to_owned());
    lychee_lua_vm::runtime_error(format!(
        "{name}:{method}(): Action[{action}] failed because[{reason}]: attempted from: {frame_type}:{method}.\n{origin}",
    ))
}

pub(super) fn clamp_enable_argument(state: &LuaState, retail: bool) -> LuaResult<bool> {
    let value = if retail {
        lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?
    } else {
        stack_val(state, 2)
    };
    if retail && value.is_nil() {
        return Err(lychee_lua_vm::runtime_error(
            "Usage: self:SetClampedToScreen(clampedToScreen)",
        ));
    }
    Ok(!matches!(value, Val::Nil | Val::Bool(false)))
}

pub(super) fn is_clamped_to_screen(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let retail = borrow_state(state)?.widgets.retail_clamp;
    let clamped = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.effective_screen_clamp(retail))
        .unwrap_or(false);
    state.push(Val::Bool(clamped));
    Ok(1)
}
