// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/club_event_queries.rs, GPL-3.0-only).
//! INFERRED (R88dd): return supplied club events with start times in the inclusive request range, in supplied order.
use crate::bridge::stack_val;
use crate::c_api::calendar::day_event_record::{CalendarDayEventRecord, CalendarTimeRecord};
use crate::c_api::calendar::native as table_set_rust_fn_static;
use crate::c_api::set_table_array;
use crate::lua_api::methods::{borrow_state, create_table, table_get, val_to_string};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

type DateTimeKey = (f64, f64, f64, f64, f64);

pub(crate) fn register(
    state: &mut LuaState,
    namespace: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>,
) -> LuaResult<()> {
    table_set_rust_fn_static(
        state,
        namespace,
        "GetClubCalendarEvents",
        club_calendar_events,
    )
}

fn club_calendar_events(state: &mut LuaState) -> LuaResult<u32> {
    let club_id = read_club_id(state)?;
    let start = read_time(state, 2)?;
    let end = read_time(state, 3)?;
    let records = borrow_state(state)?.gameplay.calendar.club_events.clone();
    let result = create_table(state);
    for (index, event) in records
        .iter()
        .filter(|event| is_in_range(event, &club_id, start, end))
        .enumerate()
    {
        let projected = project_event(state, event);
        set_table_array(state, result, index as i64 + 1, projected);
    }
    lua_values!(state, result)
}

fn is_in_range(
    event: &CalendarDayEventRecord,
    club_id: &str,
    start: DateTimeKey,
    end: DateTimeKey,
) -> bool {
    event.club_id == club_id
        && time_key(&event.start_time) >= start
        && time_key(&event.start_time) <= end
}

fn read_club_id(state: &LuaState) -> LuaResult<String> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    val_to_string(state, value)
        .ok_or_else(|| runtime_error("C_Calendar.GetClubCalendarEvents: clubId must be a string"))
}

fn read_time(state: &mut LuaState, index: i32) -> LuaResult<DateTimeKey> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, index))?;
    if !matches!(value, Val::Table(_)) {
        return Err(runtime_error(
            "C_Calendar.GetClubCalendarEvents: time must be a table",
        ));
    }
    Ok((
        time_field(state, value, "year")?,
        time_field(state, value, "month")?,
        time_field(state, value, "monthDay")?,
        time_field(state, value, "hour")?,
        time_field(state, value, "minute")?,
    ))
}

fn time_field(state: &mut LuaState, table: Val, key: &'static str) -> LuaResult<f64> {
    match table_get(state, table, key) {
        Val::Num(value) if value.is_finite() => Ok(value),
        _ => Err(runtime_error(
            "C_Calendar.GetClubCalendarEvents: invalid time field",
        )),
    }
}

fn time_key(time: &CalendarTimeRecord) -> DateTimeKey {
    (
        time.year,
        f64::from(time.month),
        f64::from(time.month_day),
        time.hour,
        time.minute,
    )
}

fn project_event(state: &mut LuaState, event: &CalendarDayEventRecord) -> Val {
    super::day_event_projection::push_day_event(state, Some(event.clone()));
    let projected = stack_val(state, -1);
    state.pop();
    projected
}
