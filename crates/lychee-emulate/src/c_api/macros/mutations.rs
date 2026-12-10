// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/macro_mutations.rs, GPL-3.0-only).
use super::*;
use crate::{
    bridge::FromStack, c_api::spell::action_bar::Action, lua_api::globals::cursor::Cursor,
};
pub(crate) fn stack_string(state: &mut LuaState, index: i32) -> Option<String> {
    Option::<String>::from_stack(state, index).ok().flatten()
}

/// Resolve a macro reference — numeric = 1-based slot, string = name —
/// into a 0-based slot index within the macro table.
pub(crate) fn resolve_macro_slot(
    state: &mut LuaState,
    index: i32,
    macros: &[MacroInfo],
) -> Option<usize> {
    match stack_val(state, index) {
        Val::Num(n) if (1.0..=(super::MACRO_INFO_SLOTS as f64)).contains(&n) => {
            Some(n as usize - 1)
        }
        Val::Str(_) => {
            let name = stack_string(state, index)?;
            macros.iter().position(|m| m.name == name)
        }
        _ => None,
    }
}

/// `EditMacro(index_or_name, name?, icon?, body?)` — update a macro slot
/// in-place. Passing an index beyond current length grows the macro table
/// with empty entries until the slot exists.
pub(crate) fn edit_macro(state: &mut LuaState) -> LuaResult<u32> {
    let macros = borrow_state(state)?.gameplay.macros.clone();
    let Some(slot) = resolve_macro_slot(state, 1, &macros) else {
        return Ok(0);
    };
    let new_name = stack_string(state, 2);
    let new_icon = match stack_val(state, 3) {
        Val::Nil => None,
        _ => Some(macro_icon_argument(state, 3)?),
    };
    let new_body = stack_string(state, 4);
    update_macro_record(state, slot, new_name, new_icon, new_body)?;
    notify_macro_action_slots(state, (slot + 1) as u32)?;
    state.push(Val::Num((slot + 1) as f64));
    Ok(1)
}

fn update_macro_record(
    state: &LuaState,
    slot: usize,
    name: Option<String>,
    icon: Option<String>,
    body: Option<String>,
) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    let length = sim.gameplay.macros.len().max(slot + 1);
    sim.gameplay.macros.resize_with(length, MacroInfo::default);
    let entry = &mut sim.gameplay.macros[slot];
    if let Some(name) = name {
        entry.name = name;
    }
    if let Some(icon) = icon {
        entry.icon = icon;
    }
    if let Some(body) = body {
        entry.body = body;
    }
    Ok(())
}

fn notify_macro_action_slots(state: &mut LuaState, id: u32) -> LuaResult<()> {
    let mut slots: Vec<_> = borrow_state(state)?
        .gameplay
        .action_bar
        .slots
        .iter()
        .filter_map(|(&slot, row)| {
            matches!(row.action, Action::Macro(macro_id) if macro_id==id).then_some(slot)
        })
        .collect();
    dispatch_macro_slot_changes(state, &mut slots)
}

fn dispatch_macro_slot_changes(state: &mut LuaState, slots: &mut [u32]) -> LuaResult<()> {
    slots.sort_unstable();
    for &slot in slots.iter() {
        crate::lua_api::frame::event(
            state,
            "ACTIONBAR_SLOT_CHANGED",
            &[Val::Num(f64::from(slot))],
        )?;
    }
    Ok(())
}

/// Look up an occupied macro slot using the same exact names as EditMacro.
pub(crate) fn get_macro_index_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let index = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .macros
            .iter()
            .position(|entry| !entry.name.is_empty() && entry.name == name)
            .map_or(0, |slot| slot + 1)
    };
    state.push(Val::Num(index as f64));
    Ok(1)
}

// INFERRED R88h121: the original icon picker supplies a file data ID or path.
fn macro_icon_argument(state: &mut LuaState, index: i32) -> LuaResult<String> {
    match stack_val(state, index) {
        Val::Num(id) if id.is_finite() && id >= 0.0 && id.fract() == 0.0 => Ok(id.to_string()),
        _ => String::from_stack(state, index),
    }
}

/// Allocates the first unused slot in the simulator's account/character range.
pub(crate) fn create_macro(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let icon = macro_icon_argument(state, 2)?;
    // The selected MacroPopupFrame passes nil before the user edits the body.
    let body = Option::<String>::from_stack(state, 3)?.unwrap_or_default();
    let per_character = Option::<bool>::from_stack(state, 4)?.unwrap_or(false);
    if name.is_empty() {
        return Err(lychee_lua_vm::runtime_error("macro name must not be empty"));
    }
    let range = if per_character { 120..138 } else { 0..120 };
    let id = {
        let mut sim = borrow_state_mut(state)?;
        let slot = range
            .into_iter()
            .find(|&slot| {
                sim.gameplay
                    .macros
                    .get(slot)
                    .is_none_or(|entry| entry.name.is_empty())
            })
            .ok_or_else(|| lychee_lua_vm::runtime_error("macro storage is full"))?;
        let length = sim.gameplay.macros.len().max(slot + 1);
        sim.gameplay.macros.resize_with(length, MacroInfo::default);
        sim.gameplay.macros[slot] = MacroInfo { name, icon, body };
        slot + 1
    };
    state.push(Val::Num(id as f64));
    Ok(1)
}

/// Compact the affected tab and preserve references to surviving macros.
pub(crate) fn delete_macro(state: &mut LuaState) -> LuaResult<u32> {
    let macros = borrow_state(state)?.gameplay.macros.clone();
    let Some(slot) = resolve_macro_slot(state, 1, &macros).filter(|&slot| slot < macros.len())
    else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if !is_occupied(&sim.gameplay.macros[slot]) {
        return Ok(0);
    }
    let end = macro_partition_end(slot).min(sim.gameplay.macros.len());
    sim.gameplay.macros[slot..end].rotate_left(1);
    sim.gameplay.macros[end - 1] = MacroInfo::default();
    let deleted = (slot + 1) as u32;
    let mut cleared = sim
        .gameplay
        .action_bar
        .slots
        .iter()
        .filter_map(|(&slot, row)| {
            matches!(row.action, Action::Macro(id) if id==deleted).then_some(slot)
        })
        .collect::<Vec<_>>();
    remap_macro_references(&mut sim, deleted, end as u32);
    drop(sim);
    notify_macro_deleted(state, &mut cleared)?;
    Ok(0)
}

fn notify_macro_deleted(state: &mut LuaState, cleared: &mut [u32]) -> LuaResult<()> {
    // VERIFIED R88h220: Retail emits individual slot changes, then UPDATE_MACROS.
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::Mainline {
        dispatch_macro_slot_changes(state, cleared)?;
        crate::lua_api::frame::event(state, "UPDATE_MACROS", &[])?;
    }
    Ok(())
}

fn macro_partition_end(slot: usize) -> usize {
    let character_end = ACCOUNT_SLOTS + CHARACTER_SLOTS;
    if slot < ACCOUNT_SLOTS {
        ACCOUNT_SLOTS
    } else if slot < character_end {
        character_end
    } else {
        usize::MAX
    }
}

fn remap_macro_references(sim: &mut crate::lua_api::SimState, deleted: u32, end: u32) {
    let remap = |id| {
        if id == deleted {
            None
        } else if id > deleted && id <= end {
            Some(id - 1)
        } else {
            Some(id)
        }
    };
    sim.gameplay.action_bar.slots.retain(|_, slot| {
        let Action::Macro(id) = &mut slot.action else {
            return true;
        };
        let Some(new_id) = remap(*id) else {
            return false;
        };
        *id = new_id;
        true
    });
    sim.gameplay.running_macro = sim.gameplay.running_macro.and_then(remap);
    if let Some(Cursor::Macro(macro_index)) = sim.gameplay.cursor {
        sim.gameplay.cursor = remap(macro_index).map(Cursor::Macro);
    }
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    for (name, f) in [
        ("CreateMacro", create_macro as RustFn),
        ("EditMacro", edit_macro),
        ("DeleteMacro", delete_macro),
        ("GetMacroIndexByName", get_macro_index_by_name),
    ] {
        s.register_function(name, f)?;
    }
    Ok(())
}
