// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/pet_bar.rs, GPL-3.0-only).
use super::*;
#[derive(Default, Clone)]
pub struct PetActionSlot {
    pub has_action: bool,
    pub name: Option<String>,
    pub texture: Option<String>,
    pub is_token: bool,
    pub is_active: bool,
    /// Host-supplied classification for the attack flash consumer.
    pub is_attack: bool,
    pub auto_cast_allowed: bool,
    pub auto_cast_enabled: bool,
    pub spell_id: Option<u32>,
    pub passive: bool,
    pub cooldown: Option<(f64, f64)>,
    /// Supplied native packed word (WM56): low 24 bits are the action ID,
    /// `(word >> 24) & 63` the category. Zero when unsupplied; native packet
    /// values are UNKNOWN.
    pub packed_action: u32,
}
#[derive(Default)]
pub struct PetBar {
    pub slots: [PetActionSlot; 10],
    pub icon: Option<String>,
}
fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    }
}

fn slot_index_to_zero_based(index: i32) -> Option<usize> {
    usize::try_from(index.checked_sub(1)?).ok()
}

fn push_optional_string(state: &mut LuaState, value: Option<&str>) {
    match value {
        Some(s) => {
            let v = create_string(state, s);
            state.push(v);
        }
        None => state.push(Val::Nil),
    }
}

fn push_wrath_flag(state: &mut LuaState, value: bool) {
    state.push(if value { Val::Num(1.0) } else { Val::Nil });
}

fn push_wrath_pet_action_info(state: &mut LuaState, slot: &PetActionSlot) -> u32 {
    push_optional_string(state, slot.name.as_deref());
    push_optional_string(state, if slot.is_token { None } else { Some("") });
    push_optional_string(state, slot.texture.as_deref());
    push_wrath_flag(state, slot.is_token);
    push_wrath_flag(state, slot.is_token && slot.is_active);
    push_wrath_flag(state, !slot.is_token && slot.auto_cast_allowed);
    push_wrath_flag(state, !slot.is_token && slot.auto_cast_enabled);
    7
}

fn push_pet_action_info(state: &mut LuaState, slot: &PetActionSlot) -> u32 {
    if borrow_state(state).is_ok_and(|s| s.profile.source_family == crate::SourceFamily::WrathTitan)
    {
        return push_wrath_pet_action_info(state, slot);
    }
    if borrow_state(state).is_ok_and(|s| s.profile.source_family == crate::SourceFamily::Forever)
        && slot.is_token
        && slot.spell_id.is_none()
        && matches!(
            slot.name.as_deref(),
            Some("PET_ACTION_FOLLOW" | "PET_ACTION_WAIT")
        )
    {
        return push_forever_pet_command_info(state, slot);
    }
    push_optional_string(state, slot.name.as_deref());
    push_optional_string(state, slot.texture.as_deref());
    state.push(Val::Bool(slot.is_token));
    state.push(Val::Bool(slot.is_active));
    state.push(Val::Bool(slot.auto_cast_allowed));
    state.push(Val::Bool(slot.auto_cast_enabled));
    match slot.spell_id {
        Some(id) => state.push(Val::Num(id as f64)),
        None => state.push(Val::Nil),
    }
    state.push(Val::Bool(false));
    state.push(Val::Bool(slot.passive));
    9
}

fn push_forever_pet_command_info(state: &mut LuaState, slot: &PetActionSlot) -> u32 {
    push_optional_string(state, slot.name.as_deref());
    push_optional_string(state, slot.texture.as_deref());
    state.push(Val::Num(1.0)); // The documented token is truthy, but is not a boolean.
    state.push(Val::Bool(slot.is_active));
    state.push(Val::Bool(false)); // autocast allowed
    state.push(Val::Bool(false)); // autocast enabled
    state.push(Val::Nil); // no spell ID
    state.push(Val::Bool(false)); // checks range
    state.push(Val::Bool(false)); // in range
    9
}

fn push_empty_pet_action_info(state: &mut LuaState) -> u32 {
    if borrow_state(state).is_ok_and(|s| s.profile.source_family == crate::SourceFamily::WrathTitan)
    {
        for _ in 0..7 {
            state.push(Val::Nil);
        }
        return 7;
    }
    state.push(Val::Nil);
    state.push(Val::Nil);
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Nil);
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    9
}

fn get_num_pet_actions(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.pet_bar.slots.len() as f64;
    state.push(Val::Num(count));
    Ok(1)
}

fn pet_action_info_index(state: &LuaState) -> LuaResult<Option<i32>> {
    if !borrow_state(state)
        .is_ok_and(|s| s.profile.source_family == crate::SourceFamily::WrathTitan)
    {
        return Ok(stack_i32(state, 1));
    }
    let value = stack_val(state, 1);
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => val_to_string(state, value).and_then(|s| s.trim().parse::<f64>().ok()),
        _ => None,
    }
    .ok_or_else(|| lychee_lua_vm::runtime_error("Usage: GetPetActionInfo(index)"))?;
    Ok(Some(number as i32))
}

fn get_pet_action_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = pet_action_info_index(state)? else {
        return Ok(push_empty_pet_action_info(state));
    };
    let Some(zero_based) = slot_index_to_zero_based(index) else {
        return Ok(push_empty_pet_action_info(state));
    };
    let slot = read_pet_slot(state, zero_based)?;
    let Some(slot) = slot else {
        return Ok(push_empty_pet_action_info(state));
    };
    if !slot.has_action {
        return Ok(push_empty_pet_action_info(state));
    }
    Ok(push_pet_action_info(state, &slot))
}

fn read_pet_slot(state: &LuaState, index: usize) -> LuaResult<Option<PetActionSlot>> {
    Ok(borrow_state(state)?
        .gameplay
        .pet_bar
        .slots
        .get(index)
        .cloned())
}

fn get_pet_action_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(0);
    let cooldown = slot_index_to_zero_based(index)
        .and_then(|zero_based| {
            borrow_state(state)
                .ok()?
                .gameplay
                .pet_bar
                .slots
                .get(zero_based)
                .cloned()
        })
        .and_then(|slot| slot.cooldown);
    let (start, duration) = cooldown.map(|cd| (cd.0, cd.1)).unwrap_or((0.0, 0.0));
    state.push(Val::Num(start));
    state.push(Val::Num(duration));
    state.push(Val::Num(1.0));
    Ok(3)
}

fn get_pet_action_slot_usable(state: &mut LuaState) -> LuaResult<u32> {
    let usable = stack_i32(state, 1)
        .and_then(slot_index_to_zero_based)
        .and_then(|index| {
            borrow_state(state).ok().and_then(|sim| {
                sim.gameplay
                    .pet_bar
                    .slots
                    .get(index)
                    .map(|slot| slot.has_action)
            })
        })
        .unwrap_or(false);
    state.push(Val::Bool(usable));
    Ok(1)
}

fn mutate_slot_and_fire<F>(state: &mut LuaState, mutate: F) -> LuaResult<u32>
where
    F: FnOnce(&mut PetActionSlot) -> bool,
{
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let Some(zero_based) = slot_index_to_zero_based(index) else {
        return Ok(0);
    };
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let Some(slot) = sim.gameplay.pet_bar.slots.get_mut(zero_based) else {
            return Ok(0);
        };
        mutate(slot)
    };
    if changed {
        crate::lua_api::frame::event(state, "PET_BAR_UPDATE", &[])?;
    }
    Ok(0)
}

fn cast_pet_action(state: &mut LuaState) -> LuaResult<u32> {
    mutate_slot_and_fire(state, |slot| {
        if !slot.has_action || slot.passive {
            return false;
        }
        slot.is_active = !slot.is_active;
        true
    })
}

fn toggle_pet_autocast(state: &mut LuaState) -> LuaResult<u32> {
    mutate_slot_and_fire(state, |slot| {
        if !slot.has_action || !slot.auto_cast_allowed {
            return false;
        }
        slot.auto_cast_enabled = !slot.auto_cast_enabled;
        true
    })
}

fn cancel_pet_possess(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        for slot in sim.gameplay.pet_bar.slots.iter_mut() {
            slot.is_active = false;
        }
    }
    crate::lua_api::frame::event(state, "PET_BAR_UPDATE", &[])?;
    Ok(0)
}

fn pet_has_action_bar(state: &mut LuaState) -> LuaResult<u32> {
    let sim = borrow_state(state)?;
    // VERIFIED R88h191 (Retail 70688): without a first pet identity,
    // both action-bar and spellbook queries return false even with cached slots.
    let has_pet = sim.profile.source_family != crate::SourceFamily::Mainline
        || sim.gameplay.pet_bar.icon.is_some();
    let any = has_pet
        && sim
            .gameplay
            .pet_bar
            .slots
            .iter()
            .any(|slot| slot.has_action);
    drop(sim);
    state.push(Val::Bool(any));
    Ok(1)
}

fn get_pet_icon(state: &mut LuaState) -> LuaResult<u32> {
    let icon = borrow_state(state)?.gameplay.pet_bar.icon.clone();
    push_optional_string(state, icon.as_deref());
    Ok(1)
}

fn has_pet_ui(state: &mut LuaState) -> LuaResult<u32> {
    let (has_pet_ui, can_gain_xp) = {
        let sim = borrow_state(state)?;
        let has_pet_ui = sim
            .gameplay
            .pet_bar
            .slots
            .iter()
            .any(|slot| slot.has_action);
        (has_pet_ui, has_pet_ui && sim.gameplay.pet_stats.xp_max > 0)
    };
    state.push(Val::Bool(has_pet_ui));
    state.push(Val::Bool(can_gain_xp));
    Ok(2)
}

fn is_pet_attack_action(state: &mut LuaState) -> LuaResult<u32> {
    let slot = stack_i32(state, 1).and_then(slot_index_to_zero_based);
    let attack = {
        let sim = borrow_state(state)?;
        slot.and_then(|i| sim.gameplay.pet_bar.slots.get(i))
            .is_some_and(|a| a.has_action && a.is_attack)
    };
    state.push(Val::Bool(attack));
    Ok(1)
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    LuaApiMut::register_function(lua, "GetNumPetActions", get_num_pet_actions)?;
    LuaApiMut::register_function(lua, "GetPetActionInfo", get_pet_action_info)?;
    LuaApiMut::register_function(lua, "GetPetActionCooldown", get_pet_action_cooldown)?;
    LuaApiMut::register_function(lua, "GetPetActionSlotUsable", get_pet_action_slot_usable)?;
    LuaApiMut::register_function(lua, "CastPetAction", cast_pet_action)?;
    LuaApiMut::register_function(lua, "TogglePetAutocast", toggle_pet_autocast)?;
    LuaApiMut::register_function(lua, "CancelPetPossess", cancel_pet_possess)?;
    LuaApiMut::register_function(lua, "PetHasActionBar", pet_has_action_bar)?;
    LuaApiMut::register_function(lua, "GetPetIcon", get_pet_icon)?;
    LuaApiMut::register_function(lua, "HasPetUI", has_pet_ui)?;
    if borrow_state(lua.state_mut())?.profile.source_family == crate::SourceFamily::Mainline {
        LuaApiMut::register_function(lua, "IsPetAttackAction", is_pet_attack_action)?;
    }
    Ok(())
}
