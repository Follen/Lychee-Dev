// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_reads.rs, GPL-3.0-only).
//! Reads from the supplied being-edited event and its invite list.
use super::{
    CalendarInviteRecord, CalendarTextureRecord, civil, club, day_event_projection::publish_time,
};
use crate::c_api::set_table_array;
use crate::lua_api::methods::{create_string, create_table, table_set_static};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

calendar_api! {
    "EventHaveSettingsChanged" => sim_get!(gameplay.calendar.context_policy.editable.as_ref().is_some_and(|event| event.dirty)),
    "EventGetSelectedInvite" => selected_invite,
    "EventGetInviteSortCriterion" => invite_sort_criterion,
    "EventGetInvite" => invite,
    "GetNumInvites" => sim_get!(gameplay.calendar.context_policy.editable.as_ref().map_or(0, |event| event.invites.len()) as f64),
    "EventGetCalendarType" => calendar_type,
    "EventGetClubId" => event_club_id,
    "EventGetInviteResponseTime" => invite_response_time,
    "EventGetTextures" => event_textures,
    "EventHasPendingInvite" => has_pending_invite,
}

fn calendar_type(state: &mut LuaState) -> LuaResult<u32> {
    let flags = super::calendar_state(state)?
        .context_policy
        .editable
        .as_ref()
        .map(|event| event.category_flags);
    let value = match flags {
        None => Val::Nil,
        Some(flags) => {
            let name = if flags & 0x40 != 0 {
                "GUILD_ANNOUNCEMENT"
            } else if flags & 0x800 != 0 {
                "GUILD_EVENT"
            } else if flags & 0x400 != 0 {
                "COMMUNITY_EVENT"
            } else if flags & 0x4 != 0 {
                "SYSTEM"
            } else if flags & 0x8 != 0 {
                "HOLIDAY"
            } else if flags & 0x80 != 0 {
                "RAID_LOCKOUT"
            } else if flags & 0x200 != 0 {
                "RAID_RESET"
            } else if flags & 0x1 != 0 {
                // WM40: 0x1 identifies player events; its priority is UNKNOWN, so it is last.
                "PLAYER"
            } else {
                ""
            };
            create_string(state, name)
        }
    };
    lua_values!(state, value)
}

fn event_club_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::calendar_state(state)?
        .context_policy
        .editable
        .as_ref()
        .and_then(|event| event.club_id);
    lua_values!(state, club::club_id_value(state, id))
}

fn has_pending_invite(state: &mut LuaState) -> LuaResult<u32> {
    let pending = {
        let calendar = super::calendar_state(state)?;
        calendar
            .context_policy
            .editable
            .as_ref()
            .is_some_and(|event| calendar.pending_invite_event_ids.contains(&event.event_id))
    };
    lua_values!(state, pending)
}

fn invite_response_time(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: local time = C_Calendar.EventGetInviteResponseTime(eventIndex)";
    let index = read_invite_index(state, USAGE)?;
    let time = {
        let calendar = super::calendar_state(state)?;
        index
            .and_then(|index| {
                calendar
                    .context_policy
                    .editable
                    .as_ref()
                    .and_then(|event| event.invites.get(index))
            })
            .and_then(|invite| invite.response_time.clone())
    };
    let time = some_or_return!(time, Ok(0));
    let outer = create_table(state);
    state.push(outer);
    publish_time(state, outer, "time", &time);
    let value = crate::lua_api::methods::table_get(state, outer, "time");
    state.pop();
    lua_values!(state, value)
}

fn event_textures(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: local textures = C_Calendar.EventGetTextures(eventType)";
    let kind = civil::numeric_argument(state, 1)?
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 5.0)
        .ok_or_else(|| runtime_error(USAGE))? as u8;
    let rows = {
        let calendar = super::calendar_state(state)?;
        match kind {
            0 => calendar.texture_lists[0].clone(),
            1 | 5 => calendar.texture_lists[1].clone(),
            _ => Vec::new(),
        }
    };
    let array = create_table(state);
    state.push(array);
    for (index, row) in rows.iter().enumerate() {
        push_texture(state, array, index, row);
    }
    Ok(1)
}

fn push_texture(state: &mut LuaState, array: Val, index: usize, record: &CalendarTextureRecord) {
    let table = create_table(state);
    state.push(table);
    set_text(state, table, "title", &record.title);
    lua_fields!(state, table, {
        "iconTexture" => record.icon_texture,
        "expansionLevel" => record.expansion_level,
        "difficultyId" => record.difficulty_id,
        "mapId" => record.map_id,
    });
    table_set_static(state, table, "isLfr", Val::Bool(record.is_lfr));
    set_table_array(state, array, index as i64 + 1, table);
    state.pop();
}

fn selected_invite(state: &mut LuaState) -> LuaResult<u32> {
    let selected = {
        let calendar = super::calendar_state(state)?;
        calendar.context_policy.editable.as_ref().map(|event| {
            event
                .selected_invite_id
                .as_ref()
                .and_then(|id| {
                    event
                        .invites
                        .iter()
                        .position(|invite| &invite.invite_id == id)
                })
                .map_or(0, |index| index + 1)
        })
    };
    lua_values!(state, selected)
}

fn invite_sort_criterion(state: &mut LuaState) -> LuaResult<u32> {
    let (criterion, reverse) = {
        let calendar = super::calendar_state(state)?;
        calendar
            .context_policy
            .editable
            .as_ref()
            .map(|event| (event.sort_criterion.clone(), event.sort_reverse))
            .unwrap_or_default()
    };
    let text = create_string(state, &criterion);
    lua_values!(state, text, reverse)
}

fn invite(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: local info = C_Calendar.EventGetInvite(eventIndex)";
    let index = read_invite_index(state, USAGE)?;
    let record = {
        let calendar = super::calendar_state(state)?;
        index
            .and_then(|index| {
                calendar
                    .context_policy
                    .editable
                    .as_ref()
                    .and_then(|event| event.invites.get(index))
            })
            .cloned()
    };
    let record = some_or_return!(record, Ok(0));
    push_invite(state, &record);
    Ok(1)
}

pub(super) fn read_invite_index(state: &mut LuaState, usage: &str) -> LuaResult<Option<usize>> {
    let index = civil::numeric_argument(state, 1)?
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= f64::from(u32::MAX))
        .ok_or_else(|| runtime_error(usage.to_owned()))?;
    Ok(usize::try_from((index - 1.0) as i64).ok())
}

fn set_text(state: &mut LuaState, table: Val, key: &'static str, text: &str) {
    let value = create_string(state, text);
    table_set_static(state, table, key, value);
}

fn push_invite(state: &mut LuaState, record: &CalendarInviteRecord) {
    let table = create_table(state);
    state.push(table);
    for (key, value) in [
        ("name", record.name.as_deref()),
        ("className", record.class_name.as_deref()),
        ("classFilename", record.class_filename.as_deref()),
        ("modStatus", record.mod_status.as_deref()),
    ] {
        if let Some(value) = value {
            set_text(state, table, key, value);
        }
    }
    set_text(state, table, "notes", &record.notes);
    set_text(state, table, "guid", &record.guid);
    lua_fields!(state, table, {
        "level" => record.level,
        "inviteIsMine" => record.invite_is_mine,
        "type" => record.invite_type,
    });
    if let Some(status) = record.invite_status {
        table_set_static(state, table, "inviteStatus", Val::Num(f64::from(status)));
    }
    if let Some(class_id) = record.class_id {
        table_set_static(state, table, "classID", Val::Num(f64::from(class_id)));
    }
}
