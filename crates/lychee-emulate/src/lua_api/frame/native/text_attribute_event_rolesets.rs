// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/rolesets.rs, GPL-3.0-only).
use super::*;

pub(super) fn is_roleset_filtered(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let filtered = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.roleset_filtered);
    state.push(Val::Bool(filtered));
    Ok(1)
}

use crate::c_api::roleset::{push_names, split_roleset_list, update_frame_rolesets};
const ROLELESS: &str = "roleless";
const SET_ROLESETS_USAGE: &str = "Usage: self:SetRolesets([rolesetsString])";
fn update_rolesets(
    state: &LuaState,
    id: u64,
    update: impl FnOnce(&mut Vec<String>),
) -> LuaResult<()> {
    update_frame_rolesets(&mut *borrow_state_mut(state)?, id, update);
    Ok(())
}

fn roleset_arg(state: &LuaState) -> Option<String> {
    val_to_string(state, stack_val(state, 2))
}

fn set_rolesets_arg(state: &LuaState) -> LuaResult<Option<String>> {
    match stack_val(state, 2) {
        Val::Nil => Ok(None),
        Val::Num(number) => Ok(Some(number.to_string())),
        value @ Val::Str(_) => Ok(val_to_string(state, value)),
        _ => Err(lychee_lua_vm::runtime_error(SET_ROLESETS_USAGE)),
    }
}

pub(super) fn add_roleset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "AddRoleset");
        return Ok(0);
    }
    if let Some(name) = roleset_arg(state) {
        update_rolesets(state, id, |rolesets| {
            if !rolesets.contains(&name) {
                rolesets.push(name);
            }
        })?;
    }
    Ok(0)
}

pub(super) fn set_rolesets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // VERIFIED (R88f.L.1, Forever 1.60.1.70707): omitted and nil arguments take the optional-empty path.
    let names = match set_rolesets_arg(state)? {
        Some(list) => split_roleset_list(&list),
        None => split_roleset_list(""),
    };
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetRolesets");
        return Ok(0);
    }
    update_rolesets(state, id, |rolesets| {
        *rolesets = names;
    })?;
    Ok(0)
}

pub(super) fn remove_roleset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "RemoveRoleset");
        return Ok(0);
    }
    if let Some(name) = roleset_arg(state) {
        update_rolesets(state, id, |rolesets| {
            rolesets.retain(|existing| *existing != name);
        })?;
    }
    Ok(0)
}

pub(super) fn get_roleset_names(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut names = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.rolesets.clone())
        .unwrap_or_default();
    if names.is_empty() {
        names.push(ROLELESS.to_string());
    }
    push_names(state, &names);
    Ok(1)
}
