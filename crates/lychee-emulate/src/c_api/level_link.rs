// Adapted from Osso/wow-ui-sim@41075c91 (c_api/level_link.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_action_locked(state: &mut LuaState) -> LuaResult<u32> {
    let is_locked = is_action_slot_locked(state)?;
    state.push(Val::Bool(is_locked));
    Ok(1)
}

fn is_action_slot_locked(state: &LuaState) -> LuaResult<bool> {
    let Val::Num(slot) = stack_val(state, 1) else {
        return Ok(false);
    };
    Ok(sim(state)?
        .gameplay
        .locked_action_slots
        .contains(&(slot as i32)))
}

fn is_spell_locked(state: &mut LuaState) -> LuaResult<u32> {
    let id = spell_id(state);

    let locked = match id {
        Some(id) => sim(state)?.gameplay.level_link_locked_spells.contains(&id),
        None => false,
    };
    state.push(Val::Bool(locked));
    Ok(1)
}

fn spell_id(state: &LuaState) -> Option<i32> {
    let number = match stack_val(state, 1) {
        Val::Num(number) => Some(number),
        Val::Str(key) => state.gc.string_arena.get(key).and_then(|value| {
            std::str::from_utf8(value.data())
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()
        }),
        _ => None,
    }?;

    (f64::from(i32::MIN)..=f64::from(i32::MAX))
        .contains(&number)
        .then_some(number as i32)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_LevelLink",
        &[
            ("IsActionLocked", is_action_locked),
            ("IsSpellLocked", is_spell_locked),
        ],
    )
}
