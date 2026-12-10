// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_date_and_time.rs, GPL-3.0-only).
use crate::{bridge::stack_val, lua_api::methods::table_get};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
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
    crate::bridge::table_set_rust_fn_static(state, state.global, "date", |s| {
        if stack_val(s, 2).is_nil() {
            let timestamp = now(s)?;
            if s.top == s.base {
                s.push(Val::Nil);
            }
            if s.top == s.base + 1 {
                s.push(Val::Num(timestamp as f64));
            } else {
                s.stack_set(s.base + 1, Val::Num(timestamp as f64));
            }
        }
        lychee_lua_vm::stdlib::os::os_date(s)
    })?;
    crate::bridge::table_set_rust_fn_static(state, state.global, "time", |s| {
        let val = stack_val(s, 1);
        let stamp = if val.is_nil() {
            now(s)?
        } else {
            if !matches!(val, Val::Table(_)) {
                return Err(runtime_error("time expects a date table"));
            }
            let year = read_integer_field(s, val, "year")?;
            let month = read_integer_field(s, val, "month")?
                .checked_sub(1)
                .ok_or_else(|| runtime_error("month out of range"))?;
            let normalized_year = year
                .checked_add(month.div_euclid(12))
                .ok_or_else(|| runtime_error("year out of range"))?;
            let first = unix_timestamp(CivilDateTime {
                year: normalized_year,
                month: (month.rem_euclid(12) + 1) as u8,
                day: 1,
                hour: 0,
                minute: 0,
            });
            let day = i64::from(read_integer_field(s, val, "day")?);
            let mut optional = |name, default| {
                if table_get(s, val, name).is_nil() {
                    Ok(default)
                } else {
                    read_integer_field(s, val, name).map(i64::from)
                }
            };
            first
                + (day - 1) * SECONDS_PER_DAY
                + optional("hour", 12)? * SECONDS_PER_HOUR
                + optional("min", 0)? * 60
                + optional("sec", 0)?
        };
        s.push(Val::Num(stamp as f64));
        Ok(1)
    })?;
    crate::bridge::table_set_rust_fn_static(state, state.global, "GetGameTime", |s| {
        let minutes = now(s)?.div_euclid(60).rem_euclid(1440);
        s.push(Val::Num((minutes / 60) as f64));
        s.push(Val::Num((minutes % 60) as f64));
        Ok(2)
    })?;
    crate::c_api::register_namespace(
        state,
        "C_DateAndTime",
        &[("CompareCalendarTime", compare_calendar_time)],
    )?;
    let family = crate::lua_api::sim(state)?.profile.source_family;
    if family == crate::SourceFamily::Forever {
        crate::c_api::register_namespace(
            state,
            "C_DateAndTime",
            &[("IsDayTime", |s| {
                let hour = now(s)?.div_euclid(3600).rem_euclid(24);
                let day = crate::lua_api::sim(s)?
                    .gameplay
                    .day_time
                    .unwrap_or((6..18).contains(&hour));
                s.push(Val::Bool(day));
                Ok(1)
            })],
        )?;
    }
    {
        crate::c_api::register_namespace(
            state,
            "C_DateAndTime",
            &[("GetCurrentCalendarTime", current_calendar_time)],
        )?;
    }
    if matches!(
        family,
        crate::SourceFamily::Mainline | crate::SourceFamily::Forever
    ) {
        register_modern_clock(state)?;
    }
    Ok(())
}
fn current_calendar_time(state: &mut LuaState) -> LuaResult<u32> {
    let timestamp = now(state)?;
    civil_arithmetic::push_calendar_time(state, timestamp)
}
pub(super) fn now(state: &LuaState) -> LuaResult<i64> {
    let sim = crate::lua_api::sim(state)?;
    Ok(sim
        .epoch_seconds
        .saturating_add((sim.clock.now_us / 1_000_000) as i64))
}
fn register_modern_clock(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_DateAndTime",
        &[
            ("GetWeeklyResetStartTime", weekly_reset_start),
            ("GetSecondsUntilWeeklyReset", seconds_until_weekly_reset),
            ("GetSecondsUntilDailyReset", seconds_until_daily_reset),
        ],
    )?;
    civil_arithmetic::register(state)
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
