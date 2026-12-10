// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_date.rs, GPL-3.0-only).
//! Local date edits on the supplied editable Calendar event.
use super::{
    civil::numeric_argument,
    editable_access::editable_event,
    editable_time::{read_component, report_invalid},
};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, runtime_error};

calendar_api! {
    "EventSetDate" => set_date,
}

fn set_date(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: C_Calendar.EventSetDate(month, monthDay, year)";
    let month = read_index(state, 1, USAGE)?;
    let day = read_index(state, 2, USAGE)?;
    let year = read_component(state, 3, USAGE)?.wrapping_sub(2000) as i32;
    let year = if year >= 2000 { year - 2000 } else { year };
    if let Some(mut event) = editable_event(state)? {
        if event.date != Some((month, day, year)) {
            event.dirty = true;
        }
        if month < 12 && day < 31 && year <= 31 {
            event.date = Some((month, day, year));
            return Ok(0);
        }
    }
    report_invalid(state, "CALENDAR_ERROR_INVALID_DATE")
}

pub(super) fn read_index(state: &mut LuaState, index: i32, usage: &str) -> LuaResult<i32> {
    let number = numeric_argument(state, index)?
        .filter(|n| n.is_finite() && (0.0..=f64::from(u32::MAX)).contains(n))
        .ok_or_else(|| runtime_error(usage.to_owned()))?
        - 1.0;
    if number >= f64::from(i32::MAX) + 1.0 {
        Ok(i32::MIN)
    } else {
        Ok(number as i32)
    }
}
