// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (map_frames and frame_substates, GPL-3.0-only).
use super::*;
pub(super) fn clear_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.units.clear();
    unit_state.unit_colors.clear();
    unit_state.mouse_over_units.clear();
    unit_state.is_finalized = false;
    Ok(0)
}

pub(super) fn add_unit(state: &mut LuaState) -> LuaResult<u32> {
    use crate::c_api::map::overlays::UnitPositionUnit;

    let id = frame_id_from_stack(state, 1)?;
    let Some(unit) = stack_string(state, 2) else {
        return Ok(0);
    };
    let asset = val_to_string(state, stack_val(state, 3));
    let width = stack_num(state, 4);
    let height = stack_num(state, 5);
    let color = stack_color(state, 6);
    let sublevel = stack_i32(state, 10);
    let show_facing = stack_bool(state, 11);

    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.units.push(UnitPositionUnit {
        unit,
        asset,
        width,
        height,
        color,
        sublevel,
        show_facing,
    });
    unit_state.is_finalized = false;
    Ok(0)
}

pub(super) fn finalize_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).is_finalized = true;
    Ok(0)
}

pub(super) fn set_unit_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(unit) = stack_string(state, 2) else {
        return Ok(0);
    };
    let Some(color) = stack_color(state, 3) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.unit_colors.insert(unit.clone(), color);
    for pin in &mut unit_state.units {
        if pin.unit == unit {
            pin.color = Some(color);
        }
    }
    Ok(0)
}

pub(super) fn get_mouse_over_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let units = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .unit_position_frames
            .get(&id)
            .map(|unit_state| unit_state.mouse_over_units.clone())
            .unwrap_or_default()
    };
    let count = units.len() as u32;
    for unit in units {
        let unit = crate::lua_api::methods::create_string(state, &unit);
        state.push(unit);
    }
    Ok(count)
}

pub(super) fn get_player_ping_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .unit_position_frames
            .get(&id)
            .map(|unit_state| unit_state.player_ping_scale)
            .unwrap_or(1.0)
    };
    state.push(Val::Num(scale));
    Ok(1)
}

pub(super) fn set_player_ping_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(texture_type) = stack_i32(state, 2) else {
        return Ok(0);
    };
    let asset = val_to_string(state, stack_val(state, 3));
    let width = stack_num(state, 4).unwrap_or(0.0);
    let height = stack_num(state, 5).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id)
        .player_ping_textures
        .insert(
            texture_type,
            crate::c_api::map::overlays::UnitPositionPlayerPingTexture {
                asset,
                width,
                height,
            },
        );
    Ok(0)
}

pub(super) fn set_player_ping_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = stack_num(state, 2).unwrap_or(1.0);
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).player_ping_scale = scale;
    Ok(0)
}

pub(super) fn start_player_ping(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let duration = stack_num(state, 2).unwrap_or(0.0);
    let fade_duration = stack_num(state, 3).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.player_ping_active = true;
    unit_state.player_ping_duration = Some(duration);
    unit_state.player_ping_fade_duration = Some(fade_duration);
    Ok(0)
}

pub(super) fn stop_player_ping(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).player_ping_active = false;
    Ok(0)
}

fn unit_position_state_mut(
    sim: &mut crate::SimState,
    id: u64,
) -> &mut crate::c_api::map::overlays::UnitPositionFrameState {
    sim.gameplay
        .unit_position_frames
        .entry(id)
        .or_insert_with(|| crate::c_api::map::overlays::UnitPositionFrameState {
            ui_map_id: None,
            units: Vec::new(),
            unit_colors: std::collections::HashMap::new(),
            mouse_over_units: Vec::new(),
            player_ping_scale: 1.0,
            player_ping_textures: std::collections::HashMap::new(),
            player_ping_active: false,
            player_ping_duration: None,
            player_ping_fade_duration: None,
            is_finalized: false,
        })
}

fn stack_string(state: &LuaState, index: i32) -> Option<String> {
    val_to_string(state, stack_val(state, index))
}

fn stack_num(state: &LuaState, index: i32) -> Option<f64> {
    match stack_val(state, index) {
        Val::Num(value) => Some(value),
        _ => None,
    }
}

fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    stack_num(state, index).map(|value| value as i32)
}

fn stack_bool(state: &LuaState, index: i32) -> Option<bool> {
    match stack_val(state, index) {
        Val::Bool(value) => Some(value),
        _ => None,
    }
}

fn stack_color(state: &LuaState, start_index: i32) -> Option<(f64, f64, f64, f64)> {
    Some((
        stack_num(state, start_index)?,
        stack_num(state, start_index + 1)?,
        stack_num(state, start_index + 2)?,
        stack_num(state, start_index + 3)?,
    ))
}

pub(super) fn set_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = i32::from_stack(s, 2)?;
    unit_position_state_mut(&mut *borrow_state_mut(s)?, id).ui_map_id = Some(map);
    Ok(0)
}
pub(super) fn get_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = borrow_state(s)?
        .gameplay
        .unit_position_frames
        .get(&id)
        .and_then(|r| r.ui_map_id)
        .unwrap_or(0);
    map.into_stack(s)
}
