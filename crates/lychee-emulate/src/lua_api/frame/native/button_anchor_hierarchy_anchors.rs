// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/anchors.rs, GPL-3.0-only).
use super::*;
use crate::widget::clamp_geometry::COORDINATE_ROOT;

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
        Some(target_id) => {
            super::button_anchor_hierarchy_shared::frame_global_or_ref(state, target_id)?
        }
        None => Val::Nil,
    };
    state.push(point_val);
    state.push(target_val);
    state.push(Val::Num(anchor.x_offset as f64));
    state.push(Val::Num(anchor.y_offset as f64));
    Ok(4)
}

pub(super) fn get_start_point(state: &mut LuaState) -> LuaResult<u32> {
    get_line_endpoint(state, true)
}

pub(super) fn get_end_point(state: &mut LuaState) -> LuaResult<u32> {
    get_line_endpoint(state, false)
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

pub(super) fn get_num_points(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_geometry_readable(state, id)?;
    let count = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).map(|f| f.anchors.len()).unwrap_or(0) as i32
    };
    count.into_stack(state)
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
            let rel_val =
                super::button_anchor_hierarchy_shared::frame_global_or_ref(state, rid as u64)?;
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

fn set_line_endpoint(state: &mut LuaState, is_start: bool) -> LuaResult<u32> {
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
pub(super) fn set_start_point(state: &mut LuaState) -> LuaResult<u32> {
    set_line_endpoint(state, true)
}
pub(super) fn set_end_point(state: &mut LuaState) -> LuaResult<u32> {
    set_line_endpoint(state, false)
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
