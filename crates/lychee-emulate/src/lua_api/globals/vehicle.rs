// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/vehicle_possession.rs, GPL-3.0-only).
use super::*;
#[derive(Default)]
pub struct Vehicle {
    pub in_vehicle: bool,
    pub has_vehicle_ui: bool,
    pub controlling_vehicle: bool,
    pub on_taxi: bool,
    pub vehicle_skin: Option<String>,
    pub taxi_early_landing_requested: bool,
    pub possession_spell_id: Option<u32>,
    pub possess_slots: [Option<PossessActionSlot>; 2],
}
const POSSESS_SLOT_TWO_ICON_FILE_ID: u32 = 136190;
#[derive(Clone)]
pub struct PossessActionSlot {
    pub texture: String,
    pub spell_id: u32,
    pub enabled: bool,
}
fn get_possess_info(state: &mut LuaState) -> LuaResult<u32> {
    let selector = i32::from_stack(state, 1)?;
    let index = match selector {
        1 => 0,
        2 => 1,
        _ => return Ok(0),
    };
    if index == 0 && borrow_state(state)?.profile.source_family == crate::SourceFamily::Mainline {
        return push_retail_possession(state);
    }
    let possess_slot = borrow_state(state)?.gameplay.vehicle.possess_slots[index].clone();
    push_possess_info(state, selector, possess_slot)
}

fn push_retail_possession(state: &mut LuaState) -> LuaResult<u32> {
    let (spell_id, texture) = {
        let sim = borrow_state(state)?;
        let Some(id) = sim
            .gameplay
            .vehicle
            .possession_spell_id
            .filter(|id| *id != 0)
        else {
            drop(sim);
            return push_first_possess_slot(state, None);
        };
        let texture = sim.gameplay.vehicle.possess_slots[0]
            .as_ref()
            .filter(|slot| slot.spell_id == id)
            .map(|slot| slot.texture.clone());
        (id, texture)
    };
    let icon = match texture {
        Some(path) => create_string(state, &path),
        None => match borrow_state(state)?.data_provider.spell_icon(spell_id) {
            DataLookup::Found { value, .. } => Val::Num(value.into()),
            _ => Val::Nil,
        },
    };
    state.push(icon);
    state.push(Val::Num(f64::from(spell_id)));
    state.push(Val::Bool(true));
    Ok(3)
}

fn push_possess_info(
    state: &mut LuaState,
    selector: i32,
    slot: Option<PossessActionSlot>,
) -> LuaResult<u32> {
    match selector {
        1 => push_first_possess_slot(state, slot.as_ref()),
        2 => push_second_possess_slot(state, slot.as_ref()),
        _ => Ok(0),
    }
}

fn push_first_possess_slot(
    state: &mut LuaState,
    slot: Option<&PossessActionSlot>,
) -> LuaResult<u32> {
    if let Some(slot) = slot {
        let texture = create_string(state, &slot.texture);
        state.push(texture);
        state.push(Val::Num(slot.spell_id as f64));
    } else {
        state.push(Val::Nil);
        state.push(Val::Nil);
    }
    state.push(Val::Bool(true));
    Ok(3)
}

fn push_second_possess_slot(
    state: &mut LuaState,
    slot: Option<&PossessActionSlot>,
) -> LuaResult<u32> {
    state.push(Val::Num(POSSESS_SLOT_TWO_ICON_FILE_ID as f64));
    state.push(slot.map_or(Val::Nil, |slot| Val::Num(slot.spell_id as f64)));
    state.push(Val::Bool(slot.is_some_and(|slot| slot.enabled)));
    Ok(3)
}

fn unit_arg_is_player(state: &mut LuaState, index: i32) -> bool {
    val_to_string(state, stack_val(state, index)).as_deref() == Some("player")
}

fn push_player_flag<F>(state: &mut LuaState, read: F) -> LuaResult<u32>
where
    F: FnOnce(&crate::lua_api::SimState) -> bool,
{
    let value = if unit_arg_is_player(state, 1) {
        read(&*borrow_state(state)?)
    } else {
        false
    };
    state.push(Val::Bool(value));
    Ok(1)
}

fn unit_has_vehicle_ui(state: &mut LuaState) -> LuaResult<u32> {
    push_player_flag(state, |sim| sim.gameplay.vehicle.has_vehicle_ui)
}

fn unit_in_vehicle(state: &mut LuaState) -> LuaResult<u32> {
    push_player_flag(state, |sim| sim.gameplay.vehicle.in_vehicle)
}

fn unit_has_vehicle_player_frame_ui(state: &mut LuaState) -> LuaResult<u32> {
    push_player_flag(state, |sim| sim.gameplay.vehicle.has_vehicle_ui)
}

fn unit_controlling_vehicle(state: &mut LuaState) -> LuaResult<u32> {
    push_player_flag(state, |sim| sim.gameplay.vehicle.controlling_vehicle)
}

fn unit_on_taxi(state: &mut LuaState) -> LuaResult<u32> {
    push_player_flag(state, |sim| sim.gameplay.vehicle.on_taxi)
}

fn unit_vehicle_skin(state: &mut LuaState) -> LuaResult<u32> {
    let skin = if unit_arg_is_player(state, 1) {
        borrow_state(state)?
            .gameplay
            .vehicle
            .vehicle_skin
            .clone()
            .unwrap_or_default()
    } else {
        String::new()
    };
    let value = create_string(state, &skin);
    state.push(value);
    Ok(1)
}

fn can_exit_vehicle(state: &mut LuaState) -> LuaResult<u32> {
    let can_exit = {
        let sim = borrow_state(state)?;
        sim.gameplay.vehicle.has_vehicle_ui || sim.gameplay.vehicle.on_taxi
    };
    state.push(Val::Bool(can_exit));
    Ok(1)
}

fn vehicle_exit(state: &mut LuaState) -> LuaResult<u32> {
    let was_in_vehicle = {
        let mut sim = borrow_state_mut(state)?;
        let was = sim.gameplay.vehicle.in_vehicle || sim.gameplay.vehicle.has_vehicle_ui;
        sim.gameplay.vehicle.in_vehicle = false;
        sim.gameplay.vehicle.controlling_vehicle = false;
        sim.gameplay.vehicle.has_vehicle_ui = false;

        was
    };
    if was_in_vehicle {
        let player = create_string(state, "player");
        crate::lua_api::frame::event(state, "UNIT_EXITED_VEHICLE", &[player])?;
    }
    Ok(0)
}

fn taxi_request_early_landing(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .vehicle
        .taxi_early_landing_requested = true;
    Ok(0)
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    LuaApiMut::register_function(lua, "GetPossessInfo", get_possess_info)?;
    LuaApiMut::register_function(lua, "UnitInVehicle", unit_in_vehicle)?;
    LuaApiMut::register_function(lua, "UnitHasVehicleUI", unit_has_vehicle_ui)?;
    LuaApiMut::register_function(
        lua,
        "UnitHasVehiclePlayerFrameUI",
        unit_has_vehicle_player_frame_ui,
    )?;
    LuaApiMut::register_function(lua, "UnitControllingVehicle", unit_controlling_vehicle)?;
    LuaApiMut::register_function(lua, "UnitOnTaxi", unit_on_taxi)?;
    LuaApiMut::register_function(lua, "UnitVehicleSkin", unit_vehicle_skin)?;
    LuaApiMut::register_function(lua, "CanExitVehicle", can_exit_vehicle)?;
    LuaApiMut::register_function(lua, "VehicleExit", vehicle_exit)?;
    LuaApiMut::register_function(lua, "TaxiRequestEarlyLanding", taxi_request_early_landing)?;
    Ok(())
}
