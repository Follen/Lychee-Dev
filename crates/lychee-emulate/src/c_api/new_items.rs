// Adapted from Osso/wow-ui-sim@41075c91 (c_api/new_items.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn read_slot(state: &mut LuaState) -> LuaResult<(i32, i32)> {
    Ok((i32::from_stack(state, 1)?, i32::from_stack(state, 2)?))
}

fn is_new_item(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_slot(state)?;
    let is_new = {
        let sim = sim(state)?;
        let item = slot
            .1
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| sim.bags.get(&slot.0)?.get(i))
            .and_then(|row| row.map(|(id, _)| id));
        item.is_some_and(|id| sim.gameplay.new_bag_items.get(&slot) == Some(&id))
    };
    state.push(Val::Bool(is_new));
    Ok(1)
}

fn remove_new_item(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_slot(state)?;
    sim_mut(state)?.gameplay.new_bag_items.remove(&slot);
    Ok(0)
}

fn clear_all(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.new_bag_items.clear();
    Ok(0)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_NewItems",
        &[
            ("IsNewItem", is_new_item),
            ("RemoveNewItem", remove_new_item),
            ("ClearAll", clear_all),
        ],
    )
}
