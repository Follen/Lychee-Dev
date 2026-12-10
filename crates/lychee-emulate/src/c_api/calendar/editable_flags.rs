// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_flags.rs, GPL-3.0-only).
//! Local flag changes on the editable Calendar event.
use super::editable_access::can_edit;
use crate::lua_api::methods::borrow_state_mut;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

calendar_api! {
    "EventSetAutoApprove" => |state| change_flag(state, Flag::AutoApprove, true),
    "EventClearAutoApprove" => |state| change_flag(state, Flag::AutoApprove, false),
    "EventSetLocked" => |state| change_flag(state, Flag::Locked, true),
    "EventClearLocked" => |state| change_flag(state, Flag::Locked, false),
}

enum Flag {
    AutoApprove,
    Locked,
}

fn change_flag(state: &mut LuaState, flag: Flag, value: bool) -> LuaResult<u32> {
    let mut host = borrow_state_mut(state)?;
    if !can_edit(&host) {
        return Ok(0);
    }
    let event = host
        .gameplay
        .calendar
        .context_policy
        .editable
        .as_mut()
        .expect("editable event checked above");
    let field = match flag {
        Flag::Locked => &mut event.locked,
        Flag::AutoApprove => &mut event.auto_approve,
    };
    if *field != value {
        *field = value;
        event.dirty = true;
    }
    Ok(0)
}
