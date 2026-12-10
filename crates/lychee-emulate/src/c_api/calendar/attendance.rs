// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/attendance.rs, GPL-3.0-only).
//! Best-guess local attendance updates for the selected Calendar record.
use super::{day_event_record::CalendarDayEventRecord, selection::resolve_selection};
use crate::SimState;
use crate::c_api::calendar::native as table_set_rust_fn_static;
use crate::lua_api::frame::event as dispatch_event_now;
use crate::lua_api::methods::{borrow_state, borrow_state_mut};
use lychee_lua_vm::vm::{gc::arena::GcRef, state::LuaState, table::Table};
use lychee_lua_vm::{LuaResult, Val};

// CalendarConstantsDocumentation.lua status and invitation types.
const AVAILABLE: i32 = 1;
const DECLINED: i32 = 2;
const SIGNED_UP: i32 = 6;
const TENTATIVE: i32 = 8;
const SIGNUP: i32 = 1;

pub(super) fn register(state: &mut LuaState, ns: GcRef<Table>) -> LuaResult<()> {
    for (name, f) in [
        (
            "ContextMenuEventSignUp",
            context_signup as fn(&mut LuaState) -> LuaResult<u32>,
        ),
        ("ContextMenuInviteAvailable", context_available),
        ("ContextMenuInviteDecline", context_decline),
        ("ContextMenuInviteRemove", context_remove),
        ("ContextMenuInviteTentative", context_tentative),
        ("EventAvailable", event_available),
        ("EventDecline", event_decline),
        ("EventTentative", event_tentative),
        ("EventSignUp", event_signup),
        ("IsEventOpen", event_open),
    ] {
        table_set_rust_fn_static(state, ns, name, f)?;
    }
    Ok(())
}

fn context_signup(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, true, Some(SIGNED_UP))
}
fn context_available(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, true, Some(AVAILABLE))
}
fn context_decline(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, true, Some(DECLINED))
}
fn context_remove(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, true, None)
}
fn context_tentative(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, true, Some(TENTATIVE))
}
fn event_signup(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, false, Some(SIGNED_UP))
}
fn event_available(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, false, Some(AVAILABLE))
}
fn event_decline(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, false, Some(DECLINED))
}
fn event_tentative(state: &mut LuaState) -> LuaResult<u32> {
    respond(state, false, Some(TENTATIVE))
}

fn respond(state: &mut LuaState, from_context: bool, status: Option<i32>) -> LuaResult<u32> {
    let changed = update_attendance(&mut *borrow_state_mut(state)?, from_context, status);
    if changed {
        dispatch_event_now(state, "CALENDAR_UPDATE_EVENT_LIST", &[])?;
        dispatch_event_now(state, "CALENDAR_UPDATE_INVITE_LIST", &[Val::Bool(false)])?;
    }
    Ok(0)
}

fn update_attendance(host: &mut SimState, from_context: bool, status: Option<i32>) -> bool {
    if host.gameplay.calendar.context_policy.action_pending {
        return false;
    }
    let selection = if from_context {
        &host.gameplay.calendar.context_selection
    } else {
        &host.gameplay.calendar.opened_selection
    };
    let Some(info) = selection.as_ref().and_then(|s| resolve_selection(host, s)) else {
        return false;
    };
    let rows = host
        .gameplay
        .calendar
        .day_events
        .get_mut(&(info.offset_months, info.month_day as u32))
        .expect("selected day");
    let index = info.event_index as usize - 1;
    apply_response(rows, index, status)
}

fn apply_response(
    rows: &mut Vec<CalendarDayEventRecord>,
    index: usize,
    status: Option<i32>,
) -> bool {
    let row = &mut rows[index];
    if row.is_locked || row.mod_status == "CREATOR" {
        return false;
    }
    match status {
        Some(SIGNED_UP) if row.invite_type != SIGNUP => return false,
        Some(AVAILABLE) if row.invite_type == SIGNUP => return false,
        Some(status) => {
            row.invite_status = status;
            row.has_pending_invite = false;
        }
        None => {
            rows.remove(index);
        }
    }
    true
}

fn event_open(state: &mut LuaState) -> LuaResult<u32> {
    let open = {
        let host = borrow_state(state)?;
        host.gameplay
            .calendar
            .opened_selection
            .as_ref()
            .is_some_and(|s| resolve_selection(&host, s).is_some())
            || host
                .gameplay
                .calendar
                .context_policy
                .editable
                .as_ref()
                .is_some_and(|event| event.is_new)
    };
    state.push(Val::Bool(open));
    Ok(1)
}
