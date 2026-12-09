// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_date_and_time.rs, GPL-3.0-only).
use crate::{
    bridge::{stack_val, table_set_rust_fn_static},
    lua_api::methods::table_get,
};
use lychee_lua_vm::{
    LuaResult, Val, runtime_error,
    vm::{gc::arena::GcRef, state::LuaState, table::Table},
};
use std::cmp::Ordering;
mod civil_arithmetic;
pub struct CivilDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

const WEEKDAYS_PER_WEEK: u8 = 7;
const DEFAULT_RESET_WEEKDAY: u8 = 3;
const DEFAULT_RESET_HOUR: u8 = 7;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_WEEK: i64 = 604_800;
const DAYS_PER_400_YEARS: i64 = 146_097;
const UNIX_EPOCH_DAY_OFFSET: i64 = 719_468;

/// INFERRED (R88df): default regional reset schedule; hosts can supply the region's values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WeeklyResetSchedule {
    pub weekday: u8,
    pub hour: u8,
}

impl Default for WeeklyResetSchedule {
    fn default() -> Self {
        Self {
            weekday: DEFAULT_RESET_WEEKDAY,
            hour: DEFAULT_RESET_HOUR,
        }
    }
}

/// Weekday is derived metadata, not part of a civil timestamp's ordering.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CalendarTime {
    year: i32,
    month: i32,
    month_day: i32,
    hour: i32,
    minute: i32,
}

pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    let ns = super::ensure_namespace(state, "C_DateAndTime")?;
    table_set_rust_fn_static(state, ns, "CompareCalendarTime", compare_calendar_time)?;
    let family = super::sim(state)?.profile.source_family;
    if family != crate::SourceFamily::WrathTitan {
        table_set_rust_fn_static(state, ns, "GetCurrentCalendarTime", current_calendar_time)?;
    }
    if matches!(
        family,
        crate::SourceFamily::Mainline | crate::SourceFamily::Forever
    ) {
        register_modern_clock(state, ns)?;
    }
    Ok(())
}
fn current_calendar_time(state: &mut LuaState) -> LuaResult<u32> {
    let timestamp = now(state)?;
    civil_arithmetic::push_calendar_time(state, timestamp)
}
fn now(state: &LuaState) -> LuaResult<i64> {
    let sim = super::sim(state)?;
    Ok(sim
        .epoch_seconds
        .saturating_add((sim.clock.now_us / 1_000_000) as i64))
}
fn register_modern_clock(state: &mut LuaState, namespace: GcRef<Table>) -> LuaResult<()> {
    table_set_rust_fn_static(
        state,
        namespace,
        "GetWeeklyResetStartTime",
        weekly_reset_start,
    )?;
    table_set_rust_fn_static(
        state,
        namespace,
        "GetSecondsUntilWeeklyReset",
        seconds_until_weekly_reset,
    )?;
    table_set_rust_fn_static(
        state,
        namespace,
        "GetSecondsUntilDailyReset",
        seconds_until_daily_reset,
    )?;
    civil_arithmetic::register(state, namespace)
}

fn weekly_reset_start(state: &mut LuaState) -> LuaResult<u32> {
    let start = weekly_reset_timestamp(state)?;
    state.push(Val::Num(start as f64));
    Ok(1)
}

fn seconds_until_weekly_reset(state: &mut LuaState) -> LuaResult<u32> {
    let now = now(state)?;
    let start = weekly_reset_timestamp(state)?;
    state.push(Val::Num((start + SECONDS_PER_WEEK - now) as f64));
    Ok(1)
}

// INFERRED (R88df): daily resets share the supplied region's reset hour.
fn seconds_until_daily_reset(state: &mut LuaState) -> LuaResult<u32> {
    let (now, hour) = { (now(state)?, i64::from(WeeklyResetSchedule::default().hour)) };
    let day = now.div_euclid(SECONDS_PER_DAY);
    let reset = day * SECONDS_PER_DAY + hour * SECONDS_PER_HOUR;
    let next_reset = if reset > now {
        reset
    } else {
        reset + SECONDS_PER_DAY
    };
    state.push(Val::Num((next_reset - now) as f64));
    Ok(1)
}

fn weekly_reset_timestamp(state: &mut LuaState) -> LuaResult<i64> {
    let now = now(state)?;
    let schedule = WeeklyResetSchedule::default();
    let day = now.div_euclid(SECONDS_PER_DAY);
    let weekday = weekday_from_unix_day(day);
    let days_since_reset = (weekday + WEEKDAYS_PER_WEEK - schedule.weekday) % WEEKDAYS_PER_WEEK;
    let mut start = (day - i64::from(days_since_reset)) * SECONDS_PER_DAY
        + i64::from(schedule.hour) * SECONDS_PER_HOUR;
    if start > now {
        start -= SECONDS_PER_WEEK;
    }
    Ok(start)
}

fn weekday_from_unix_day(day: i64) -> u8 {
    ((day + 4).rem_euclid(7) + 1) as u8
}

fn unix_timestamp(time: CivilDateTime) -> i64 {
    let adjusted_year = i64::from(time.year) - i64::from(time.month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let month = i64::from(time.month);
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(time.day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days_since_epoch = era * DAYS_PER_400_YEARS + day_of_era - UNIX_EPOCH_DAY_OFFSET;
    days_since_epoch * SECONDS_PER_DAY
        + i64::from(time.hour) * SECONDS_PER_HOUR
        + i64::from(time.minute) * SECONDS_PER_MINUTE
}

fn read_integer_field(state: &mut LuaState, data: Val, name: &str) -> LuaResult<i32> {
    let value = table_get(state, data, name);
    match lychee_lua_vm::table_security::unwrap_secret(state, value)? {
        Val::Num(number)
            if number.is_finite()
                && number.fract() == 0.0
                && number >= f64::from(i32::MIN)
                && number <= f64::from(i32::MAX) =>
        {
            Ok(number as i32)
        }
        _ => Err(runtime_error(format!(
            "CalendarTime.{name} must be an integer"
        ))),
    }
}

fn read_calendar_time(state: &mut LuaState, argument: i32) -> LuaResult<CalendarTime> {
    let data = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, argument))?;
    if !matches!(data, Val::Table(_)) {
        return Err(runtime_error(
            "CompareCalendarTime requires CalendarTime tables",
        ));
    }
    Ok(CalendarTime {
        year: read_integer_field(state, data, "year")?,
        month: read_integer_field(state, data, "month")?,
        month_day: read_integer_field(state, data, "monthDay")?,
        hour: read_integer_field(state, data, "hour")?,
        minute: read_integer_field(state, data, "minute")?,
    })
}

fn compare_calendar_time(state: &mut LuaState) -> LuaResult<u32> {
    let lhs = read_calendar_time(state, 1)?;
    let rhs = read_calendar_time(state, 2)?;
    // Blizzard's documented result orders rhs relative to lhs, not lhs to rhs.
    let comparison = match rhs.cmp(&lhs) {
        Ordering::Less => -1.0,
        Ordering::Equal => 0.0,
        Ordering::Greater => 1.0,
    };
    state.push(Val::Num(comparison));
    Ok(1)
}
