//! WoW taint tracking API functions.
//!
//! Implements Blizzard's security/taint system: per-call-frame taint tags,
//! per-table-slot taint metadata, and the debug/security API functions.

use crate::error::{LuaResult, runtime_error};
use crate::vm::callinfo::LUA_MULTRET;
use crate::vm::closure::{Closure, RustClosure};
use crate::vm::gc::arena::GcRef;
use crate::vm::state::LuaState;
use crate::vm::table::Table;
use crate::vm::value::Val;

const CLOSURE_TAINT_KEY: &str = "__closure_taint";

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

/// Register all taint API functions on the Lua state.
pub fn register_taint_api(state: &mut LuaState) -> LuaResult<()> {
    register_debug_functions(state)?;
    register_global_functions(state)?;
    Ok(())
}

fn ensure_runtime_tables(state: &LuaState) -> LuaResult<()> {
    state
        .gc
        .tables
        .get(state.global)
        .ok_or_else(|| runtime_error("global table missing"))?;
    state
        .gc
        .tables
        .get(state.registry)
        .ok_or_else(|| runtime_error("registry table missing"))?;
    Ok(())
}

fn decode_taint_name(state: &LuaState, value: Val) -> Option<String> {
    let Val::Str(string_ref) = value else {
        return None;
    };

    state
        .gc
        .string_arena
        .get(string_ref)
        .map(|lua_string| String::from_utf8_lossy(lua_string.data()).into_owned())
}

fn numeric_slot_index(value: f64) -> Option<i64> {
    if !value.is_finite() {
        return None;
    }

    let whole = value.trunc();
    if (value - whole).abs() > f64::EPSILON {
        return None;
    }

    format!("{whole:.0}").parse().ok()
}

fn register_debug_functions(state: &mut LuaState) -> LuaResult<()> {
    let debug_key = state.gc.intern_string_static(b"debug");
    let debug_table = {
        let global = state
            .gc
            .tables
            .get(state.global)
            .ok_or_else(|| runtime_error("global table missing"))?;
        match global.get_str(debug_key, &state.gc.string_arena) {
            Val::Table(t) => t,
            _ => return Ok(()), // debug lib not loaded
        }
    };
    set_fn(state, debug_table, "isglobalindex", isglobalindex)?;
    set_fn(state, debug_table, "setobjecttaint", setobjecttaint)?;
    set_fn(state, debug_table, "getstacktaint", getstacktaint)?;
    set_fn(state, debug_table, "setstacktaint", setstacktaint)?;
    set_fn(state, debug_table, "settaintmode", settaintmode)?;
    Ok(())
}

fn register_global_functions(state: &mut LuaState) -> LuaResult<()> {
    set_global_fn(state, "issecure", issecure)?;
    set_global_fn(state, "issecurevariable", issecurevariable)?;
    set_global_fn(state, "securecall", securecall)?;
    set_global_fn(state, "securecallfunction", securecall)?; // alias
    set_global_fn(state, "forceinsecure", forceinsecure)?;
    set_global_fn(state, "hooksecurefunc", hooksecurefunc)?;
    set_global_fn(state, "secureexecuterange", secureexecuterange)?;
    Ok(())
}

fn set_fn(
    state: &mut LuaState,
    table: crate::vm::gc::arena::GcRef<Table>,
    name: &str,
    func: fn(&mut LuaState) -> LuaResult<u32>,
) -> LuaResult<()> {
    let key = state.gc.intern_string(name.as_bytes());
    let closure = Closure::Rust(RustClosure::new(func, name));
    let closure_ref = state.gc.alloc_closure(closure);
    if let Some(t) = state.gc.tables.get_mut(table) {
        t.raw_set(
            Val::Str(key),
            Val::Function(closure_ref),
            &state.gc.string_arena,
        )?;
    }
    Ok(())
}

fn set_global_fn(
    state: &mut LuaState,
    name: &str,
    func: fn(&mut LuaState) -> LuaResult<u32>,
) -> LuaResult<()> {
    let key = state.gc.intern_string(name.as_bytes());
    let closure = Closure::Rust(RustClosure::new(func, name));
    let closure_ref = state.gc.alloc_closure(closure);
    if let Some(g) = state.gc.tables.get_mut(state.global) {
        g.raw_set(
            Val::Str(key),
            Val::Function(closure_ref),
            &state.gc.string_arena,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// debug.isglobalindex()
// ---------------------------------------------------------------------------

fn isglobalindex(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(state.is_syntactic_global_lookup()));
    Ok(1)
}

// ---------------------------------------------------------------------------
// debug.setobjecttaint(func, taint)
// ---------------------------------------------------------------------------

fn setobjecttaint(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    let func_val = state.stack_get(state.base);
    let taint_val = state.stack_get(state.base + 1);

    let Val::Function(cl_ref) = func_val else {
        return Ok(0);
    };

    let name = decode_taint_name(state, taint_val);
    set_closure_taint(state, cl_ref, name.as_deref())?;
    Ok(0)
}

/// Set or clear a closure's taint without invoking Lua code.
///
/// The closure must still be alive. A stamp does not keep it alive during GC.
pub fn set_closure_taint(
    state: &mut LuaState,
    closure: GcRef<Closure>,
    taint: Option<&str>,
) -> LuaResult<()> {
    if state.gc.closures.get(closure).is_none() {
        return Err(runtime_error("closure has been collected"));
    }
    let table = get_or_create_closure_taint_table(state)?;
    let value = taint.map_or(Val::Nil, |name| {
        Val::Str(state.gc.intern_string(name.as_bytes()))
    });
    state
        .gc
        .tables
        .get_mut(table)
        .ok_or_else(|| runtime_error("closure taint table missing"))?
        .raw_set(Val::Function(closure), value, &state.gc.string_arena)?;
    state.gc.barrier_back(table);
    Ok(())
}

/// Read a live closure's stamp without creating registry state.
pub fn get_closure_taint(state: &mut LuaState, closure: GcRef<Closure>) -> Option<String> {
    state.gc.closures.get(closure)?;
    let key = state.gc.intern_string_static(CLOSURE_TAINT_KEY.as_bytes());
    let registry = state.gc.tables.get(state.registry)?;
    let Val::Table(stamps) = registry.get_str(key, &state.gc.string_arena) else {
        return None;
    };
    let value = state
        .gc
        .tables
        .get(stamps)?
        .get(Val::Function(closure), &state.gc.string_arena);
    decode_taint_name(state, value)
}

/// Read the existing closure stamp during calls.
pub(crate) fn closure_taint(state: &mut LuaState, closure: GcRef<Closure>) -> Option<String> {
    get_closure_taint(state, closure)
}

fn get_or_create_closure_taint_table(state: &mut LuaState) -> LuaResult<GcRef<Table>> {
    let key = state.gc.intern_string_static(CLOSURE_TAINT_KEY.as_bytes());
    if let Some(reg) = state.gc.tables.get(state.registry)
        && let Val::Table(t) = reg.get_str(key, &state.gc.string_arena)
    {
        return Ok(t);
    }
    let new_table = create_weak_closure_taint_table(state)?;
    state
        .gc
        .tables
        .get_mut(state.registry)
        .ok_or_else(|| runtime_error("registry table missing"))?
        .raw_set(Val::Str(key), Val::Table(new_table), &state.gc.string_arena)?;
    state.gc.barrier_back(state.registry);
    Ok(new_table)
}

fn create_weak_closure_taint_table(state: &mut LuaState) -> LuaResult<GcRef<Table>> {
    let mode_key = state.gc.intern_string_static(b"__mode");
    let weak_keys = state.gc.intern_string_static(b"k");
    let metatable = state.gc.alloc_table(Table::new());
    state
        .gc
        .tables
        .get_mut(metatable)
        .ok_or_else(|| runtime_error("closure taint metatable missing"))?
        .raw_set(
            Val::Str(mode_key),
            Val::Str(weak_keys),
            &state.gc.string_arena,
        )?;
    let new_table = state.gc.alloc_table(Table::new());
    state
        .gc
        .tables
        .get_mut(new_table)
        .ok_or_else(|| runtime_error("closure taint table missing"))?
        .set_metatable(Some(metatable));
    Ok(new_table)
}

// ---------------------------------------------------------------------------
// debug.getstacktaint()
// ---------------------------------------------------------------------------

fn getstacktaint(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    // Report the deepest taint visible to the caller — matches the Elune
    // `L->stacktaint` semantics where taint persists across calls. Our
    // per-CI storage requires walking the stack to find it.
    let taint = (0..=state.ci)
        .rev()
        .filter_map(|depth| state.call_stack.get(depth))
        .find_map(|ci| ci.taint.as_ref());
    match taint {
        Some(name) => {
            let s = state.gc.intern_string(name.as_bytes());
            state.push(Val::Str(s));
            Ok(1)
        }
        None => Ok(0),
    }
}

// ---------------------------------------------------------------------------
// debug.setstacktaint(taint)
// ---------------------------------------------------------------------------

fn setstacktaint(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    let val = state.stack_get(state.base);
    let taint = match val {
        Val::Str(_) => decode_taint_name(state, val),
        _ => None,
    };
    // Apply the taint to the CALLER's CallInfo, not our own. Elune keeps
    // taint on a single per-thread slot (`L->stacktaint`) that persists
    // across the call; rilua uses per-CI storage, so the equivalent
    // "persist past this call" behavior requires writing to the frame
    // that will keep executing after setstacktaint returns.
    let target = state.ci.checked_sub(1).unwrap_or(state.ci);
    if let Some(ci) = state.call_stack.get_mut(target) {
        ci.taint = taint;
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// debug.settaintmode(mode)
// ---------------------------------------------------------------------------

fn settaintmode(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    let val = state.stack_get(state.base);
    state.taint_mode = !matches!(val, Val::Nil | Val::Bool(false) | Val::Num(0.0));
    Ok(0)
}

// ---------------------------------------------------------------------------
// issecure()
// ---------------------------------------------------------------------------

fn issecure(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    // Walk the live call stack (0..=ci) and report secure only when every
    // frame is clean. Rilua stores taint per-CallInfo and doesn't auto-
    // propagate it through `CallInfo::new`, so checking just the current
    // frame would miss a tainted caller.
    let secure = crate::api::state_is_secure(state);
    state.push(Val::Bool(secure));
    Ok(1)
}

// ---------------------------------------------------------------------------
// issecurevariable(table, key)
// ---------------------------------------------------------------------------

fn issecurevariable(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    let table_val = state.stack_get(state.base);
    let key_val = state.stack_get(state.base + 1);

    let Val::Table(table_ref) = table_val else {
        state.push(Val::Bool(true));
        return Ok(1);
    };

    let taint = match key_val {
        Val::Str(s) => {
            let bytes = state.gc.string_arena.get(s).map(|ls| ls.data().to_vec());
            bytes.and_then(|b| {
                state
                    .gc
                    .tables
                    .get(table_ref)
                    .and_then(|t| t.get_slot_taint_str(&b).map(str::to_string))
            })
        }
        Val::Num(n) => numeric_slot_index(n).and_then(|index| {
            state
                .gc
                .tables
                .get(table_ref)
                .and_then(|t| t.get_slot_taint_int(index).map(str::to_string))
        }),
        _ => None,
    };

    match taint {
        None => {
            state.push(Val::Bool(true));
            Ok(1)
        }
        Some(addon_name) => {
            let s = state.gc.intern_string(addon_name.as_bytes());
            state.push(Val::Bool(false));
            state.push(Val::Str(s));
            Ok(2)
        }
    }
}

// ---------------------------------------------------------------------------
// securecall(func, ...)
// ---------------------------------------------------------------------------

fn securecall(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    if state.base >= state.top {
        return Ok(0);
    }

    // Security queries inspect ancestors, so suspend the entire caller chain.
    // The callee still receives its own closure stamp through precall.
    let saved_taints: Vec<_> = state.call_stack[..=state.ci]
        .iter_mut()
        .map(|frame| frame.taint.take())
        .collect();

    let func_pos = state.base;
    let result = state.call_function(func_pos, LUA_MULTRET);
    let n_results = state.top.saturating_sub(func_pos) as u32;

    for (frame, taint) in state.call_stack.iter_mut().zip(saved_taints) {
        frame.taint = taint;
    }

    result?;
    Ok(n_results)
}

/// Call the function at `func_idx` with `taint` as the only visible stack taint.
///
/// Caller frames are suspended for the call, as in `securecall`, so
/// `issecure()` and `debug.getstacktaint()` inside the callee report `taint`
/// (`None` = secure). The callee frame receives `taint` instead of its closure
/// stamp; the stamp is not modified, so the call is reentrant. Caller taints
/// are restored on success and on error.
pub fn call_with_stack_taint(
    state: &mut LuaState,
    func_idx: usize,
    num_results: i32,
    taint: Option<String>,
) -> LuaResult<()> {
    let saved_taints: Vec<_> = state.call_stack[..=state.ci]
        .iter_mut()
        .map(|frame| frame.taint.take())
        .collect();
    let result = state.call_function_with_taint(func_idx, num_results, taint);
    for (frame, taint) in state.call_stack.iter_mut().zip(saved_taints) {
        frame.taint = taint;
    }
    result
}

// ---------------------------------------------------------------------------
// forceinsecure()
// ---------------------------------------------------------------------------

fn forceinsecure(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    if let Some(ci) = state.call_stack.get_mut(state.ci) {
        ci.taint = Some(String::new());
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// hooksecurefunc(table_or_name, name_or_hook, hook?)
// ---------------------------------------------------------------------------

fn hooksecurefunc(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    // TODO: full implementation needs wrapping original + hook
    // For now, no-op stub matching WoW's permissive behavior
    Ok(0)
}

// ---------------------------------------------------------------------------
// secureexecuterange(table, callback, ...)
// ---------------------------------------------------------------------------

fn secureexecuterange(state: &mut LuaState) -> LuaResult<u32> {
    ensure_runtime_tables(state)?;
    let table = state.stack_get(state.base);
    let callback = state.stack_get(state.base + 1);
    let (Val::Table(table_ref), Val::Function(_)) = (table, callback) else {
        return Ok(0);
    };

    let extra_args = (state.base + 2..state.top)
        .map(|idx| state.stack_get(idx))
        .collect::<Vec<_>>();
    let entries = collect_secure_range_entries(state, table_ref)?;

    for (key, value) in entries {
        let mut args = Vec::with_capacity(2 + extra_args.len());
        args.push(key);
        args.push(value);
        args.extend(extra_args.iter().copied());
        let _ = call_secure_range_callback(state, callback, &args);
    }

    Ok(0)
}

fn collect_secure_range_entries(
    state: &LuaState,
    table_ref: crate::vm::gc::arena::GcRef<Table>,
) -> LuaResult<Vec<(Val, Val)>> {
    crate::table_security::check_table_access(
        state,
        table_ref,
        None,
        crate::table_security::TableAccess::Iterate,
    )?;
    let table = state
        .gc
        .tables
        .get(table_ref)
        .ok_or_else(|| runtime_error("secureexecuterange table missing"))?;
    let mut entries = Vec::new();
    let mut array_prefix_len = 0;

    for (index, value) in table.array_slice().iter().copied().enumerate() {
        if value.is_nil() {
            break;
        }

        let key = Val::Num((index + 1) as f64);
        entries.push((key, value));
        array_prefix_len = index + 1;
    }

    let mut previous_key = Val::Nil;
    while let Some((key, value)) = table.next(previous_key, &state.gc.string_arena)? {
        if !is_array_prefix_key(key, array_prefix_len) {
            entries.push((key, value));
        }
        previous_key = key;
    }

    Ok(entries)
}

fn is_array_prefix_key(key: Val, prefix_len: usize) -> bool {
    let Val::Num(number) = key else {
        return false;
    };

    let Some(index) = numeric_slot_index(number) else {
        return false;
    };

    index >= 1 && index <= prefix_len as i64
}

fn call_secure_range_callback(state: &mut LuaState, callback: Val, args: &[Val]) -> LuaResult<()> {
    let call_base = state.top;
    let saved_base = state.base;
    let saved_ci = state.ci;
    let saved_n_ccalls = state.n_ccalls;
    let saved_call_depth = state.call_depth;
    let saved_taint = state
        .call_stack
        .get(state.ci)
        .and_then(|ci| ci.taint.clone());

    state.ensure_stack(1 + args.len());
    state.stack_set(call_base, callback);
    for (offset, arg) in args.iter().copied().enumerate() {
        state.stack_set(call_base + 1 + offset, arg);
    }
    state.top = call_base + 1 + args.len();

    if let Some(ci) = state.call_stack.get_mut(state.ci) {
        ci.taint = None;
    }

    let result = state.call_function(call_base, 0);
    if result.is_err() {
        state.ci = saved_ci;
        state.base = saved_base;
        state.n_ccalls = saved_n_ccalls;
        state.call_depth = saved_call_depth;
        if state.ci < crate::vm::state::MAXCALLS {
            state.ci_overflow = false;
        }
        state.close_upvalues(call_base);
        state.error_object = None;
    }

    state.top = call_base;
    if let Some(ci) = state.call_stack.get_mut(state.ci) {
        ci.taint = saved_taint;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::stdlib::{StdLib, open_libs_selective};
    use crate::{Lua, LuaApiMut};

    fn new_state_with_taint_api() -> LuaState {
        let mut state = LuaState::new();
        open_libs_selective(&mut state, StdLib::BASE | StdLib::DEBUG)
            .expect("failed to open stdlib with taint api");
        state
    }

    fn string_val(state: &mut LuaState, value: &str) -> Val {
        Val::Str(state.gc.intern_string(value.as_bytes()))
    }

    fn decode_string(state: &LuaState, value: Val) -> String {
        match value {
            Val::Str(string_ref) => state
                .gc
                .string_arena
                .get(string_ref)
                .map(|s| String::from_utf8_lossy(s.data()).into_owned())
                .expect("missing string ref"),
            other => panic!("expected string, got {other:?}"),
        }
    }

    fn set_args(state: &mut LuaState, args: &[Val]) {
        state.base = 0;
        state.call_stack[state.ci].base = 0;
        state.top = 0;
        state.ensure_stack(args.len());
        for (idx, arg) in args.iter().enumerate() {
            state.stack_set(idx, *arg);
        }
        state.top = args.len();
    }

    fn assert_table_has_function(
        state: &mut LuaState,
        table_ref: crate::vm::gc::arena::GcRef<Table>,
        name: &str,
    ) {
        let key = state.gc.intern_string(name.as_bytes());
        let table = state.gc.tables.get(table_ref).expect("missing table");
        assert!(
            matches!(
                table.get(Val::Str(key), &state.gc.string_arena),
                Val::Function(_)
            ),
            "expected {name} to be a function"
        );
    }

    fn noop_callback(_state: &mut LuaState) -> LuaResult<u32> {
        Ok(0)
    }

    fn count_args_callback(state: &mut LuaState) -> LuaResult<u32> {
        let nargs = state.top.saturating_sub(state.base);
        state.push(Val::Num(nargs as f64));
        Ok(1)
    }

    fn sum_secure_range_callback(state: &mut LuaState) -> LuaResult<u32> {
        if state.call_stack[state.ci].taint.is_some() {
            return Err(runtime_error("secureexecuterange callback was tainted"));
        }

        let value = state.stack_get(state.base + 1);
        let Val::Num(amount) = value else {
            return Err(runtime_error(
                "secureexecuterange callback expected number value",
            ));
        };

        let total_key = state.gc.intern_string_static(b"secure_range_total");
        let previous_total = state
            .gc
            .tables
            .get(state.global)
            .map(|global| global.get(Val::Str(total_key), &state.gc.string_arena))
            .unwrap_or(Val::Nil);
        let previous_total = match previous_total {
            Val::Num(total) => total,
            _ => 0.0,
        };

        state
            .gc
            .tables
            .get_mut(state.global)
            .expect("missing global table")
            .raw_set(
                Val::Str(total_key),
                Val::Num(previous_total + amount),
                &state.gc.string_arena,
            )?;

        if matches!(state.stack_get(state.base), Val::Num(1.0)) {
            return Err(runtime_error("keep going"));
        }

        Ok(0)
    }

    #[test]
    fn open_libs_selective_registers_taint_api() {
        let mut state = new_state_with_taint_api();
        let global_ref = state.global;
        assert_table_has_function(&mut state, global_ref, "issecure");
        assert_table_has_function(&mut state, global_ref, "issecurevariable");
        assert_table_has_function(&mut state, global_ref, "securecall");
        assert_table_has_function(&mut state, global_ref, "securecallfunction");
        assert_table_has_function(&mut state, global_ref, "forceinsecure");
        assert_table_has_function(&mut state, global_ref, "hooksecurefunc");
        assert_table_has_function(&mut state, global_ref, "secureexecuterange");

        let debug_key = state.gc.intern_string_static(b"debug");
        let debug_table_ref = match state
            .gc
            .tables
            .get(state.global)
            .expect("missing global table")
            .get(Val::Str(debug_key), &state.gc.string_arena)
        {
            Val::Table(table_ref) => table_ref,
            other => panic!("expected debug table, got {other:?}"),
        };

        assert_table_has_function(&mut state, debug_table_ref, "setobjecttaint");
        assert_table_has_function(&mut state, debug_table_ref, "getstacktaint");
        assert_table_has_function(&mut state, debug_table_ref, "setstacktaint");
        assert_table_has_function(&mut state, debug_table_ref, "settaintmode");
    }

    #[test]
    fn stack_taint_round_trips_and_updates_issecure() {
        let mut state = new_state_with_taint_api();

        let addon = string_val(&mut state, "MyAddon");
        set_args(&mut state, &[addon]);
        assert_eq!(setstacktaint(&mut state).expect("setstacktaint failed"), 0);
        assert_eq!(state.call_stack[state.ci].taint.as_deref(), Some("MyAddon"));

        set_args(&mut state, &[]);
        let result_start = state.top;
        assert_eq!(getstacktaint(&mut state).expect("getstacktaint failed"), 1);
        assert_eq!(
            decode_string(&state, state.stack_get(result_start)),
            "MyAddon"
        );

        set_args(&mut state, &[]);
        let result_start = state.top;
        assert_eq!(issecure(&mut state).expect("issecure failed"), 1);
        assert_eq!(state.stack_get(result_start), Val::Bool(false));

        set_args(&mut state, &[Val::Nil]);
        assert_eq!(setstacktaint(&mut state).expect("clear taint failed"), 0);
        assert_eq!(state.call_stack[state.ci].taint, None);

        set_args(&mut state, &[]);
        assert_eq!(getstacktaint(&mut state).expect("getstacktaint failed"), 0);

        set_args(&mut state, &[]);
        let result_start = state.top;
        assert_eq!(issecure(&mut state).expect("issecure failed"), 1);
        assert_eq!(state.stack_get(result_start), Val::Bool(true));
    }

    #[test]
    fn settaintmode_toggles_falsey_and_truthy_values() {
        let mut state = new_state_with_taint_api();

        set_args(&mut state, &[Val::Bool(false)]);
        assert_eq!(settaintmode(&mut state).expect("settaintmode failed"), 0);
        assert!(!state.taint_mode);

        set_args(&mut state, &[Val::Num(0.0)]);
        assert_eq!(settaintmode(&mut state).expect("settaintmode failed"), 0);
        assert!(!state.taint_mode);

        let addon = string_val(&mut state, "enabled");
        set_args(&mut state, &[addon]);
        assert_eq!(settaintmode(&mut state).expect("settaintmode failed"), 0);
        assert!(state.taint_mode);
    }

    #[test]
    fn issecurevariable_reports_tainted_slots() {
        let mut state = new_state_with_taint_api();
        let table_ref = state.gc.alloc_table(Table::new());
        {
            let table = state.gc.tables.get_mut(table_ref).expect("missing table");
            table.set_slot_taint_str(b"foo", "AddonA");
            table.set_slot_taint_int(7, "AddonB");
        }

        let foo = string_val(&mut state, "foo");
        set_args(&mut state, &[Val::Table(table_ref), foo]);
        let result_start = state.top;
        assert_eq!(
            issecurevariable(&mut state).expect("issecurevariable failed"),
            2
        );
        assert_eq!(state.stack_get(result_start), Val::Bool(false));
        assert_eq!(
            decode_string(&state, state.stack_get(result_start + 1)),
            "AddonA"
        );

        set_args(&mut state, &[Val::Table(table_ref), Val::Num(7.0)]);
        let result_start = state.top;
        assert_eq!(
            issecurevariable(&mut state).expect("issecurevariable failed"),
            2
        );
        assert_eq!(state.stack_get(result_start), Val::Bool(false));
        assert_eq!(
            decode_string(&state, state.stack_get(result_start + 1)),
            "AddonB"
        );

        let bar = string_val(&mut state, "bar");
        set_args(&mut state, &[Val::Table(table_ref), bar]);
        let result_start = state.top;
        assert_eq!(
            issecurevariable(&mut state).expect("issecurevariable failed"),
            1
        );
        assert_eq!(state.stack_get(result_start), Val::Bool(true));
    }

    fn call_secure_with_explicit_taint(state: &mut LuaState) -> LuaResult<u32> {
        let func_idx = state.base;
        call_with_stack_taint(state, func_idx, LUA_MULTRET, None)?;
        Ok(state.top.saturating_sub(func_idx) as u32)
    }

    #[test]
    fn call_with_stack_taint_overrides_stamp_for_one_reentrant_call() {
        let mut lua = Lua::new().expect("failed to create Lua state");
        LuaApiMut::register_function(&mut lua, "callsecure", call_secure_with_explicit_taint)
            .expect("register callsecure");
        lua.exec(
            r#"
            local function probe(depth)
                local secure, taint = issecure(), debug.getstacktaint()
                if depth > 0 then
                    local nestedSecure, nestedTaint = probe(depth - 1)
                    return secure, taint, nestedSecure, nestedTaint
                end
                return secure, taint
            end
            debug.setobjecttaint(probe, "OwnerAddon")
            local function failing() error("boom") end
            local function caller()
                local secure, taint, nestedSecure, nestedTaint = callsecure(probe, 1)
                _secure, _taint = secure, taint
                _nestedSecure, _nestedTaint = nestedSecure, nestedTaint
                _afterCallTaint = debug.getstacktaint()
                _okFailing, _failingMessage = pcall(callsecure, failing)
                _afterErrorTaint = debug.getstacktaint()
                _directSecure, _directTaint = probe(0)
            end
            debug.setobjecttaint(caller, "CallerAddon")
            caller()
            "#,
        )
        .expect("explicit taint call script should execute");

        let secure: bool = lua.global("_secure").expect("secure flag");
        let taint: Option<String> = lua.global("_taint").expect("taint");
        let nested_secure: bool = lua.global("_nestedSecure").expect("nested secure flag");
        let nested_taint: String = lua.global("_nestedTaint").expect("nested taint");
        let after_call: String = lua.global("_afterCallTaint").expect("after call taint");
        let ok_failing: bool = lua.global("_okFailing").expect("pcall status");
        let failing_message: String = lua.global("_failingMessage").expect("error message");
        let after_error: String = lua.global("_afterErrorTaint").expect("after error taint");
        let direct_secure: bool = lua.global("_directSecure").expect("direct secure flag");
        let direct_taint: String = lua.global("_directTaint").expect("direct taint");

        assert!(
            secure,
            "explicit secure call must hide caller and stamp taint"
        );
        assert_eq!(taint, None);
        assert!(!nested_secure, "recursive call keeps the closure stamp");
        assert_eq!(nested_taint, "OwnerAddon");
        assert_eq!(after_call, "CallerAddon");
        assert!(!ok_failing);
        assert!(failing_message.ends_with("boom"), "{failing_message}");
        assert_eq!(after_error, "CallerAddon");
        assert!(!direct_secure, "closure stamp must not be modified");
        assert_eq!(direct_taint, "OwnerAddon");
    }

    #[test]
    fn reading_tainted_global_taints_lua_execution_path() {
        let mut lua = Lua::new().expect("failed to create Lua state");
        lua.state_mut().taint_mode = true;

        lua.exec(
            r#"
            debug.setstacktaint("AddonA")
            TaintedHelper = function()
                _calleeSecure = issecure()
                _calleeTaint = debug.getstacktaint()
            end
            _slotSecure, _slotOwner = issecurevariable(_G, "TaintedHelper")

            debug.setstacktaint(nil)
            _beforeSecure = issecure()
            TaintedHelper()
            _afterSecure = issecure()
            "#,
        )
        .expect("taint propagation script should execute");

        let slot_secure: bool = lua.global("_slotSecure").expect("slot secure flag");
        let slot_owner: String = lua.global("_slotOwner").expect("slot owner");
        let before_secure: bool = lua.global("_beforeSecure").expect("before secure flag");
        let callee_secure: bool = lua.global("_calleeSecure").expect("callee secure flag");
        let callee_taint: String = lua.global("_calleeTaint").expect("callee taint");
        let after_secure: bool = lua.global("_afterSecure").expect("after secure flag");

        assert!(!slot_secure);
        assert_eq!(slot_owner, "AddonA");
        assert!(before_secure);
        assert!(!callee_secure);
        assert_eq!(callee_taint, "AddonA");
        assert!(!after_secure);
    }

    #[test]
    fn setobjecttaint_stores_function_taint_with_closure_key() {
        let mut state = new_state_with_taint_api();
        let closure_ref = state
            .gc
            .alloc_closure(Closure::Rust(RustClosure::new(noop_callback, "noop")));
        let addon = string_val(&mut state, "RegistryAddon");

        set_args(&mut state, &[Val::Function(closure_ref), addon]);
        assert_eq!(
            setobjecttaint(&mut state).expect("setobjecttaint failed"),
            0
        );

        let taint_table = get_or_create_closure_taint_table(&mut state).unwrap();
        let stored = state
            .gc
            .tables
            .get(taint_table)
            .expect("missing taint table")
            .get(Val::Function(closure_ref), &state.gc.string_arena);
        assert_eq!(decode_string(&state, stored), "RegistryAddon");
        assert_eq!(
            get_closure_taint(&mut state, closure_ref).as_deref(),
            Some("RegistryAddon")
        );
    }

    #[test]
    fn first_closure_stamp_survives_incremental_registry_publication() {
        let mut state = new_state_with_taint_api();
        let closure = state
            .gc
            .alloc_closure(Closure::Rust(RustClosure::new(noop_callback, "noop")));
        state.push(Val::Function(closure));
        for _ in 0..1000 {
            if state
                .gc
                .tables
                .color(state.registry)
                .is_some_and(|color| color.is_black())
            {
                break;
            }
            state.gc_singlestep().unwrap();
        }
        assert!(
            state
                .gc
                .tables
                .color(state.registry)
                .is_some_and(|color| color.is_black())
        );
        set_closure_taint(&mut state, closure, Some("IncrementalAddon")).unwrap();
        for _ in 0..1000 {
            if state.gc.gc_state.phase == crate::vm::gc::collector::GcPhase::Pause {
                break;
            }
            state.gc_singlestep().unwrap();
        }
        assert_eq!(
            state.gc.gc_state.phase,
            crate::vm::gc::collector::GcPhase::Pause
        );
        assert_eq!(
            get_closure_taint(&mut state, closure).as_deref(),
            Some("IncrementalAddon")
        );
    }

    #[test]
    fn later_closure_stamp_survives_incremental_table_write() {
        let mut state = new_state_with_taint_api();
        let table = get_or_create_closure_taint_table(&mut state).unwrap();
        let closure = state
            .gc
            .alloc_closure(Closure::Rust(RustClosure::new(noop_callback, "noop")));
        state.push(Val::Function(closure));
        for _ in 0..1000 {
            if state
                .gc
                .tables
                .color(table)
                .is_some_and(|color| color.is_black())
            {
                break;
            }
            state.gc_singlestep().unwrap();
        }
        assert!(
            state
                .gc
                .tables
                .color(table)
                .is_some_and(|color| color.is_black())
        );
        set_closure_taint(&mut state, closure, Some("LaterAddon")).unwrap();
        for _ in 0..1000 {
            if state.gc.gc_state.phase == crate::vm::gc::collector::GcPhase::Pause {
                break;
            }
            state.gc_singlestep().unwrap();
        }
        assert_eq!(
            state.gc.gc_state.phase,
            crate::vm::gc::collector::GcPhase::Pause
        );
        assert_eq!(
            get_closure_taint(&mut state, closure).as_deref(),
            Some("LaterAddon")
        );
    }

    #[test]
    fn securecall_returns_results_and_restores_taint() {
        let mut state = new_state_with_taint_api();
        state.call_stack[state.ci].taint = Some("CallerAddon".to_string());
        let closure_ref = state.gc.alloc_closure(Closure::Rust(RustClosure::new(
            count_args_callback,
            "count_args",
        )));

        set_args(
            &mut state,
            &[Val::Function(closure_ref), Val::Num(1.0), Val::Num(2.0)],
        );
        assert_eq!(securecall(&mut state).expect("securecall failed"), 1);
        assert_eq!(state.stack_get(0), Val::Num(2.0));
        assert_eq!(
            state.call_stack[state.ci].taint.as_deref(),
            Some("CallerAddon")
        );
    }

    #[test]
    fn permissive_taint_stub_functions_remain_noops() {
        let mut state = new_state_with_taint_api();
        assert_eq!(
            hooksecurefunc(&mut state).expect("hooksecurefunc failed"),
            0
        );
        assert_eq!(forceinsecure(&mut state).expect("forceinsecure failed"), 0);
        assert_eq!(state.call_stack[state.ci].taint.as_deref(), Some(""));
    }

    #[test]
    fn secureexecuterange_visits_entries_securely_and_continues_after_errors() {
        let mut state = new_state_with_taint_api();
        state.call_stack[state.ci].taint = Some("CallerAddon".to_string());

        let table_ref = state.gc.alloc_table(Table::new());
        state
            .gc
            .tables
            .get_mut(table_ref)
            .expect("missing test table")
            .raw_set(Val::Num(1.0), Val::Num(10.0), &state.gc.string_arena)
            .expect("failed to set array value");
        state
            .gc
            .tables
            .get_mut(table_ref)
            .expect("missing test table")
            .raw_set(Val::Num(2.0), Val::Num(20.0), &state.gc.string_arena)
            .expect("failed to set array value");
        let owner_key = state.gc.intern_string_static(b"owner");
        state
            .gc
            .tables
            .get_mut(table_ref)
            .expect("missing test table")
            .raw_set(Val::Str(owner_key), Val::Num(5.0), &state.gc.string_arena)
            .expect("failed to set hash value");

        let callback_ref = state.gc.alloc_closure(Closure::Rust(RustClosure::new(
            sum_secure_range_callback,
            "sum_secure_range",
        )));

        set_args(
            &mut state,
            &[Val::Table(table_ref), Val::Function(callback_ref)],
        );
        assert_eq!(
            secureexecuterange(&mut state).expect("secureexecuterange failed"),
            0
        );

        let total_key = state.gc.intern_string_static(b"secure_range_total");
        let total = state
            .gc
            .tables
            .get(state.global)
            .expect("missing global table")
            .get(Val::Str(total_key), &state.gc.string_arena);
        assert_eq!(total, Val::Num(35.0));
        assert_eq!(
            state.call_stack[state.ci].taint.as_deref(),
            Some("CallerAddon")
        );
    }
}
