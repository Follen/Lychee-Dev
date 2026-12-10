// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/pet_stats.rs, GPL-3.0-only).
use super::*;
#[derive(Default, Clone)]
pub struct PetStats {
    pub xp: u32,
    pub xp_max: u32,
    pub happiness: i32,
    pub loyalty_rate: f64,
    pub damage_percent: f64,
    pub loyalty_label: String,
    pub time_in_combat: f64,
    pub spell_bonus_damage: Option<f64>,
    pub melee_haste_pct: Option<f64>,
    pub combat_stats: PetCombatStats,
}
#[derive(Default, Clone, Copy)]
pub struct PetCombatStats {
    pub melee_crit: f64,
    pub spell_crit: f64,
    pub dodge: f64,
    pub melee_hit: f64,
    pub spell_hit: f64,
}
fn get_pet_experience(state: &mut LuaState) -> LuaResult<u32> {
    let pet = borrow_state(state)?.gameplay.pet_stats.clone();
    state.push(Val::Num(pet.xp as f64));
    state.push(Val::Num(pet.xp_max as f64));
    Ok(2)
}

fn get_pet_happiness(state: &mut LuaState) -> LuaResult<u32> {
    let pet = borrow_state(state)?.gameplay.pet_stats.clone();
    state.push(Val::Num(pet.happiness as f64));
    state.push(Val::Num(pet.damage_percent as f64));
    state.push(Val::Num(pet.loyalty_rate as f64));
    Ok(3)
}

fn get_pet_loyalty(state: &mut LuaState) -> LuaResult<u32> {
    let label = borrow_state(state)?
        .gameplay
        .pet_stats
        .loyalty_label
        .clone();
    if label.is_empty() {
        state.push(Val::Nil);
    } else {
        let val = create_string(state, &label);
        state.push(val);
    }
    Ok(1)
}

fn get_pet_time_in_combat(state: &mut LuaState) -> LuaResult<u32> {
    let seconds = borrow_state(state)?.gameplay.pet_stats.time_in_combat as f64;
    state.push(Val::Num(seconds));
    Ok(1)
}

fn get_pet_spell_bonus_damage(state: &mut LuaState) -> LuaResult<u32> {
    let bonus = borrow_state(state)?
        .gameplay
        .pet_stats
        .spell_bonus_damage
        .unwrap_or(0.0);
    push_stat_number(state, bonus)?;
    Ok(1)
}

fn get_pet_melee_haste(state: &mut LuaState) -> LuaResult<u32> {
    let haste = borrow_state(state)?
        .gameplay
        .pet_stats
        .melee_haste_pct
        .unwrap_or(0.0);
    push_stat_number(state, haste)?;
    Ok(1)
}

fn get_pet_crit_chance(state: &mut LuaState) -> LuaResult<u32> {
    let stats = borrow_state(state)?.gameplay.pet_stats.combat_stats;
    push_stat_number(state, stats.melee_crit)?;
    push_stat_number(state, stats.spell_crit)?;
    Ok(2)
}

fn get_pet_dodge_chance(state: &mut LuaState) -> LuaResult<u32> {
    let value = borrow_state(state)?.gameplay.pet_stats.combat_stats.dodge;
    push_stat_number(state, value)?;
    Ok(1)
}

fn get_pet_hit_modifier(state: &mut LuaState) -> LuaResult<u32> {
    let value = borrow_state(state)?
        .gameplay
        .pet_stats
        .combat_stats
        .melee_hit;
    push_stat_number(state, value)?;
    Ok(1)
}

fn get_pet_spell_hit_modifier(state: &mut LuaState) -> LuaResult<u32> {
    let value = borrow_state(state)?
        .gameplay
        .pet_stats
        .combat_stats
        .spell_hit;
    push_stat_number(state, value)?;
    Ok(1)
}

fn register_forever_combat_stats(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    // Forever 70707 PlayerScriptDocumentation.lua:766,777,787,817.
    LuaApiMut::register_function(lua, "GetPetCritChance", get_pet_crit_chance)?;
    LuaApiMut::register_function(lua, "GetPetDodgeChance", get_pet_dodge_chance)?;
    LuaApiMut::register_function(lua, "GetPetHitChanceModifier", get_pet_hit_modifier)?;
    LuaApiMut::register_function(
        lua,
        "GetPetSpellHitChanceModifier",
        get_pet_spell_hit_modifier,
    )?;
    Ok(())
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    if borrow_state(lua.state_mut())?.profile.source_family == crate::SourceFamily::Forever {
        register_forever_combat_stats(lua)?;
    }
    LuaApiMut::register_function(lua, "GetPetMeleeHaste", get_pet_melee_haste)?;
    LuaApiMut::register_function(lua, "GetPetExperience", get_pet_experience)?;
    if borrow_state(lua.state_mut())?.profile.source_family != crate::SourceFamily::Mainline {
        lua.register_function("GetPetHappiness", get_pet_happiness)?;
    }
    LuaApiMut::register_function(lua, "GetPetLoyalty", get_pet_loyalty)?;
    LuaApiMut::register_function(lua, "GetPetTimeInCombat", get_pet_time_in_combat)?;
    LuaApiMut::register_function(lua, "GetPetSpellBonusDamage", get_pet_spell_bonus_damage)?;
    Ok(())
}
fn push_stat_number(state: &mut LuaState, n: f64) -> LuaResult<()> {
    let hidden = {
        let host = borrow_state(state)?;
        host.profile.caps.secret_values_12_0 && host.gameplay.secrecy.stats
    };
    let raw = Val::Num(n);
    let v = if hidden {
        lychee_lua_vm::table_security::wrap_secret(state, raw)?
    } else {
        raw
    };
    state.push(v);
    Ok(())
}
