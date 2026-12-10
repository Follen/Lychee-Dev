// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/day_event_projection.rs, GPL-3.0-only).
//! Fresh, rooted Lua snapshots of host-owned Calendar day records.

use super::day_event_record::{CalendarDayEventRecord, CalendarTimeRecord};
use crate::lua_api::methods::{create_table, table_set_static};
use lychee_lua_vm::Val;
use lychee_lua_vm::vm::state::LuaState;

/// Push exactly one result, retaining the outer table as the result's stack root.
pub(super) fn push_day_event(state: &mut LuaState, record: Option<CalendarDayEventRecord>) {
    let Some(record) = record else {
        state.push(Val::Nil);
        return;
    };
    let table = create_table(state);
    state.push(table);
    publish_string_fields(state, table, &record);
    publish_number_fields(state, table, &record);
    publish_boolean_fields(state, table, &record);
    publish_time(state, table, "startTime", &record.start_time);
    publish_time(state, table, "endTime", &record.end_time);
}

fn publish_string_fields(state: &mut LuaState, table: Val, record: &CalendarDayEventRecord) {
    lua_fields!(state, table, {
        "eventID" => &record.event_id,
        "clubID" => &record.club_id,
        "title" => &record.title,
        "calendarType" => &record.calendar_type,
        "sequenceType" => &record.sequence_type,
        "modStatus" => &record.mod_status,
        "invitedBy" => &record.invited_by,
        "difficultyName" => &record.difficulty_name,
    });
}

fn publish_number_fields(state: &mut LuaState, table: Val, record: &CalendarDayEventRecord) {
    lua_fields!(state, table, {
        "eventType" => record.event_type,
        "inviteStatus" => record.invite_status,
        "inviteType" => record.invite_type,
        "difficulty" => record.difficulty,
        "sequenceIndex" => record.sequence_index,
        "numSequenceDays" => record.num_sequence_days,
    });
    if let Some(icon) = record.icon_texture {
        table_set_static(state, table, "iconTexture", Val::Num(f64::from(icon)));
    }
}

fn publish_boolean_fields(state: &mut LuaState, table: Val, record: &CalendarDayEventRecord) {
    lua_fields!(state, table, {
        "isCustomTitle" => record.is_custom_title,
        "dontDisplayBanner" => record.dont_display_banner,
        "dontDisplayEnd" => record.dont_display_end,
        "isLocked" => record.is_locked,
    });
}

pub(super) fn publish_time(
    state: &mut LuaState,
    outer: Val,
    key: &'static str,
    time: &CalendarTimeRecord,
) {
    let table = create_table(state);
    state.push(table);
    lua_fields!(state, table, {
        "monthDay" => time.month_day,
        "month" => time.month,
        "weekday" => time.weekday,
        "year" => time.year,
        "hour" => time.hour,
        "minute" => time.minute,
    });
    table_set_static(state, outer, key, table);
    state.pop();
}
