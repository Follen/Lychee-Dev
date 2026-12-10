// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (combat_log_history and c_combat_log, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{
        encoding::{json_to_lua_value, lua_value_to_json},
        frame, sim, sim_mut,
    },
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
#[derive(Default)]
pub struct CombatLog {
    pub secure_filters: Vec<Vec<serde_json::Value>>,
    pub message_limit: Option<u32>,
    pub messages: Vec<(String, [f64; 3], u32)>,
    pub filters: Vec<Vec<serde_json::Value>>,
    pub settings: Option<serde_json::Value>,
    pub entries: Vec<Vec<serde_json::Value>>,
    pub current: Option<usize>,
}
fn flag(s: &LuaState, index: i32) -> LuaResult<u32> {
    let word = i64::from_stack(s, index)?;
    u32::try_from(word)
        .or_else(|_| i32::try_from(word).map(|n| n as u32))
        .map_err(|_| lychee_lua_vm::runtime_error("expected a combat log flag word"))
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_CombatLog",
        &[
            ("DoesObjectMatchFilter", |s| {
                matches(flag(s, 1)?, flag(s, 2)?).into_stack(s)
            }),
            ("ClearEventFilters", |s| {
                sim_mut(s)?.gameplay.combat_log.filters.clear();
                Ok(0)
            }),
            ("AddEventFilter", |s| {
                let args = (1..=(s.top - s.base) as i32)
                    .map(|i| {
                        lua_value_to_json(s, stack_val(s, i)).ok_or_else(|| {
                            lychee_lua_vm::runtime_error("unsupported combat log filter")
                        })
                    })
                    .collect::<LuaResult<Vec<_>>>()?;
                sim_mut(s)?.gameplay.combat_log.filters.push(args);
                Ok(0)
            }),
            ("ApplyFilterSettings", |s| {
                let v = stack_val(s, 1);
                sim_mut(s)?.gameplay.combat_log.settings = lua_value_to_json(s, v);
                frame::event(s, "COMBAT_LOG_APPLY_FILTER_SETTINGS", &[v])?;
                Ok(0)
            }),
            ("RefilterEntries", |s| {
                frame::event(s, "COMBAT_LOG_REFILTER_ENTRIES", &[])?;
                Ok(0)
            }),
            ("GetMessageLimit", |s| {
                let v = sim(s)?.gameplay.combat_log.message_limit.unwrap_or(300);
                v.into_stack(s)
            }),
            ("SetMessageLimit", |s| {
                let v = u32::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.combat_log.message_limit = Some(v);
                frame::event(
                    s,
                    "COMBAT_LOG_MESSAGE_LIMIT_CHANGED",
                    &[lychee_lua_vm::Val::Num(v.into())],
                )?;
                Ok(0)
            }),
            ("SeekToNewestEntry", seek::<false, true>),
            ("SeekToPreviousEntry", seek::<false, false>),
            ("GetCurrentEntryInfo", current_info),
            ("ShouldShowCurrentEntry", should_show::<false>),
            ("GetEntryCount", |s| {
                let n = sim(s)?.gameplay.combat_log.entries.len() as u32;
                n.into_stack(s)
            }),
            ("GetCurrentEventInfo", current_info),
            ("ClearEntries", |s| {
                let mut h = sim_mut(s)?;
                let log = &mut h.gameplay.combat_log;
                log.entries.clear();
                log.current = None;
                drop(h);
                frame::event(s, "COMBAT_LOG_ENTRIES_CLEARED", &[])?;
                Ok(0)
            }),
        ],
    )
}
fn matches(flags: u32, mask: u32) -> bool {
    let shared = flags & mask;
    shared & 0xffff0000 != 0
        || [0xf, 0xf0, 0x300, 0xfc00]
            .into_iter()
            .all(|group| group & shared != 0)
}
fn visibility(filters: &[Vec<serde_json::Value>], entry: &[serde_json::Value]) -> bool {
    let unit_match = |mask: Option<&serde_json::Value>, guid: usize, flags: usize| match mask {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(id)) => entry.get(guid).and_then(|v| v.as_str()) == Some(id),
        Some(v) => v
            .as_i64()
            .zip(entry.get(flags).and_then(|v| v.as_i64()))
            .is_some_and(|(a, b)| matches(a as u32, b as u32)),
    };
    filters.is_empty()
        || filters.iter().any(|row| {
            let event = entry.get(1).and_then(|v| v.as_str()).unwrap_or_default();
            let selected = row.first().and_then(|v| v.as_str()).is_none_or(|events| {
                events.is_empty() || events.split([',', ' ']).any(|e| e == event)
            });
            selected && unit_match(row.get(1), 3, 5) && unit_match(row.get(2), 7, 9)
        })
}
fn should_show<const SECURE: bool>(s: &mut LuaState) -> LuaResult<u32> {
    let h = sim(s)?;
    let log = &h.gameplay.combat_log;
    let filters = if SECURE {
        &log.secure_filters
    } else {
        &log.filters
    };
    let v = log
        .current
        .and_then(|i| log.entries.get(i))
        .is_some_and(|e| visibility(filters, e));
    drop(h);
    v.into_stack(s)
}
fn seek<const SECURE: bool, const NEWEST: bool>(s: &mut LuaState) -> LuaResult<u32> {
    let mut h = sim_mut(s)?;
    let log = &mut h.gameplay.combat_log;
    let len = log.entries.len();
    let end = if NEWEST {
        len
    } else {
        log.current.unwrap_or(0).min(len)
    };
    let filters = if SECURE {
        &log.secure_filters
    } else {
        &log.filters
    };
    log.current = (0..end)
        .rev()
        .find(|&i| visibility(filters, &log.entries[i]));
    let ok = log.current.is_some();
    drop(h);
    ok.into_stack(s)
}
pub(super) fn current_info(s: &mut LuaState) -> LuaResult<u32> {
    let h = sim(s)?;
    let log = &h.gameplay.combat_log;
    let row = log.current.and_then(|i| log.entries.get(i)).cloned();
    drop(h);
    let Some(row) = row else { return Ok(0) };
    let n = row.len();
    for value in row {
        json_to_lua_value(s, value).into_stack(s)?;
    }
    Ok(n as u32)
}
pub(crate) fn install_secure(s: &mut LuaState, env: lychee_lua_vm::Val) -> LuaResult<()> {
    use crate::lua_api::methods::{create_table, table_set};
    use lychee_lua_vm::{RustFn, Val};
    let value = create_table(s);
    let Val::Table(t) = value else { unreachable!() };
    table_set(s, env, "C_CombatLogSecure", value);
    let functions: &[(&str, RustFn)] = &[
        ("ClearEventFilters", |s| {
            sim_mut(s)?.gameplay.combat_log.secure_filters.clear();
            Ok(0)
        }),
        ("AddEventFilter", |s| {
            let args = (1..=(s.top - s.base) as i32)
                .map(|i| {
                    lua_value_to_json(s, stack_val(s, i)).ok_or_else(|| {
                        lychee_lua_vm::runtime_error("unsupported combat log filter")
                    })
                })
                .collect::<LuaResult<Vec<_>>>()?;
            sim_mut(s)?.gameplay.combat_log.secure_filters.push(args);
            Ok(0)
        }),
        ("GetEntryCount", |s| {
            let h = sim(s)?;
            let log = &h.gameplay.combat_log;
            let count = log
                .entries
                .iter()
                .filter(|row| visibility(&log.secure_filters, row))
                .count() as u32;
            drop(h);
            count.into_stack(s)
        }),
        ("GetCurrentEntryInfo", current_info),
        ("GetCurrentEventInfo", current_info),
        ("ShouldShowCurrentEntry", should_show::<true>),
        ("SeekToNewestEntry", seek::<true, true>),
        ("SeekToPreviousEntry", seek::<true, false>),
        ("CreateCombatLogMessage", |s| {
            let msg = String::from_stack(s, 1)?;
            let rgb = [
                f64::from_stack(s, 2)?,
                f64::from_stack(s, 3)?,
                f64::from_stack(s, 4)?,
            ];
            let order = u32::from_stack(s, 5)?;
            let mut h = sim_mut(s)?;
            let log = &mut h.gameplay.combat_log;
            log.messages.push((msg, rgb, order));
            drop(h);
            frame::event(s, "COMBAT_LOG_MESSAGE", &[])?;
            Ok(0)
        }),
    ];
    for &(name, fun) in functions {
        crate::bridge::table_set_rust_fn_static(s, t, name, fun)?;
    }
    Ok(())
}
