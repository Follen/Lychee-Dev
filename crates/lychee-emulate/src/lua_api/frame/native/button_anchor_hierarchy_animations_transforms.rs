// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/transforms.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::animation::AnimState;

pub(super) fn read_animation<R>(
    state: &LuaState,
    select: impl FnOnce(&AnimState) -> R,
) -> LuaResult<R> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let animation = sim
        .anim_frame_to_anim
        .get(&frame_id)
        .and_then(|(group_id, index)| sim.animation_groups.get(group_id)?.animations.get(*index))
        .ok_or_else(|| runtime_error("expected an animation"))?;
    Ok(select(animation))
}

pub(super) fn set_pair(
    state: &mut LuaState,
    select: impl FnOnce(&mut AnimState) -> &mut [f64; 2],
) -> LuaResult<u32> {
    let pair = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| *select(animation) = pair,
    )?;
    Ok(0)
}

pub(super) fn push_pair(
    state: &mut LuaState,
    select: impl FnOnce(&AnimState) -> [f64; 2],
) -> LuaResult<u32> {
    let pair = read_animation(state, select)?;
    for value in pair {
        state.push(Val::Num(value));
    }
    Ok(2)
}

pub(super) fn set_offset(state: &mut LuaState) -> LuaResult<u32> {
    set_pair(state, |animation| &mut animation.translation_offset)
}

pub(super) fn get_offset(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.translation_offset)
}

pub(super) fn set_scale(state: &mut LuaState) -> LuaResult<u32> {
    set_scale_to(state)
}

pub(super) fn get_scale(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale)
}

pub(super) fn set_scale_from(state: &mut LuaState) -> LuaResult<u32> {
    set_pair(state, |animation| &mut animation.scale_from)
}

pub(super) fn get_scale_from(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale_from)
}

pub(super) fn set_scale_to(state: &mut LuaState) -> LuaResult<u32> {
    let to = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| {
            animation.scale_to = to;
            animation.scale = to;
        },
    )?;
    Ok(0)
}

pub(super) fn get_scale_to(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale_to)
}

pub(super) fn set_degrees(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = f64::from_stack(state, 2)?;
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| animation.rotation_degrees = degrees,
    )?;
    Ok(0)
}

pub(super) fn set_radians(state: &mut LuaState) -> LuaResult<u32> {
    let radians = f64::from_stack(state, 2)?;
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| animation.rotation_degrees = radians.to_degrees(),
    )?;
    Ok(0)
}

pub(super) fn get_degrees(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = read_animation(state, |animation| animation.rotation_degrees)?;
    state.push(Val::Num(degrees));
    Ok(1)
}

pub(super) fn get_radians(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = read_animation(state, |animation| animation.rotation_degrees)?;
    state.push(Val::Num(degrees.to_radians()));
    Ok(1)
}

pub(super) fn set_origin(state: &mut LuaState) -> LuaResult<u32> {
    let point = String::from_stack(state, 2)?;
    let offset = [f64::from_stack(state, 3)?, f64::from_stack(state, 4)?];
    super::button_anchor_hierarchy_animations_fields::with_animation_state_mut(
        state,
        |animation| {
            animation.origin_point = point;
            animation.origin_offset = offset;
        },
    )?;
    Ok(0)
}

pub(super) fn get_origin(state: &mut LuaState) -> LuaResult<u32> {
    let (point, [x, y]) = read_animation(state, |animation| {
        (animation.origin_point.clone(), animation.origin_offset)
    })?;
    let point = create_string(state, &point);
    state.push(point);
    state.push(Val::Num(x));
    state.push(Val::Num(y));
    Ok(3)
}
