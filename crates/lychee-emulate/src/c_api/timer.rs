// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).

use crate::{
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::{methods::*, sim},
};
use lychee_lua_vm::{
    LuaResult, Val, runtime_error,
    vm::{state::LuaState, value::Userdata},
};
pub(crate) mod function_containers;
pub(super) mod timed_signal;

const PENDING: &str = "timers.pending";
const METATABLE: &str = "timers.metatable";
struct Timer {
    due: f64,
    delay: f64,
    remaining: Option<u32>,
    after: bool,
    cancelled: bool,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    function_containers::register(state)?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_Timer",
            &[("NewTimedSignalMap", timed_signal::new_timed_signal_map)],
        )?;
    }
    let Val::Table(mt) = create_table(state) else {
        unreachable!()
    };
    registry_set(state, METATABLE, Val::Table(mt));
    table_set_rust_fn_static(state, mt, "Cancel", cancel)?;
    table_set_rust_fn_static(state, mt, "IsCancelled", is_cancelled)?;
    table_set_static(state, Val::Table(mt), "__index", Val::Table(mt));
    table_set_static(state, Val::Table(mt), "__metatable", Val::Bool(false));
    super::register_namespace(
        state,
        "C_Timer",
        &[
            ("After", |s| schedule(s, true, Some(1))),
            ("NewTimer", |s| schedule(s, false, Some(1))),
            ("NewTicker", |s| {
                let count = Option::<u32>::from_stack(s, 3)?;
                schedule(s, false, count)
            }),
        ],
    )
}
fn schedule(state: &mut LuaState, after: bool, remaining: Option<u32>) -> LuaResult<u32> {
    let delay = f64::from_stack(state, 1)?;
    let callback = stack_val(state, 2);
    enqueue(state, delay, callback, after, remaining)
}
pub(super) fn next_frame(
    state: &mut LuaState,
    func: lychee_lua_vm::RustFn,
    name: &'static str,
) -> LuaResult<()> {
    use lychee_lua_vm::vm::closure::{Closure, RustClosure};
    let callback = Val::Function(
        state
            .gc
            .alloc_closure(Closure::Rust(RustClosure::new(func, name))),
    );
    enqueue(state, 0., callback, true, Some(1))?;
    Ok(())
}
fn enqueue(
    state: &mut LuaState,
    delay: f64,
    callback: Val,
    after: bool,
    remaining: Option<u32>,
) -> LuaResult<u32> {
    if !delay.is_finite() || delay < 0. {
        return Err(runtime_error("invalid timer delay"));
    }
    let container = function_containers::function_container_data(state, callback);
    if !matches!(callback, Val::Function(_)) && container.is_none() {
        return Err(runtime_error("expected timer callback"));
    }
    let due = sim(state)?.clock.seconds() + delay;
    let Val::Table(mt) = registry_get(state, METATABLE) else {
        return Err(runtime_error("missing timer metatable"));
    };
    let mut timer = Userdata::with_metatable(
        Box::new(Timer {
            due,
            delay,
            remaining,
            after,
            cancelled: false,
        }),
        mt,
    );
    let Val::Table(env) = create_table_with_fields(state, &[("callback", callback)]) else {
        unreachable!()
    };
    timer.set_env(Some(env));
    let handle = Val::Userdata(state.gc.alloc_userdata(timer));
    let queue = registry_table_or_create(state, PENDING);
    crate::lua_api::sim_mut(state)?.pending_timers = true;
    add(state, queue, handle);
    if let Some((_, backing, _)) = container {
        let mut handles = table_get_static(state, backing, "_timerHandles");
        if handles.is_nil() {
            handles = create_table(state);
            table_set_static(state, backing, "_timerHandles", handles);
        }
        add(state, handles, handle);
    }
    if after {
        Ok(0)
    } else {
        handle.into_stack(state)
    }
}
fn add(state: &mut LuaState, queue: Val, handle: Val) {
    if let Val::Table(t) = queue {
        let length = state.gc.tables.get(t).unwrap().len(&state.gc.string_arena);
        table_set_num(state, t, (length + 1) as f64, handle);
    }
}
fn timer(state: &mut LuaState, handle: Val) -> LuaResult<&mut Timer> {
    let Val::Userdata(id) = handle else {
        return Err(runtime_error("expected timer"));
    };
    state
        .gc
        .userdata
        .get_mut(id)
        .and_then(|v| v.downcast_mut())
        .ok_or_else(|| runtime_error("expected timer"))
}
fn cancel(state: &mut LuaState) -> LuaResult<u32> {
    timer(state, stack_val(state, 1))?.cancelled = true;
    Ok(0)
}
fn is_cancelled(state: &mut LuaState) -> LuaResult<u32> {
    let cancelled = timer(state, stack_val(state, 1))?.cancelled;
    cancelled.into_stack(state)
}
pub(crate) fn advance(state: &mut LuaState) -> LuaResult<()> {
    timed_signal::advance(state)?;
    let Val::Table(active) = registry_get(state, PENDING) else {
        return Ok(());
    };
    let top = state.top;
    state.push(Val::Table(active));
    let pending = create_table(state);
    registry_set(state, PENDING, pending);
    let now = sim(state)?.clock.seconds();
    let mut failure = None;
    for index in 1.. {
        let handle = table_get_num(state, active, index as f64);
        let Val::Userdata(id) = handle else { break };
        let t = timer(state, handle)?;
        if t.cancelled {
            continue;
        }
        if t.due > now {
            add(state, pending, handle);
            continue;
        }
        let after = t.after;
        t.due += t.delay;
        t.remaining = t.remaining.map(|n| n.saturating_sub(1));
        let env = state.gc.userdata.get(id).and_then(|u| u.env()).unwrap();
        let callback = table_get_static(state, Val::Table(env), "callback");
        let result = if let Some((_, backing, invoke)) =
            function_containers::function_container_data(state, callback)
        {
            if table_get_static(state, backing, "_cancelled") == Val::Bool(true) {
                continue;
            }
            if after {
                call_function_state(state, invoke, &[])
            } else {
                call_function_state(state, invoke, &[handle])
            }
        } else if after {
            call_function_state(state, callback, &[])
        } else {
            call_function_state(state, callback, &[handle])
        };
        if let Err(error) =
            crate::lua_api::frame::report_callback(state, "C_Timer callback", result.map(|_| ()))
        {
            failure.get_or_insert(error);
        }
        let t = timer(state, handle)?;
        if !t.cancelled && t.remaining != Some(0) {
            add(state, pending, handle);
        }
    }
    if let Val::Table(queue) = pending {
        crate::lua_api::sim_mut(state)?.pending_timers = !table_get_num(state, queue, 1.).is_nil();
    }
    state.top = top;
    failure.map_or(Ok(()), Err)
}
