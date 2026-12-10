// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
//! `C_Timer.NewTimedSignalMap` backed by simulator timer state.

use crate::lua_api::{methods::*, sim_mut};

use crate::bridge::{stack_val, table_set_rust_fn_static};
use lychee_lua_vm::table_security::{can_access_secrets, is_secret_value, unwrap_secret};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::table::Table;
use lychee_lua_vm::vm::value::{Userdata, Val};
use lychee_lua_vm::{LuaResult, runtime_error};
use std::collections::BTreeMap;

const METATABLE: &str = "TimedSignalMap";

#[derive(Debug)]
struct TimedSignalMap {
    id: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct SignalDeadline {
    pub time: f64,
    pub is_secret: bool,
}

#[derive(Debug, Default)]
pub struct TimedSignalMapState {
    pub signals: BTreeMap<i64, SignalDeadline>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DueTimedSignal {
    pub(crate) id: u64,
    pub(crate) key: i64,
}

pub(crate) fn new_timed_signal_map(state: &mut LuaState) -> LuaResult<u32> {
    let callback = stack_val(state, 1);
    if !matches!(callback, Val::Function(_)) {
        return Err(runtime_error(
            "bad argument #1 to 'NewTimedSignalMap' (function expected)",
        ));
    }
    let mut host = sim_mut(state)?;
    let id = host
        .gameplay
        .next_signal_map
        .checked_add(1)
        .filter(|id| *id < (1 << 53))
        .ok_or_else(|| runtime_error("timer map IDs exhausted"))?;
    host.gameplay.next_signal_map = id;
    host.gameplay
        .timed_signal_maps
        .insert(id, Default::default());
    drop(host);
    let metatable = metatable(state)?;
    let fields = create_table(state);
    let Val::Table(environment) =
        create_table_with_fields(state, &[("fields", fields), ("callback", callback)])
    else {
        unreachable!()
    };
    let mut userdata = Userdata::with_metatable(Box::new(TimedSignalMap { id }), metatable);
    userdata.set_env(Some(environment));
    let reference = state.gc.alloc_userdata(userdata);
    let handle = Val::Userdata(reference);
    state.push(handle);
    let handles = registry_table_or_create(state, "timed_signal.handles");
    if let Val::Table(t) = handles {
        if state.gc.tables.get(t).unwrap().metatable().is_none() {
            let Val::Table(mt) = create_table(state) else {
                unreachable!()
            };
            let mode = create_string(state, "v");
            table_set_static(state, Val::Table(mt), "__mode", mode);
            state.gc.tables.get_mut(t).unwrap().set_metatable(Some(mt));
            state.gc.barrier_back(t);
        }
        table_set_num(state, t, id as f64, handle);
    }
    Ok(1)
}

fn metatable(state: &mut LuaState) -> LuaResult<lychee_lua_vm::vm::gc::arena::GcRef<Table>> {
    let metatable = lychee_lua_vm::stdlib::new_metatable(state, METATABLE)?;
    let signal_at_key = state.gc.intern_string_static(b"SignalAt");
    if state.gc.tables.get(metatable).is_some_and(|table| {
        !matches!(
            table.get_str(signal_at_key, &state.gc.string_arena),
            Val::Nil
        )
    }) {
        return Ok(metatable);
    }
    table_set_rust_fn_static(state, metatable, "__index", index)?;
    table_set_rust_fn_static(state, metatable, "__newindex", newindex)?;
    table_set_rust_fn_static(state, metatable, "__gc", finalize)?;
    table_set_rust_fn_static(state, metatable, "CancelAllSignals", cancel_all_signals)?;
    table_set_rust_fn_static(state, metatable, "CancelSignal", cancel_signal)?;
    table_set_rust_fn_static(state, metatable, "GetNextSignal", get_next_signal)?;
    table_set_rust_fn_static(state, metatable, "GetSignalCount", get_signal_count)?;
    table_set_rust_fn_static(state, metatable, "GetSignalTime", get_signal_time)?;
    table_set_rust_fn_static(state, metatable, "HasSignal", has_signal)?;
    table_set_rust_fn_static(state, metatable, "SignalAfter", signal_after)?;
    table_set_rust_fn_static(state, metatable, "SignalAt", signal_at)?;
    Ok(metatable)
}

fn map_id(state: &LuaState) -> LuaResult<u64> {
    let Val::Userdata(reference) = stack_val(state, 1) else {
        return Err(runtime_error(
            "TimedSignalMap method expected userdata self",
        ));
    };
    state
        .gc
        .userdata
        .get(reference)
        .and_then(|userdata| userdata.downcast_ref::<TimedSignalMap>())
        .map(|map| map.id)
        .ok_or_else(|| runtime_error("TimedSignalMap method called on incompatible userdata"))
}

fn signal_key(state: &LuaState, index: i32) -> LuaResult<i64> {
    let Val::Num(key) = stack_val(state, index) else {
        return Err(runtime_error(format!(
            "bad argument #{index} (number expected)"
        )));
    };
    if !key.is_finite() || key.fract() != 0.0 || key < i64::MIN as f64 || key > i64::MAX as f64 {
        return Err(runtime_error(format!(
            "bad argument #{index} (integer expected)"
        )));
    }
    Ok(key as i64)
}

fn signal_time(state: &LuaState, index: i32) -> LuaResult<SignalDeadline> {
    let value = stack_val(state, index);
    let is_secret = is_secret_value(state, value);
    let Val::Num(time) = unwrap_secret(state, value)? else {
        return Err(runtime_error(format!(
            "bad argument #{index} (number expected)"
        )));
    };
    if !time.is_finite() {
        return Err(runtime_error(format!(
            "bad argument #{index} (finite number expected)"
        )));
    }
    Ok(SignalDeadline { time, is_secret })
}

fn map_state<'a>(
    lua: &LuaState,
    state: &'a mut crate::SimState,
    id: u64,
) -> LuaResult<&'a mut TimedSignalMapState> {
    let map = state
        .gameplay
        .timed_signal_maps
        .get_mut(&id)
        .ok_or_else(|| runtime_error("TimedSignalMap state is unavailable"))?;
    let holds_secrets = map.signals.values().any(|deadline| deadline.is_secret);
    if holds_secrets && !can_access_secrets(lua) {
        return Err(runtime_error(
            "TimedSignalMap access requires an untainted caller without revoked access",
        ));
    }
    Ok(map)
}

fn fields(state: &mut LuaState) -> LuaResult<lychee_lua_vm::vm::gc::arena::GcRef<Table>> {
    let Val::Userdata(id) = stack_val(state, 1) else {
        return Err(runtime_error("expected TimedSignalMap"));
    };
    let env = state
        .gc
        .userdata
        .get(id)
        .and_then(|u| u.env())
        .ok_or_else(|| runtime_error("missing timer map environment"))?;
    let Val::Table(fields) = table_get_static(state, Val::Table(env), "fields") else {
        return Err(runtime_error("missing timer map fields"));
    };
    Ok(fields)
}
fn index(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let key = stack_val(state, 2);
    let mt = metatable(state)?;
    let method = state
        .gc
        .tables
        .get(mt)
        .unwrap()
        .get(key, &state.gc.string_arena);
    let val = if method.is_nil() {
        state
            .gc
            .tables
            .get(fields)
            .unwrap()
            .get(key, &state.gc.string_arena)
    } else {
        method
    };
    state.push(val);
    Ok(1)
}
fn newindex(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let key = stack_val(state, 2);
    let value = stack_val(state, 3);
    state
        .gc
        .tables
        .get_mut(fields)
        .unwrap()
        .raw_set(key, value, &state.gc.string_arena)?;
    state.gc.barrier_back(fields);
    Ok(0)
}
fn finalize(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    {
        let mut sim = sim_mut(state)?;
        sim.gameplay.timed_signal_maps.remove(&id);
    }

    Ok(0)
}

fn cancel_all_signals(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let mut sim = sim_mut(state)?;
    map_state(state, &mut sim, id)?.signals.clear();
    Ok(0)
}

fn cancel_signal(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let key = signal_key(state, 2)?;
    let mut sim = sim_mut(state)?;
    map_state(state, &mut sim, id)?.signals.remove(&key);
    Ok(0)
}

fn get_next_signal(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let next = {
        let mut sim = sim_mut(state)?;
        map_state(state, &mut sim, id)?
            .signals
            .iter()
            .min_by(|left, right| {
                left.1
                    .time
                    .total_cmp(&right.1.time)
                    .then_with(|| left.0.cmp(right.0))
            })
            .map(|(key, deadline)| (*key, deadline.time))
    };
    if let Some((key, time)) = next {
        state.push(Val::Num(key as f64));
        state.push(Val::Num(time));
        Ok(2)
    } else {
        state.push(Val::Nil);
        Ok(1)
    }
}

fn get_signal_count(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let count = {
        let mut sim = sim_mut(state)?;
        map_state(state, &mut sim, id)?.signals.len()
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_signal_time(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let key = signal_key(state, 2)?;
    let time = {
        let mut sim = sim_mut(state)?;
        map_state(state, &mut sim, id)?
            .signals
            .get(&key)
            .map(|deadline| deadline.time)
    };
    state.push(time.map_or(Val::Nil, Val::Num));
    Ok(1)
}

fn has_signal(state: &mut LuaState) -> LuaResult<u32> {
    let id = map_id(state)?;
    let key = signal_key(state, 2)?;
    let present = {
        let mut sim = sim_mut(state)?;
        map_state(state, &mut sim, id)?.signals.contains_key(&key)
    };
    state.push(Val::Bool(present));
    Ok(1)
}

fn signal_after(state: &mut LuaState) -> LuaResult<u32> {
    let mut deadline = signal_time(state, 3)?;
    let now = sim_mut(state)?.clock.seconds();
    deadline.time += now;
    signal_at_values(state, signal_key(state, 2)?, deadline)
}

fn signal_at(state: &mut LuaState) -> LuaResult<u32> {
    signal_at_values(state, signal_key(state, 2)?, signal_time(state, 3)?)
}

fn signal_at_values(state: &mut LuaState, key: i64, deadline: SignalDeadline) -> LuaResult<u32> {
    let id = map_id(state)?;
    let mut sim = sim_mut(state)?;
    map_state(state, &mut sim, id)?
        .signals
        .insert(key, deadline);
    Ok(0)
}

pub(crate) fn take_due_signals(state: &mut crate::SimState) -> Vec<DueTimedSignal> {
    let now = state.clock.seconds();
    let mut due = Vec::new();
    for (id, map) in &mut state.gameplay.timed_signal_maps {
        let keys: Vec<_> = map
            .signals
            .iter()
            .filter_map(|(key, deadline)| (deadline.time <= now).then_some(*key))
            .collect();
        for key in keys {
            map.signals.remove(&key);
            due.push(DueTimedSignal { id: *id, key });
        }
    }
    due
}

pub(super) fn advance(state: &mut LuaState) -> LuaResult<()> {
    let signals = take_due_signals(&mut *sim_mut(state)?);
    let Val::Table(handles) = registry_get(state, "timed_signal.handles") else {
        return Ok(());
    };
    for signal in signals {
        let Val::Userdata(id) = table_get_num(state, handles, signal.id as f64) else {
            continue;
        };
        if let Some(env) = state.gc.userdata.get(id).and_then(|u| u.env()) {
            let f = table_get_static(state, Val::Table(env), "callback");
            call_function_state(state, f, &[Val::Num(signal.key as f64)])?;
        }
    }
    Ok(())
}
