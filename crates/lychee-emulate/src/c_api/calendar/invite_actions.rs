// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/invite_actions.rs, GPL-3.0-only).
//! INFERRED local invitation edits on the calendar draft.
use super::{CalendarInviteRecord, editable_access::can_edit, editable_reads::read_invite_index};

use crate::bridge::FromStack;
use crate::c_api::calendar::native as table_set_rust_fn_static;
use crate::lua_api::frame::event as dispatch_event_now;
use crate::lua_api::methods::{borrow_state, borrow_state_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

pub(super) fn register(
    state: &mut LuaState,
    ns: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>,
) -> LuaResult<()> {
    table_set_rust_fn_static(state, ns, "EventCanEdit", event_can_edit)?;
    table_set_rust_fn_static(state, ns, "IsActionPending", action_pending)?;
    table_set_rust_fn_static(state, ns, "EventSelectInvite", select_invite)?;
    table_set_rust_fn_static(state, ns, "EventSortInvites", sort_invites)?;
    table_set_rust_fn_static(state, ns, "EventSetModerator", set_moderator)?;
    table_set_rust_fn_static(state, ns, "EventClearModerator", clear_moderator)?;
    table_set_rust_fn_static(state, ns, "EventSetInviteStatus", set_status)?;
    table_set_rust_fn_static(state, ns, "EventRemoveInvite", remove_invite)?;
    table_set_rust_fn_static(state, ns, "EventRemoveInviteByGuid", remove_by_guid)
}

fn event_can_edit(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = can_edit(&*borrow_state(state)?);
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn action_pending(state: &mut LuaState) -> LuaResult<u32> {
    let pending = borrow_state(state)?
        .gameplay
        .calendar
        .context_policy
        .action_pending;
    state.push(Val::Bool(pending));
    Ok(1)
}

fn select_invite(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_invite_index(state, "EventSelectInvite(inviteIndex)")?;
    if let Some(event) = borrow_state_mut(state)?
        .gameplay
        .calendar
        .context_policy
        .editable
        .as_mut()
    {
        event.selected_invite_id = index
            .and_then(|i| event.invites.get(i))
            .map(|row| row.invite_id.clone());
    }
    Ok(0)
}

fn sort_invites(state: &mut LuaState) -> LuaResult<u32> {
    let criterion = String::from_stack(state, 1)?;
    let reverse = bool::from_stack(state, 2)?;
    if !matches!(criterion.as_str(), "name" | "class" | "status") {
        return Err(runtime_error("EventSortInvites: invalid criterion"));
    }
    {
        let mut host = borrow_state_mut(state)?;
        let Some(event) = host.gameplay.calendar.context_policy.editable.as_mut() else {
            return Ok(0);
        };
        event
            .invites
            .sort_by(|a, b| compare_invites(a, b, &criterion, reverse));
        event.sort_criterion = criterion;
        event.sort_reverse = reverse;
    }
    publish_invite_change(state)
}

fn compare_invites(
    a: &CalendarInviteRecord,
    b: &CalendarInviteRecord,
    criterion: &str,
    reverse: bool,
) -> std::cmp::Ordering {
    let order = match criterion {
        "class" => a.class_name.cmp(&b.class_name),
        "status" => a.invite_status.cmp(&b.invite_status),
        _ => a.name.cmp(&b.name),
    };
    if reverse { order.reverse() } else { order }
}

fn set_moderator(state: &mut LuaState) -> LuaResult<u32> {
    change_moderator(state, "MODERATOR")
}

fn clear_moderator(state: &mut LuaState) -> LuaResult<u32> {
    change_moderator(state, "")
}

fn change_moderator(state: &mut LuaState, status: &str) -> LuaResult<u32> {
    let index = read_invite_index(state, "EventSet/ClearModerator(inviteIndex)")?;
    edit_invite(state, index, |row| row.mod_status = Some(status.into()))
}

fn set_status(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_invite_index(state, "EventSetInviteStatus(eventIndex, status)")?;
    let status = i32::from_stack(state, 2)?;
    if !matches!(status, 1..=5 | 8) {
        return Err(runtime_error(
            "EventSetInviteStatus: unsupported invite status",
        ));
    }
    edit_invite(state, index, |row| row.invite_status = Some(status))
}

fn edit_invite(
    state: &mut LuaState,
    index: Option<usize>,
    edit: impl FnOnce(&mut CalendarInviteRecord),
) -> LuaResult<u32> {
    {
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
            .expect("checked edit authority");
        let Some(row) = index.and_then(|i| event.invites.get_mut(i)) else {
            return Ok(0);
        };
        if row.mod_status.as_deref() == Some("CREATOR") {
            return Ok(0);
        }
        edit(row);
        event.dirty = true;
    }
    publish_invite_change(state)
}

fn remove_invite(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_invite_index(state, "EventRemoveInvite(inviteIndex)")?;
    remove_matching(state, |i, _| Some(i) == index)
}

fn remove_by_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    remove_matching(state, |_, row| row.guid == guid)
}

fn remove_matching(
    state: &mut LuaState,
    matches: impl Fn(usize, &CalendarInviteRecord) -> bool,
) -> LuaResult<u32> {
    {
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
            .expect("checked edit authority");
        if !remove_invite_row(event, matches) {
            return Ok(0);
        }
    }
    publish_invite_change(state)
}

fn remove_invite_row(
    event: &mut super::CalendarEditableAccess,
    matches: impl Fn(usize, &CalendarInviteRecord) -> bool,
) -> bool {
    let Some(index) = event
        .invites
        .iter()
        .enumerate()
        .position(|(i, row)| matches(i, row))
    else {
        return false;
    };
    if event.invites[index].mod_status.as_deref() == Some("CREATOR") {
        return false;
    }
    let removed = event.invites.remove(index);
    if event.selected_invite_id.as_deref() == Some(removed.invite_id.as_str()) {
        event.selected_invite_id = None;
    }
    event.dirty = true;
    true
}

fn publish_invite_change(state: &mut LuaState) -> LuaResult<u32> {
    dispatch_event_now(state, "CALENDAR_UPDATE_INVITE_LIST", &[Val::Bool(true)])?;
    Ok(0)
}
