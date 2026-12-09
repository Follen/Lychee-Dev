// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/bounds.rs, GPL-3.0-only).
use super::*;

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
            return Err(super::misc_drag_input::clamp_method_error(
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
