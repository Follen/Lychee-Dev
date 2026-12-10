// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_status.rs, GPL-3.0-only).
//! Status options for an invite in the editable Calendar event.
use super::{editable_access::has_local_authority, editable_reads::read_invite_index};
use crate::c_api::set_table_array;
use crate::lua_api::methods::{borrow_state, create_table};
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

const OPTIONS: [(i32, &str); 6] = [
    (1, "CALENDAR_STATUS_ACCEPTED"),
    (2, "CALENDAR_STATUS_DECLINED"),
    (3, "CALENDAR_STATUS_CONFIRMED"),
    (4, "CALENDAR_STATUS_OUT"),
    (5, "CALENDAR_STATUS_STANDBY"),
    (8, "CALENDAR_STATUS_TENTATIVE"),
];

calendar_api! {
    "EventGetStatusOptions" => status_options,
}

enum Selection {
    Empty,
    Denied,
    Invite { signup: bool, status: Option<i32> },
}

fn status_options(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_invite_index(
        state,
        "Usage: local options = C_Calendar.EventGetStatusOptions(eventIndex)",
    )?;
    let selection = {
        let host = borrow_state(state)?;
        match host.gameplay.calendar.context_policy.editable.as_ref() {
            None => Selection::Empty,
            Some(_) if !has_local_authority(&host) => Selection::Denied,
            Some(event) => match index.and_then(|index| event.invites.get(index)) {
                None => Selection::Empty,
                Some(invite) => Selection::Invite {
                    signup: event.category_flags & 0x400 != 0,
                    status: invite.invite_status,
                },
            },
        }
    };
    if matches!(selection, Selection::Denied) {
        super::editable_time::report_invalid(state, "CALENDAR_ERROR_PERMISSIONS")?;
    }
    let array = create_table(state);
    state.push(array);
    if let Selection::Invite { signup, status } = selection {
        let mut index = 1;
        for (value, name) in OPTIONS {
            if (signup && value <= 2) || status == Some(value) {
                continue;
            }
            let row = create_table(state);
            state.push(row);
            lua_fields!(state, row, { "status" => value, "statusString" => name });
            set_table_array(state, array, index, row);
            state.pop();
            index += 1;
        }
    }
    Ok(1)
}
