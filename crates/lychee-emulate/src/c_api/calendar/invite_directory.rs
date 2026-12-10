// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/invite_directory.rs, GPL-3.0-only).
//! Best-guess invitation directory and draft invite actions.
use super::{CalendarInviteRecord, editable_access::can_edit};
use crate::SimState;
use crate::bridge::{FromStack, stack_val};
use crate::c_api::calendar::native as table_set_rust_fn_static;
use crate::lua_api::frame::event as dispatch_event_now;
use crate::lua_api::methods::{borrow_state, borrow_state_mut};
use lychee_lua_vm::vm::{gc::arena::GcRef, state::LuaState, table::Table};
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntry {
    invite: CalendarInviteRecord,
    club_id: Option<u64>,
    rank_order: u32,
}

pub(super) fn register(state: &mut LuaState, ns: GcRef<Table>) -> LuaResult<()> {
    for (name, f) in [
        (
            "AreNamesReady",
            names_ready as fn(&mut LuaState) -> LuaResult<u32>,
        ),
        ("CanAddEvent", can_add),
        ("CanSendInvite", can_send),
        ("EventInvite", invite),
        ("MassInviteGuild", guild),
        ("MassInviteCommunity", community),
    ] {
        table_set_rust_fn_static(state, ns, name, f)?;
    }
    Ok(())
}

fn names_ready(state: &mut LuaState) -> LuaResult<u32> {
    let ready = borrow_state(state)?
        .gameplay
        .calendar
        .context_policy
        .editable
        .as_ref()
        .is_none_or(|event| {
            event
                .invites
                .iter()
                .all(|row| row.name.as_ref().is_some_and(|name| !name.is_empty()))
        });
    state.push(Val::Bool(ready));
    Ok(1)
}

fn can_add(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = {
        let host = borrow_state(state)?;
        !host.gameplay.calendar.context_policy.action_pending
            && can_edit(&host)
            && host
                .gameplay
                .calendar
                .context_policy
                .editable
                .as_ref()
                .is_some_and(|event| event.is_new)
    };
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn can_invite(host: &SimState) -> bool {
    !host.gameplay.calendar.context_policy.action_pending
        && can_edit(host)
        && host
            .gameplay
            .calendar
            .context_policy
            .editable
            .as_ref()
            .is_some_and(|event| !event.locked && event.category_flags & 0x40 == 0)
}

fn can_send(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = can_invite(&*borrow_state(state)?);
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn invite(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    append_invites(state, |entry| {
        entry
            .invite
            .name
            .as_ref()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(&name))
    })
}

fn guild(state: &mut LuaState) -> LuaResult<u32> {
    let min = u32::from_stack(state, 1)?;
    let max = u32::from_stack(state, 2)?;
    let rank = u32::from_stack(state, 3)?;
    let club = borrow_state(state)?
        .gameplay
        .calendar
        .context_policy
        .guild_club_id;
    append_invites(state, |entry| {
        match_filter(entry, club, min, max, Some(rank))
    })
}

fn community(state: &mut LuaState) -> LuaResult<u32> {
    let value = stack_val(state, 1);
    let club = Some(super::club::read_club_id(
        state,
        value,
        "C_Calendar.MassInviteCommunity: invalid club ID",
    )?);
    let min = u32::from_stack(state, 2)?;
    let max = u32::from_stack(state, 3)?;
    let rank = Option::<u32>::from_stack(state, 4)?;
    append_invites(state, |entry| match_filter(entry, club, min, max, rank))
}

fn match_filter(
    entry: &DirectoryEntry,
    club: Option<u64>,
    min: u32,
    max: u32,
    rank: Option<u32>,
) -> bool {
    club.is_some()
        && entry.club_id == club
        && entry.invite.level >= f64::from(min)
        && entry.invite.level <= f64::from(max)
        && rank.is_none_or(|rank| entry.rank_order <= rank)
}

fn append_invites(
    state: &mut LuaState,
    select: impl Fn(&DirectoryEntry) -> bool,
) -> LuaResult<u32> {
    let changed = {
        let mut host = borrow_state_mut(state)?;
        if !can_invite(&host) {
            return Ok(0);
        }
        let policy = &mut host.gameplay.calendar.context_policy;
        let event = policy.editable.as_mut().expect("permission checked");
        let before = event.invites.len();
        for entry in policy.invite_directory.iter().filter(|entry| select(entry)) {
            append_unique(&mut event.invites, &entry.invite);
        }
        let changed = before != event.invites.len();
        event.dirty |= changed;
        changed
    };
    if changed {
        dispatch_event_now(state, "CALENDAR_UPDATE_INVITE_LIST", &[Val::Bool(true)])?;
    }
    Ok(0)
}

fn append_unique(invites: &mut Vec<CalendarInviteRecord>, candidate: &CalendarInviteRecord) {
    if candidate.guid.is_empty() || invites.iter().any(|row| row.guid == candidate.guid) {
        return;
    }
    let mut record = candidate.clone();
    record.invite_status = Some(0);
    record.mod_status = None;
    invites.push(record);
}
