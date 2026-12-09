// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/path.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::animation::AnimState;
use crate::lua_api::animation::AnimationType;
use crate::lua_api::animation::ControlPointState;

pub(super) fn find_path(sim: &crate::lua_api::SimState, frame_id: u64) -> LuaResult<&AnimState> {
    let (group_id, index) = sim
        .anim_frame_to_anim
        .get(&frame_id)
        .ok_or_else(|| runtime_error("expected a Path animation"))?;
    let animation = sim
        .animation_groups
        .get(group_id)
        .and_then(|group| group.animations.get(*index))
        .filter(|animation| animation.anim_type == AnimationType::Path)
        .ok_or_else(|| runtime_error("expected a Path animation"))?;
    Ok(animation)
}

pub(super) fn mutate_path(
    state: &LuaState,
    frame_id: u64,
    update: impl FnOnce(&mut AnimState) -> LuaResult<()>,
) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    find_path(&sim, frame_id)?;
    let (group_id, index) = sim.anim_frame_to_anim[&frame_id];
    let group = sim
        .animation_groups
        .get_mut(&group_id)
        .ok_or_else(|| runtime_error("Path group not found"))?;
    update(&mut group.animations[index])
}

pub(super) fn get_control_points(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let ids: Vec<_> = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?
            .ordered_control_points()
            .iter()
            .map(|point| point.frame_id)
            .collect()
    };
    let count = ids.len() as u32;
    for id in ids {
        let frame = frame_ref(state, id)?;
        state.push(frame);
    }
    Ok(count)
}

pub(super) fn get_max_control_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let order = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?
            .control_points
            .iter()
            .map(|point| point.order)
            .max()
            .unwrap_or(0)
    };
    state.push(Val::Num(order as f64));
    Ok(1)
}

pub(super) fn set_curve_type(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let curve = String::from_stack(state, 2)?;
    if !matches!(curve.as_str(), "NONE" | "SMOOTH") {
        return Err(runtime_error("Path curve must be NONE or SMOOTH"));
    }
    mutate_path(state, frame_id, |animation| {
        animation.curve = curve;
        Ok(())
    })?;
    Ok(0)
}

pub(super) fn get_curve_type(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let curve = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?.curve.clone()
    };
    let value = create_string(state, &curve);
    state.push(value);
    Ok(1)
}

pub(super) fn read_point(state: &LuaState, frame_id: u64) -> LuaResult<ControlPointState> {
    let sim = borrow_state(state)?;
    let parent_id = sim
        .widgets
        .get(frame_id)
        .and_then(|frame| frame.parent_id)
        .ok_or_else(|| runtime_error("ControlPoint parent not found"))?;
    find_path(&sim, parent_id)?
        .control_points
        .iter()
        .find(|point| point.frame_id == frame_id)
        .cloned()
        .ok_or_else(|| runtime_error("ControlPoint not found"))
}

pub(super) fn mutate_point(
    state: &LuaState,
    frame_id: u64,
    update: impl FnOnce(&mut ControlPointState),
) -> LuaResult<()> {
    let parent_id = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(frame_id)
            .and_then(|frame| frame.parent_id)
            .ok_or_else(|| runtime_error("ControlPoint parent not found"))?
    };
    mutate_path(state, parent_id, |animation| {
        let point = animation
            .control_points
            .iter_mut()
            .find(|point| point.frame_id == frame_id)
            .ok_or_else(|| runtime_error("ControlPoint not found"))?;
        update(point);
        Ok(())
    })
}

pub(super) fn set_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let order = u32::from_stack(state, 2)?;
    mutate_point(state, frame_id, |point| point.order = order)?;
    Ok(0)
}

pub(super) fn get_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let point = read_point(state, frame_id)?;
    state.push(Val::Num(point.order as f64));
    Ok(1)
}

pub(super) fn set_point_offset(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let offset = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    mutate_point(state, frame_id, |point| point.offset = offset)?;
    Ok(0)
}

pub(super) fn get_point_offset(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let point = read_point(state, frame_id)?;
    for value in point.offset {
        state.push(Val::Num(value));
    }
    Ok(2)
}
