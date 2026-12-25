//! Lua 5.1 test library. The opt-in `T` global exposes VM internals and the testC stack interpreter.

use crate::compiler::codegen::int2fb;
use crate::error::{LuaError, LuaResult};
use crate::table_security::{BOOLEAN_TEST, checked_truthiness};
use crate::vm::closure::{Closure, RustClosure, RustFn};
use crate::vm::execute::fb2int;
use crate::vm::gc::arena::GcRef;
use crate::vm::instructions::{Instruction, OpMode};
use crate::vm::state::{LuaState, MASK_COUNT, MASK_LINE};
use crate::vm::table::Table;
use crate::vm::value::{Userdata, Val};

use super::coroutine;
use super::{arg, arg_error, type_error};

use crate::runtime_error as rt_error;

/// Implements `T.testC(prog, ...)` — a string-based mini-interpreter that
/// simulates C API operations on the Lua stack.
///
/// Parses semicolon- and comma-delimited commands from the first argument,
/// executing them sequentially. Remaining arguments are accessible via
/// testC stack indices starting at 1.
///
/// Special first-argument handling: if the first argument is a userdata
/// (a remote state from `T.newstate`), operates on that state instead.
///
/// Matches PUC-Rio's `runC` from `ltests.c`.
pub fn t_testc(state: &mut LuaState) -> LuaResult<u32> {
    if state.base >= state.top {
        return Err(rt_error("testC: missing program string"));
    }

    if let Val::Userdata(remote) = arg(state, 0) {
        return testc_remote(state, remote);
    }
    let prog = get_string(state, state.base)?;
    let caller = match state.stack_get(state.call_stack[state.ci].func) {
        Val::Function(r) => Some(r),
        _ => None,
    };
    run_testc_program(state, &prog, state.base, caller)
}

/// Check if a SpecialIndex points to a valid (in-range) stack position.
/// G, E, R, U pseudo-indices are always valid.
fn is_valid_index(state: &LuaState, tc_base: usize, si: &SpecialIndex) -> bool {
    match si {
        SpecialIndex::Stack(i) => {
            resolve_index(state, tc_base, *i).is_some_and(|pos| pos < state.top)
        }
        _ => true, // G/E/R/U are always valid
    }
}

/// Resolves a testC stack index to an absolute stack position.
///
/// Matches PUC-Rio's C API indexing: positive indices are 1-based from
/// `L->base` (index 1 = the program string, index 2 = first extra arg).
/// Negative indices count back from `state.top`.
fn resolve_index(state: &LuaState, tc_base: usize, idx: i32) -> Option<usize> {
    match idx.cmp(&0) {
        std::cmp::Ordering::Greater => Some(tc_base + (idx as usize - 1)),
        std::cmp::Ordering::Less => state.top.checked_sub(idx.unsigned_abs() as usize),
        std::cmp::Ordering::Equal => None,
    }
}

enum SpecialIndex {
    Stack(i32),
    Global,
    Env,
    Registry,
    Upvalue(usize),
}

fn caller_env(state: &LuaState, caller: Option<GcRef<Closure>>) -> GcRef<Table> {
    match caller.and_then(|r| state.gc.closures.get(r)) {
        Some(Closure::Lua(cl)) => cl.env,
        Some(Closure::Rust(cl)) => cl.env.unwrap_or(state.global),
        None => state.global,
    }
}

/// Get the value at a special index.
fn get_special(
    state: &LuaState,
    tc_base: usize,
    idx: &SpecialIndex,
    caller_closure_ref: Option<GcRef<Closure>>,
) -> Val {
    match idx {
        SpecialIndex::Stack(i) => resolve_index(state, tc_base, *i)
            .filter(|&pos| pos < state.top)
            .map_or(Val::Nil, |pos| state.stack_get(pos)),
        SpecialIndex::Global | SpecialIndex::Upvalue(0) => Val::Table(state.global),
        SpecialIndex::Env => Val::Table(caller_env(state, caller_closure_ref)),
        SpecialIndex::Registry => Val::Table(state.registry),
        SpecialIndex::Upvalue(n) => {
            let idx = *n - 1;
            if let Some(cr) = caller_closure_ref
                && let Some(Closure::Rust(rc)) = state.gc.closures.get(cr)
                && idx < rc.upvalues.len()
            {
                return rc.upvalues[idx];
            }
            Val::Nil
        }
    }
}

/// Set the value at a special index.
fn set_special(
    state: &mut LuaState,
    tc_base: usize,
    idx: &SpecialIndex,
    val: Val,
    caller_closure_ref: Option<GcRef<Closure>>,
) {
    match idx {
        SpecialIndex::Stack(i) => {
            if let Some(pos) = resolve_index(state, tc_base, *i) {
                state.ensure_stack(pos + 1);
                state.stack_set(pos, val);
            }
        }
        SpecialIndex::Env => {
            if let Val::Table(t) = val
                && let Some(cr) = caller_closure_ref
                && let Some(cl) = state.gc.closures.get_mut(cr)
            {
                match cl {
                    Closure::Lua(lc) => lc.env = t,
                    Closure::Rust(rc) => rc.env = Some(t),
                }
            }
        }
        SpecialIndex::Global | SpecialIndex::Upvalue(0) => {
            if let Val::Table(t) = val {
                state.global = t;
            }
        }
        SpecialIndex::Registry => {
            // Can't replace registry
        }
        SpecialIndex::Upvalue(n) => {
            let idx = *n - 1;
            if let Some(cr) = caller_closure_ref
                && let Some(Closure::Rust(rc)) = state.gc.closures.get_mut(cr)
                && idx < rc.upvalues.len()
            {
                rc.upvalues[idx] = val;
            }
        }
    }
}

/// Get a Lua string value from a stack position as a Rust String.
fn get_string(state: &LuaState, pos: usize) -> LuaResult<String> {
    Ok(String::from_utf8_lossy(string_bytes(state, pos)?).into_owned())
}

fn string_bytes(state: &LuaState, pos: usize) -> LuaResult<&[u8]> {
    let Val::Str(string) = state.stack_get(pos) else {
        return Err(rt_error("string expected"));
    };
    state
        .gc
        .string_arena
        .get(string)
        .map(|s| s.data())
        .ok_or_else(|| rt_error("invalid string"))
}

/// Load a file for testC's `loadfile` command.
/// Separates open vs read errors like PUC-Rio's `luaL_loadfile`.
fn load_file_for_testc(filename: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file =
        std::fs::File::open(filename).map_err(|e| format!("cannot open {filename}: {e}"))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {filename}: {e}"))?;
    Ok(buf)
}

/// PUC-Rio delimiter set: spaces, tabs, newlines, commas, semicolons.
fn is_delimit(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | ',' | ';')
}

fn numeric_operand(token: &str, state: &mut LuaState) -> i32 {
    if token == "." {
        state.pop().as_number().unwrap_or(0.0) as i32
    } else {
        token.parse().unwrap_or(0)
    }
}

fn next_num<'a>(tokens: &mut impl Iterator<Item = &'a str>, state: &mut LuaState) -> i32 {
    numeric_operand(tokens.next().unwrap_or_default(), state)
}

fn next_index<'a>(
    tokens: &mut impl Iterator<Item = &'a str>,
    state: &mut LuaState,
) -> SpecialIndex {
    match tokens.next().unwrap_or_default() {
        "G" => SpecialIndex::Global,
        "E" => SpecialIndex::Env,
        "R" => SpecialIndex::Registry,
        token if token.starts_with('U') => token[1..]
            .parse()
            .map_or(SpecialIndex::Stack(0), SpecialIndex::Upvalue),
        token => SpecialIndex::Stack(numeric_operand(token, state)),
    }
}

fn push_test_chunk(state: &mut LuaState, bytes: &[u8], name: &str) {
    let value = match crate::compile_or_undump(bytes, name) {
        Ok(proto) => Val::Function(crate::loaded_function(state, proto)),
        Err(error) => {
            let bytes = match error {
                LuaError::Syntax(syntax) => syntax.to_lua_bytes(),
                _ => error.to_string().into_bytes(),
            };
            Val::Str(state.gc.intern_string(&bytes))
        }
    };
    state.push(value);
}

/// Execute the testC program commands.
///
/// Uses PUC-Rio's delimiter-based token parsing: the program string is split
/// into tokens on spaces, tabs, newlines, commas, and semicolons. Each
/// command consumes tokens as needed (matching PUC-Rio's getnum/getname/
/// getindex character-level parsing).
fn run_testc_program(
    state: &mut LuaState,
    prog: &str,
    tc_base: usize,
    caller_closure_ref: Option<GcRef<Closure>>,
) -> LuaResult<u32> {
    let mut tokens = prog.split(is_delimit).filter(|s| !s.is_empty());
    while let Some(cmd) = tokens.next() {
        match cmd {
            // --- Stack push operations ---
            "pushnum" => {
                let n = next_num(&mut tokens, state);
                state.push(Val::Num(f64::from(n)));
            }
            "pushbool" => {
                let b = next_num(&mut tokens, state);
                state.push(Val::Bool(b != 0));
            }
            "pushnil" => {
                state.push(Val::Nil);
            }
            "pushstring" => {
                let s = tokens.next().unwrap_or_default();
                let sr = state.gc.intern_string(s.as_bytes());
                state.push(Val::Str(sr));
            }
            "pushvalue" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                state.push(val);
            }
            "pushcclosure" => {
                let n = next_num(&mut tokens, state) as usize;
                let mut upvalues = Vec::with_capacity(n);
                for _ in 0..n {
                    upvalues.push(state.pop());
                }
                upvalues.reverse();

                let env = Some(caller_env(state, caller_closure_ref));

                let closure = Closure::Rust(RustClosure {
                    func: t_testc,
                    upvalues,
                    name: "testC_closure".to_string(),
                    env,
                    leaf: false,
                });
                let cr = state.gc.alloc_closure(closure);
                state.push(Val::Function(cr));
            }
            "pushupvalueindex" => {
                let n = next_num(&mut tokens, state) as usize;
                let val = get_special(
                    state,
                    tc_base,
                    &SpecialIndex::Upvalue(n),
                    caller_closure_ref,
                );
                state.push(val);
            }

            // --- Stack manipulation ---
            "gettop" => {
                let n = state.top.saturating_sub(tc_base);
                state.push(Val::Num(n as f64));
            }
            "settop" => {
                let n = next_num(&mut tokens, state);
                let new_top = if n >= 0 {
                    tc_base + n as usize
                } else {
                    let target = state.top as i64 + i64::from(n);
                    if target < tc_base as i64 {
                        tc_base
                    } else {
                        target as usize
                    }
                };
                state.ensure_stack(new_top);
                for i in state.top..new_top {
                    state.stack_set(i, Val::Nil);
                }
                state.top = new_top;
            }
            "pop" => {
                let n = next_num(&mut tokens, state) as usize;
                let new_top = state.top.checked_sub(n).unwrap_or(tc_base);
                state.top = new_top;
            }
            "remove" => {
                let idx = next_num(&mut tokens, state);
                if let Some(pos) = resolve_index(state, tc_base, idx)
                    && pos < state.top
                {
                    for i in pos..state.top - 1 {
                        let v = state.stack_get(i + 1);
                        state.stack_set(i, v);
                    }
                    state.top -= 1;
                }
            }
            "insert" => {
                let idx = next_num(&mut tokens, state);
                if let Some(pos) = resolve_index(state, tc_base, idx)
                    && pos < state.top
                {
                    let top_val = state.stack_get(state.top - 1);
                    for i in (pos..state.top - 1).rev() {
                        let v = state.stack_get(i);
                        state.stack_set(i + 1, v);
                    }
                    state.stack_set(pos, top_val);
                }
            }
            "replace" => {
                // PUC-Rio resolves index BEFORE popping (lapi.c:177).
                let si = next_index(&mut tokens, state);
                match si {
                    SpecialIndex::Stack(i) => {
                        if let Some(abs_pos) = resolve_index(state, tc_base, i) {
                            let top_val = state.pop();
                            state.ensure_stack(abs_pos + 1);
                            state.stack_set(abs_pos, top_val);
                        } else {
                            state.pop();
                        }
                    }
                    other => {
                        let top_val = state.pop();
                        set_special(state, tc_base, &other, top_val, caller_closure_ref);
                    }
                }
            }

            // --- Type checks (use getindex like PUC-Rio) ---
            "isnumber" | "isstring" | "isfunction" | "iscfunction" | "istable" | "isuserdata"
            | "isudataval" | "isnil" | "isnull" => {
                let index = next_index(&mut tokens, state);
                let value = get_special(state, tc_base, &index, caller_closure_ref);
                let is = match cmd {
                    "isnumber" => match value {
                        Val::Num(_) => true,
                        Val::Str(r) => state.gc.string_arena.get(r).is_some_and(|s| {
                            String::from_utf8_lossy(s.data())
                                .trim()
                                .parse::<f64>()
                                .is_ok()
                        }),
                        _ => false,
                    },
                    "isstring" => matches!(value, Val::Str(_) | Val::Num(_)),
                    "isfunction" => matches!(value, Val::Function(_)),
                    "iscfunction" => {
                        matches!(value, Val::Function(r) if matches!(state.gc.closures.get(r), Some(Closure::Rust(_))))
                    }
                    "istable" => matches!(value, Val::Table(_)),
                    "isuserdata" => matches!(value, Val::Userdata(_) | Val::LightUserdata(_)),
                    "isudataval" => matches!(value, Val::LightUserdata(_)),
                    "isnil" => value.is_nil() && is_valid_index(state, tc_base, &index),
                    _ => !is_valid_index(state, tc_base, &index),
                };
                state.push(Val::Num(f64::from(is)));
            }

            // --- Conversions ---
            "tostring" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                let result = match val {
                    Val::Str(_) => val,
                    Val::Num(_) => {
                        let s = format!("{val}");
                        let sr = state.gc.intern_string(s.as_bytes());
                        Val::Str(sr)
                    }
                    Val::Bool(b) => {
                        let sr = state.gc.intern_string(if b { b"true" } else { b"false" });
                        Val::Str(sr)
                    }
                    _ => Val::Nil,
                };
                state.push(result);
            }
            "tonumber" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                let n = match val {
                    Val::Num(n) => n,
                    Val::Str(r) => {
                        if let Some(s) = state.gc.string_arena.get(r) {
                            let text = String::from_utf8_lossy(s.data());
                            text.trim().parse::<f64>().unwrap_or(0.0)
                        } else {
                            0.0
                        }
                    }
                    _ => 0.0,
                };
                state.push(Val::Num(n));
            }
            "tobool" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                let b = checked_truthiness(state, val, BOOLEAN_TEST, None)?;
                state.push(Val::Num(if b { 1.0 } else { 0.0 }));
            }
            "tocfunction" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                if let Val::Function(r) = val {
                    if let Some(Closure::Rust(rc)) = state.gc.closures.get(r) {
                        let func = rc.func;
                        let name = rc.name.clone();
                        let new_cl = Closure::Rust(RustClosure {
                            func,
                            upvalues: Vec::new(),
                            name,
                            env: None,
                            leaf: false,
                        });
                        let cr = state.gc.alloc_closure(new_cl);
                        state.push(Val::Function(cr));
                    } else {
                        state.push(Val::Nil);
                    }
                } else {
                    state.push(Val::Nil);
                }
            }
            "objsize" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                let size = match val {
                    Val::Str(r) => state.gc.string_arena.get(r).map_or(0, |s| s.data().len()),
                    Val::Table(r) => {
                        let strings = &state.gc.string_arena;
                        state.gc.tables.get(r).map_or(0, |t| t.len(strings))
                    }
                    Val::Userdata(r) => state.gc.userdata.get(r).map_or(0, |ud| {
                        ud.downcast_ref::<TestUserdata>().map_or(0, |tu| tu.size)
                    }),
                    Val::Num(_) => {
                        // PUC-Rio's lua_objlen coerces numbers to strings.
                        let s = format!("{val}");
                        s.len()
                    }
                    _ => 0,
                };
                state.push(Val::Num(size as f64));
            }
            "type" => {
                let idx = next_num(&mut tokens, state);
                let name = match resolve_index(state, tc_base, idx) {
                    Some(pos) if pos < state.top => state.stack_get(pos).type_name(),
                    Some(_) => "no value",
                    None => "nil",
                };
                let string = state.gc.intern_string(name.as_bytes());
                state.push(Val::Str(string));
            }
            "newuserdata" => {
                let size = next_num(&mut tokens, state) as usize;
                let ud = create_test_userdata(state, size);
                if let Some(cr) = caller_closure_ref
                    && let Some(cl) = state.gc.closures.get(cr)
                {
                    let env = match cl {
                        Closure::Lua(lc) => lc.env,
                        Closure::Rust(rc) => rc.env.unwrap_or(state.global),
                    };
                    if let Some(ud_obj) = state.gc.userdata.get_mut(ud) {
                        ud_obj.set_env(Some(env));
                    }
                }
                state.push(Val::Userdata(ud));
            }

            // --- Table operations ---
            "gettable" => {
                let si = next_index(&mut tokens, state);
                let table_val = get_special(state, tc_base, &si, caller_closure_ref);
                let key = state.pop();
                let result = state.gettable(table_val, key)?;
                state.push(result);
            }
            "settable" => {
                let si = next_index(&mut tokens, state);
                let table_val = get_special(state, tc_base, &si, caller_closure_ref);
                let value = state.pop();
                let key = state.pop();
                state.settable(table_val, key, value)?;
            }
            "next" => {
                let key = state.pop();
                let table_val = state.stack_get(state.top - 1);
                let Val::Table(table_ref) = table_val else {
                    return Err(rt_error("table expected for next"));
                };
                let result = state
                    .gc
                    .tables
                    .get(table_ref)
                    .ok_or_else(|| rt_error("invalid table"))?
                    .next(key, &state.gc.string_arena)?;
                if let Some((k, v)) = result {
                    state.push(k);
                    state.push(v);
                } else {
                    state.push(Val::Nil);
                }
            }
            "concat" => {
                let n = next_num(&mut tokens, state) as usize;
                state.api_concat(n)?;
            }

            // --- Comparison operations (use getindex for both args) ---
            "lessthan" => {
                let a_si = next_index(&mut tokens, state);
                let b_si = next_index(&mut tokens, state);
                let a_val = get_special(state, tc_base, &a_si, caller_closure_ref);
                let b_val = get_special(state, tc_base, &b_si, caller_closure_ref);
                let result = state.api_lessthan(a_val, b_val)?;
                state.push(Val::Bool(result));
            }
            "equal" => {
                let a_si = next_index(&mut tokens, state);
                let b_si = next_index(&mut tokens, state);
                // PUC-Rio's lua_equal returns 0 if either index is invalid
                // (luaO_nilobject), even though nil == nil would be true.
                let a_valid = is_valid_index(state, tc_base, &a_si);
                let b_valid = is_valid_index(state, tc_base, &b_si);
                if !a_valid || !b_valid {
                    state.push(Val::Bool(false));
                } else {
                    let a_val = get_special(state, tc_base, &a_si, caller_closure_ref);
                    let b_val = get_special(state, tc_base, &b_si, caller_closure_ref);
                    let result = state.api_equal(a_val, b_val)?;
                    state.push(Val::Bool(result));
                }
            }

            // --- Metatable operations ---
            "setmetatable" => {
                let si = next_index(&mut tokens, state);
                let target = get_special(state, tc_base, &si, caller_closure_ref);
                let mt = state.pop();
                let mt_ref = if let Val::Table(r) = mt {
                    Some(r)
                } else {
                    None
                };
                match target {
                    Val::Table(r) => {
                        if let Some(t) = state.gc.tables.get_mut(r) {
                            t.set_metatable(mt_ref);
                        }
                    }
                    Val::Userdata(r) => {
                        if let Some(ud) = state.gc.userdata.get_mut(r) {
                            ud.set_metatable(mt_ref);
                        }
                    }
                    _ => {}
                }
            }
            "getmetatable" => {
                let si = next_index(&mut tokens, state);
                let target = get_special(state, tc_base, &si, caller_closure_ref);
                let mt = match target {
                    Val::Table(r) => state.gc.tables.get(r).and_then(Table::metatable),
                    Val::Userdata(r) => state.gc.userdata.get(r).and_then(Userdata::metatable),
                    _ => None,
                };
                state.push(mt.map_or(Val::Nil, Val::Table));
            }

            // --- Call operations ---
            // PUC-Rio: rawcall = lua_call (unprotected), call = lua_pcall (protected)
            "rawcall" => {
                let nargs = next_num(&mut tokens, state);
                let nresults = next_num(&mut tokens, state);
                let func_pos = state.top - nargs as usize - 1;
                state.call_function(func_pos, nresults)?;
            }
            "call" | "pcall" => {
                let nargs = next_num(&mut tokens, state);
                let nresults = next_num(&mut tokens, state);
                let func_pos = state.top - nargs as usize - 1;

                let frame = super::ProtectedFrame::save(state);
                state.error_object = None;

                match state.call_function(func_pos, nresults) {
                    Ok(()) if cmd == "pcall" => state.push(Val::Num(0.0)),
                    Ok(()) => {}
                    Err(err) => {
                        frame.restore(state);
                        state.close_upvalues(func_pos);
                        let error_val = super::take_error_object(state, &err);
                        state.top = func_pos;
                        state.push(error_val);
                    }
                }
            }
            "loadstring" => {
                let idx = next_num(&mut tokens, state);
                let pos = resolve_index(state, tc_base, idx).unwrap_or(tc_base);
                if pos < state.top {
                    let source = string_bytes(state, pos)?.to_vec();
                    let name = String::from_utf8_lossy(&source).to_string();
                    let chunk_name = format!("={name}");
                    push_test_chunk(state, &source, &chunk_name);
                } else {
                    let s = state.gc.intern_string(b"no string to load");
                    state.push(Val::Str(s));
                }
            }
            "loadfile" => {
                let idx = next_num(&mut tokens, state);
                let pos = resolve_index(state, tc_base, idx).unwrap_or(tc_base);
                if pos < state.top {
                    let filename = get_string(state, pos)?;
                    match load_file_for_testc(&filename) {
                        Ok(source) => {
                            let name = format!("@{filename}");
                            push_test_chunk(state, &source, &name);
                        }
                        Err(msg) => {
                            let s = state.gc.intern_string(msg.as_bytes());
                            state.push(Val::Str(s));
                        }
                    }
                } else {
                    let s = state.gc.intern_string(b"cannot read file");
                    state.push(Val::Str(s));
                }
            }

            "getn" => {
                let si = next_index(&mut tokens, state);
                let val = get_special(state, tc_base, &si, caller_closure_ref);
                let len = if let Val::Table(r) = val {
                    let strings = &state.gc.string_arena;
                    state.gc.tables.get(r).map_or(0, |t| t.len(strings))
                } else {
                    0
                };
                state.push(Val::Num(len as f64));
            }

            "return" => {
                let n = next_num(&mut tokens, state) as usize;
                let start = state.top.checked_sub(n).unwrap_or(tc_base);
                let actual = state.top - start;
                for i in 0..actual {
                    let v = state.stack_get(start + i);
                    state.stack_set(state.base + i, v);
                }
                state.top = state.base + actual;
                return Ok(actual as u32);
            }

            _ => {
                return Err(rt_error(format!("unknown testC instruction: {cmd}")));
            }
        }
    }

    state.top = state.base;
    Ok(0)
}

/// Handle `T.testC(L, prog)` — run testC on a remote state.
fn testc_remote(state: &mut LuaState, ud_ref: GcRef<Userdata>) -> LuaResult<u32> {
    if state.base + 1 >= state.top {
        return Err(rt_error("testC: missing program string for remote state"));
    }
    let prog = get_string(state, state.base + 1)?;

    let remote = remote_state(state, ud_ref, "testC")?;
    run_testc_program(remote, &prog, remote.base, None)?;

    state.top = state.base;
    Ok(0)
}

/// Data stored inside test userdata created by `T.newuserdata`.
/// Stores the requested size and allocates that many bytes so the GC
/// tracks the memory correctly.
struct TestUserdata {
    size: usize,
    id: usize,
    _data: Vec<u8>,
}

/// Global counter for userdata IDs.
static USERDATA_NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Create a test userdata with the given size and a unique ID.
/// Adds the data size to GC's total_bytes so `collectgarbage("count")`
/// reflects the allocation.
fn create_test_userdata(state: &mut LuaState, size: usize) -> GcRef<Userdata> {
    let id = USERDATA_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ud = Userdata::new(Box::new(TestUserdata {
        size,
        id,
        _data: vec![0u8; size],
    }));
    // Account for the actual data allocation in GC memory tracking.
    state.gc.gc_state.total_bytes += size;
    state.gc.alloc_userdata(ud)
}

/// Creates a new userdata with the given byte size.
pub fn t_newuserdata(state: &mut LuaState) -> LuaResult<u32> {
    let size: usize = arg(state, 0).as_number().unwrap_or(0.0) as usize;

    let ud_ref = create_test_userdata(state, size);
    // Userdata inherits environment from global (default behavior).
    state.push_result(Val::Userdata(ud_ref))
}

/// Returns the unique integer ID associated with a userdata.
pub fn t_udataval(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Userdata(r) = arg(state, 0) else {
        return Err(type_error(state, 0, "userdata"));
    };
    let id = state
        .gc
        .userdata
        .get(r)
        .and_then(|ud| ud.downcast_ref::<TestUserdata>())
        .map_or(0, |tu| tu.id);
    state.push_result(Val::Num(id as f64))
}

/// Finds or creates userdata by its integer ID.
///
/// Scans the userdata arena for a `TestUserdata` with matching ID.
/// If not found, creates a new one with that ID.
pub fn t_pushuserdata(state: &mut LuaState) -> LuaResult<u32> {
    let id: usize = arg(state, 0).as_number().unwrap_or(0.0) as usize;

    // Scan the arena for existing userdata with this ID.
    let existing: Option<GcRef<Userdata>> = state
        .gc
        .userdata
        .iter()
        .find(|(_, ud, _)| {
            ud.downcast_ref::<TestUserdata>()
                .is_some_and(|tu| tu.id == id)
        })
        .map(|(r, _, _)| r);

    if let Some(ud_ref) = existing {
        state.push(Val::Userdata(ud_ref));
        return Ok(1);
    }

    let ud = Userdata::new(Box::new(TestUserdata {
        size: 0,
        id,
        _data: Vec::new(),
    }));
    let ud_ref = state.gc.alloc_userdata(ud);
    state.push_result(Val::Userdata(ud_ref))
}

/// Constant for nil reference (PUC-Rio's LUA_REFNIL = -1).
const LUA_REFNIL: i32 = -1;

fn registry_get(state: &LuaState, key: Val) -> Val {
    state
        .gc
        .tables
        .get(state.registry)
        .map_or(Val::Nil, |t| t.get(key, &state.gc.string_arena))
}

fn registry_set(state: &mut LuaState, key: Val, val: Val) -> LuaResult<()> {
    if let Some(t) = state.gc.tables.get_mut(state.registry) {
        t.raw_set(key, val, &state.gc.string_arena)?;
    }
    Ok(())
}

/// Store a value under a reusable integer reference, matching luaL_ref.
pub fn t_ref(state: &mut LuaState) -> LuaResult<u32> {
    let value = arg(state, 0);
    let key = if value.is_nil() {
        Val::Num(f64::from(LUA_REFNIL))
    } else {
        let count_key = Val::Str(state.gc.intern_string(b"n"));
        let head = Val::Num(0.0);
        let free = registry_get(state, head).as_number().unwrap_or(0.0) as i32;
        let key = if free > 0 {
            let key = Val::Num(f64::from(free));
            let next = registry_get(state, key);
            registry_set(state, head, next)?;
            key
        } else {
            let count = registry_get(state, count_key).as_number().unwrap_or(0.0) as i32;
            let key = Val::Num(f64::from(count + 1));
            registry_set(state, count_key, key)?;
            key
        };
        registry_set(state, key, value)?;
        key
    };
    state.push_result(key)
}

/// Return a positive reference to the registry free list.
pub fn t_unref(state: &mut LuaState) -> LuaResult<u32> {
    let index = arg(state, 0).as_number().unwrap_or(0.0) as i32;
    if index > 0 {
        let key = Val::Num(f64::from(index));
        let head = Val::Num(0.0);
        let next = registry_get(state, head);
        registry_set(state, key, next)?;
        registry_set(state, head, key)?;
    }
    Ok(0)
}

/// Gets a value from the registry by key.
pub fn t_getref(state: &mut LuaState) -> LuaResult<u32> {
    let index = arg(state, 0).as_number().map(|n| n as i32);
    let value = match index {
        Some(index) if index != LUA_REFNIL => registry_get(state, Val::Num(f64::from(index))),
        _ => Val::Nil,
    };
    state.push_result(value)
}

/// Gets or sets an upvalue of a closure.
///
/// With 2 args: returns the current value of upvalue n (1-based).
/// With 3 args: sets upvalue n to val and returns the old value.
pub fn t_upvalue(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Function(func_ref) = arg(state, 0) else {
        return Err(arg_error(state, 1, "function expected"));
    };

    let n: usize = arg(state, 1).as_number().unwrap_or(1.0) as usize;

    let has_new_val = state.base + 2 < state.top;
    let new_val = arg(state, 2);

    // Get the upvalue. n is 1-based.
    let cl = state
        .gc
        .closures
        .get(func_ref)
        .ok_or_else(|| arg_error(state, 1, "invalid function"))?;

    match cl {
        Closure::Lua(lc) => {
            let idx = n - 1;
            if idx >= lc.upvalues.len() {
                state.push(Val::Nil);
                return Ok(1);
            }
            let uv_ref = lc.upvalues[idx];
            let old_val = state
                .gc
                .upvalues
                .get(uv_ref)
                .map_or(Val::Nil, |uv| uv.get(&state.stack));

            if has_new_val && let Some(uv) = state.gc.upvalues.get_mut(uv_ref) {
                uv.set(&mut state.stack, new_val);
            }
            state.push(old_val);
        }
        Closure::Rust(rc) => {
            let idx = n - 1;
            if idx >= rc.upvalues.len() {
                state.push(Val::Nil);
                return Ok(1);
            }
            let old_val = rc.upvalues[idx];

            if has_new_val {
                let _ = cl;
                if let Some(Closure::Rust(rc)) = state.gc.closures.get_mut(func_ref) {
                    rc.upvalues[idx] = new_val;
                }
            }
            state.push(old_val);
        }
    }

    Ok(1)
}

/// No-op GC consistency check stub.
pub fn t_checkmemory(state: &mut LuaState) -> LuaResult<u32> {
    let _ = state;
    Ok(0)
}

/// Simple string substitution (equivalent to PUC-Rio's `luaL_gsub`).
///
/// Replaces all occurrences of pattern `p` in string `s` with `r`.
/// This is a literal substring replacement (not a Lua pattern).
pub fn t_gsub(state: &mut LuaState) -> LuaResult<u32> {
    let s = get_string(state, state.base)?;
    let p = get_string(state, state.base + 1)?;
    let r = get_string(state, state.base + 2)?;

    let result = if p.is_empty() { s } else { s.replace(&p, &r) };

    let sr = state.gc.intern_string(result.as_bytes());
    state.push_result(Val::Str(sr))
}

/// Runs Lua code in a new coroutine thread.
///
/// Creates a new coroutine, loads the code string into it, and resumes it.
/// Returns the status (0 = success).
pub fn t_doonnewstack(state: &mut LuaState) -> LuaResult<u32> {
    let code = string_bytes(state, state.base)?;

    match crate::compile_or_undump(code, "=doonnewstack") {
        Ok(proto) => {
            let cr = crate::loaded_function(state, proto);
            let func_val = Val::Function(cr);

            let thread = crate::vm::state::LuaThread::new(func_val, state.global);
            let co_ref = state.gc.alloc_thread(thread);

            match coroutine::auxresume(state, co_ref, &[]) {
                Ok(_) => {
                    state.push(Val::Num(0.0));
                }
                Err(err) => {
                    state.push(Val::Num(1.0));
                    state.push(err);
                    return Ok(2);
                }
            }
        }
        Err(e) => {
            state.push(Val::Num(1.0));
            let msg = state.gc.intern_string(e.to_string().as_bytes());
            state.push(Val::Str(msg));
            return Ok(2);
        }
    }

    Ok(1)
}

/// The host userdata owns its remote VM until closed or collected.
struct RemoteState(Option<Box<LuaState>>);

fn remote_arg(state: &LuaState, name: &str) -> LuaResult<GcRef<Userdata>> {
    if state.base >= state.top {
        return Err(rt_error(format!("{name}: missing state argument")));
    }
    match arg(state, 0) {
        Val::Userdata(r) => Ok(r),
        _ => Err(rt_error(format!("{name}: userdata expected"))),
    }
}

fn remote_handle<'a>(
    state: &'a mut LuaState,
    handle: GcRef<Userdata>,
    name: &str,
) -> LuaResult<&'a mut RemoteState> {
    state
        .gc
        .userdata
        .get_mut(handle)
        .and_then(Userdata::downcast_mut::<RemoteState>)
        .ok_or_else(|| rt_error(format!("{name}: invalid remote state")))
}

fn remote_state<'a>(
    state: &'a mut LuaState,
    handle: GcRef<Userdata>,
    name: &str,
) -> LuaResult<&'a mut LuaState> {
    remote_handle(state, handle, name)?
        .0
        .as_deref_mut()
        .ok_or_else(|| rt_error(format!("{name}: invalid remote state")))
}

/// Creates a new independent Lua state, returned as a userdata.
pub fn t_newstate(state: &mut LuaState) -> LuaResult<u32> {
    let remote = RemoteState(Some(Box::default()));
    let handle = state.gc.alloc_userdata(Userdata::new(Box::new(remote)));
    state.push_result(Val::Userdata(handle))
}

/// Closes a state created by T.newstate.
pub fn t_closestate(state: &mut LuaState) -> LuaResult<u32> {
    let handle = remote_arg(state, "closestate")?;
    remote_handle(state, handle, "closestate")?
        .0
        .take()
        .ok_or_else(|| rt_error("closestate: invalid remote state"))?;
    Ok(0)
}

fn run_remote(remote: &mut LuaState, proto: crate::ProtoRef) -> LuaResult<std::ops::Range<usize>> {
    let closure = crate::loaded_function(remote, proto);
    let func_pos = remote.top;
    remote.push(Val::Function(closure));
    let saved_ci = remote.ci;
    let saved_base = remote.base;
    if let Err(err) = remote.call_function(func_pos, -1) {
        // Close captures before reusing the remote stack.
        remote.close_upvalues(func_pos);
        remote.ci = saved_ci;
        remote.base = saved_base;
        if remote.ci < crate::vm::state::MAXCALLS {
            remote.ci_overflow = false;
        }
        remote.top = func_pos;
        return Err(err);
    }
    Ok(func_pos..remote.top)
}

fn push_remote_error(state: &mut LuaState, code: i32, err: &LuaError) -> LuaResult<u32> {
    state.push(Val::Nil);
    state.push(Val::Num(f64::from(code)));
    let message = state.gc.intern_string(err.to_string().as_bytes());
    state.push(Val::Str(message));
    Ok(3)
}

/// Executes code in a remote state and returns results as strings.
pub fn t_doremote(state: &mut LuaState) -> LuaResult<u32> {
    if state.base + 1 >= state.top {
        return Err(rt_error("doremote: missing arguments"));
    }
    let handle = remote_arg(state, "doremote")?;
    let chunk = crate::compile_or_undump(string_bytes(state, state.base + 1)?, "=doremote");
    let remote = remote_state(state, handle, "doremote")?;
    let proto = match chunk {
        Ok(proto) => proto,
        Err(err) => return push_remote_error(state, 3, &err),
    };
    let results = match run_remote(remote, proto) {
        Ok(results) => results,
        Err(err) => {
            let code = if matches!(err, LuaError::Syntax(_)) {
                3
            } else {
                2
            };
            return push_remote_error(state, code, &err);
        }
    };
    // Keep results rooted on the remote stack while copying into the host.
    let count = results.len();
    let start = results.start;
    for i in results {
        let remote = remote_state(state, handle, "doremote")?;
        let bytes = match remote.stack_get(i) {
            Val::Str(r) => remote
                .gc
                .string_arena
                .get(r)
                .map(|s| s.data().to_vec())
                .unwrap_or_default(),
            value => value.to_string().into_bytes(),
        };
        let value = state.gc.intern_string(&bytes);
        state.push(Val::Str(value));
    }
    remote_state(state, handle, "doremote")?.top = start;
    Ok(count as u32)
}

/// Registers standard library opener functions in a remote state.
pub fn t_loadlib(state: &mut LuaState) -> LuaResult<u32> {
    use super::StdLib;
    let handle = remote_arg(state, "loadlib")?;
    let remote = remote_state(state, handle, "loadlib")?;
    let openers: &[(&str, RustFn)] = &[
        ("baselibopen", lib_open_base),
        ("strlibopen", |s| {
            lib_open_named(s, StdLib::STRING, b"string")
        }),
        ("tablibopen", |s| lib_open_named(s, StdLib::TABLE, b"table")),
        ("iolibopen", |s| lib_open_named(s, StdLib::IO, b"io")),
        ("mathlibopen", |s| lib_open_named(s, StdLib::MATH, b"math")),
        ("dblibopen", |s| lib_open_named(s, StdLib::DEBUG, b"debug")),
        ("packageopen", lib_open_package),
    ];
    super::register_functions(remote, remote.global, openers)?;
    Ok(0)
}

/// Sets `package.loaded[name] = val` in the given state. PUC-Rio's
/// `luaL_register` does this automatically via `luaI_openlib`. We need
/// to do it manually since our `open_libs_selective` doesn't.
fn set_package_loaded(state: &mut LuaState, name: &[u8], val: Val) {
    let loaded_key = state.gc.intern_string(b"_LOADED");
    if let Some(reg) = state.gc.tables.get(state.registry) {
        let loaded_val = reg.get(Val::Str(loaded_key), &state.gc.string_arena);
        if let Val::Table(loaded_ref) = loaded_val {
            let name_key = state.gc.intern_string(name);
            if let Some(loaded_t) = state.gc.tables.get_mut(loaded_ref) {
                let _ = loaded_t.raw_set(Val::Str(name_key), val, &state.gc.string_arena);
            }
        }
    }
}

fn lib_open_base(state: &mut LuaState) -> LuaResult<u32> {
    use crate::stdlib::StdLib;
    crate::stdlib::open_libs_selective(state, StdLib::BASE)?;
    let g = Val::Table(state.global);
    set_package_loaded(state, b"_G", g);
    state.push_result(g)
}

fn lib_open_named(state: &mut LuaState, lib: crate::stdlib::StdLib, name: &[u8]) -> LuaResult<u32> {
    crate::stdlib::open_libs_selective(state, lib)?;
    let key = state.gc.intern_string(name);
    let val = state
        .gc
        .tables
        .get(state.global)
        .map_or(Val::Nil, |t| t.get(Val::Str(key), &state.gc.string_arena));
    set_package_loaded(state, name, val);
    state.push_result(val)
}

fn lib_open_package(state: &mut LuaState) -> LuaResult<u32> {
    use crate::stdlib::StdLib;
    crate::stdlib::open_libs_selective(state, StdLib::PACKAGE)?;
    let key = state.gc.intern_string(b"package");
    let val = state
        .gc
        .tables
        .get(state.global)
        .map_or(Val::Nil, |t| t.get(Val::Str(key), &state.gc.string_arena));
    state.push_result(val)
}

/// Gets or sets the memory allocation limit.
///
/// With no args: returns (total, numblocks, maxmem).
/// With one arg: sets the limit and returns 0 values.
///
/// Reference: `mem_query` in `ltests.c`.
pub fn t_totalmem(state: &mut LuaState) -> LuaResult<u32> {
    if state.base < state.top {
        // Set mode: set alloc limit, return nothing.
        let limit = match state.stack_get(state.base) {
            Val::Num(n) => n as usize,
            _ => usize::MAX,
        };
        state.gc.set_alloc_limit(limit);
        Ok(0)
    } else {
        // Query mode: return (total, numblocks, maxmem).
        let total = state.gc.total_alloc();
        let numblocks = state.gc.count_blocks();
        let maxmem = state.gc.gc_state.max_bytes;
        state.push(Val::Num(total as f64));
        state.push(Val::Num(numblocks as f64));
        state.push(Val::Num(maxmem as f64));
        Ok(3)
    }
}

/// Inspects a table's internal structure.
///
/// With one argument: returns (array_size, hash_size, last_free_index).
/// With two arguments where i < array_size: returns (i, array\[i\], nil).
/// With two arguments where i >= array_size: returns (key, value, next)
/// for hash node at index (i - array_size).
///
/// Matches PUC-Rio's `table_query` from `ltests.c`.
pub fn t_querytab(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Table(table_ref) = arg(state, 0) else {
        return Err(type_error(state, 0, "table"));
    };

    // Optional second argument: index, default -1.
    let i: i32 = arg(state, 1).as_number().unwrap_or(-1.0) as i32;

    // Extract all table data before any mutable borrows.
    let (asize, hsize, last_free, array_val, node_info) = {
        let table = state
            .gc
            .tables
            .get(table_ref)
            .ok_or_else(|| type_error(state, 0, "table"))?;
        let asize = table.array_len();
        let hsize = table.hash_size();
        let last_free = table.last_free_index();

        let array_val = if i >= 0 && (i as usize) < asize {
            Some(table.array_get(i as usize).unwrap_or(Val::Nil))
        } else {
            None
        };

        let node_info = if i >= 0 && (i as usize) >= asize {
            let hash_idx = (i as usize) - asize;
            if (hash_idx as u32) < hsize {
                table.query_node(hash_idx as u32)
            } else {
                None
            }
        } else {
            None
        };

        (asize, hsize, last_free, array_val, node_info)
    };

    state.ensure_stack(3);

    if i == -1 {
        state.stack_set(state.base, Val::Num(asize as f64));
        state.stack_set(state.base + 1, Val::Num(f64::from(hsize)));
        state.stack_set(state.base + 2, Val::Num(f64::from(last_free)));
    } else if let Some(val) = array_val {
        // Array part query: return (i, array[i], nil).
        state.stack_set(state.base, Val::Num(f64::from(i)));
        state.stack_set(state.base + 1, val);
        state.stack_set(state.base + 2, Val::Nil);
    } else if let Some((key, value, next)) = node_info {
        // Hash part query: return (key, value, next).
        let display_key = if !value.is_nil() || key.is_nil() || matches!(key, Val::Num(_)) {
            key
        } else {
            let s = state.gc.intern_string(b"<undef>");
            Val::Str(s)
        };

        state.stack_set(state.base, display_key);
        state.stack_set(state.base + 1, value);
        match next {
            Some(idx) => state.stack_set(state.base + 2, Val::Num(f64::from(idx))),
            None => state.stack_set(state.base + 2, Val::Nil),
        }
    } else {
        state.stack_set(state.base, Val::Nil);
        state.stack_set(state.base + 1, Val::Nil);
        state.stack_set(state.base + 2, Val::Nil);
    }
    state.top = state.base + 3;
    Ok(3)
}

/// Returns a string's hash value (1 arg) or the main position index of
/// a key in a table's hash part (2 args).
pub fn t_hash(state: &mut LuaState) -> LuaResult<u32> {
    let arg0 = if state.base < state.top {
        state.stack_get(state.base)
    } else {
        return Err(type_error(state, 0, "value"));
    };

    let has_arg2 = state.base + 1 < state.top;

    let result = if has_arg2 {
        let arg1 = state.stack_get(state.base + 1);
        let Val::Table(table_ref) = arg1 else {
            return Err(type_error(state, 1, "table"));
        };
        let table = state
            .gc
            .tables
            .get(table_ref)
            .ok_or_else(|| type_error(state, 1, "table"))?;
        let mp = if table.hash_size() == 0 {
            0
        } else {
            table.main_position(&arg0, &state.gc.string_arena)
        };
        f64::from(mp)
    } else {
        let Val::Str(str_ref) = arg0 else {
            return Err(arg_error(state, 1, "string expected"));
        };
        let hash = state
            .gc
            .string_arena
            .get(str_ref)
            .map_or(0, super::super::vm::string::LuaString::hash);
        f64::from(hash)
    };

    state.replace_args_with(Val::Num(result))
}

/// Converts an integer to float-byte encoding and back.
pub fn t_int2fb(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(n) = arg(state, 0) else {
        return Err(type_error(state, 0, "number"));
    };

    let x = n as u32;
    let encoded = int2fb(x);
    let decoded = fb2int(encoded);

    state.ensure_stack(2);
    state.stack_set(state.base, Val::Num(f64::from(encoded)));
    state.stack_set(state.base + 1, Val::Num(f64::from(decoded)));
    state.top = state.base + 2;
    Ok(2)
}

/// PUC-Rio's luaO_log2: floor of log base 2, or -1 for zero.
pub fn t_log2(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(n) = arg(state, 0) else {
        return Err(type_error(state, 0, "number"));
    };

    let result = lua_o_log2(n as u32);
    state.replace_args_with(Val::Num(f64::from(result)))
}

fn lua_o_log2(x: u32) -> i32 {
    31 - x.leading_zeros() as i32
}

/// Disassembles a Lua function's bytecode into a table.
pub fn t_listcode(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Function(func_ref) = arg(state, 0) else {
        return Err(arg_error(state, 1, "Lua function expected"));
    };

    let proto = {
        let closure = state
            .gc
            .closures
            .get(func_ref)
            .ok_or_else(|| arg_error(state, 1, "Lua function expected"))?;
        match closure {
            Closure::Lua(lc) => lc.proto.clone(),
            Closure::Rust(_) => {
                return Err(arg_error(state, 1, "Lua function expected"));
            }
        }
    };

    let result_table = state.gc.alloc_table(Table::new());

    let maxstack_key = state.gc.intern_string(b"maxstack");
    if let Some(t) = state.gc.tables.get_mut(result_table) {
        t.raw_set(
            Val::Str(maxstack_key),
            Val::Num(f64::from(proto.max_stack_size)),
            &state.gc.string_arena,
        )?;
    }

    let numparams_key = state.gc.intern_string(b"numparams");
    if let Some(t) = state.gc.tables.get_mut(result_table) {
        t.raw_set(
            Val::Str(numparams_key),
            Val::Num(f64::from(proto.num_params)),
            &state.gc.string_arena,
        )?;
    }

    for pc in 0..proto.code.len() {
        let instr = Instruction::from_raw(proto.code[pc]);
        let line = proto.line_info.get(pc).copied().unwrap_or(0);
        let op_str = buildop(instr, line, pc);

        let key = Val::Num((pc + 1) as f64);
        let val_str = state.gc.intern_string(op_str.as_bytes());
        let val = Val::Str(val_str);

        if let Some(t) = state.gc.tables.get_mut(result_table) {
            t.raw_set(key, val, &state.gc.string_arena)?;
        }
    }

    state.replace_args_with(Val::Table(result_table))
}

fn buildop(instr: Instruction, line: u32, pc: usize) -> String {
    let op = instr.opcode();
    let name = op.name();
    let a = instr.a();

    match op.mode() {
        OpMode::IABC => {
            let b = instr.b();
            let c = instr.c();
            format!("({line:4}) {pc:4} - {name:<12}{a:4} {b:4} {c:4}")
        }
        OpMode::IABx => {
            let bx = instr.bx();
            format!("({line:4}) {pc:4} - {name:<12}{a:4} {bx:4}")
        }
        OpMode::IAsBx => {
            let sbx = instr.sbx();
            format!("({line:4}) {pc:4} - {name:<12}{a:4} {sbx:4}")
        }
    }
}

/// Sets a yield-on-hook on the current thread.
pub fn t_setyhook(state: &mut LuaState) -> LuaResult<u32> {
    let arg0 = arg(state, 0);
    if arg0.is_nil() {
        state.hook.hook_mask = 0;
        state.hook.yield_on_hook = false;
        return Ok(0);
    }

    let line_hook = matches!(arg0, Val::Str(r) if state.gc.string_arena.get(r).is_some_and(|s| s.data().contains(&b'l')));
    let count = arg(state, 1).as_number().unwrap_or(0.0) as i32;
    let mut mask = if line_hook { MASK_LINE } else { 0 };
    if count > 0 {
        mask |= MASK_COUNT;
    }

    state.hook.hook_mask = mask;
    state.hook.base_hook_count = count;
    state.hook.hook_count = count;
    state.hook.yield_on_hook = mask != 0;

    Ok(0)
}

/// Resumes a coroutine thread with no arguments.
pub fn t_resume(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Thread(co_ref) = arg(state, 0) else {
        return Err(type_error(state, 0, "thread"));
    };

    match coroutine::auxresume(state, co_ref, &[]) {
        Ok(_results) => {
            let base = state.base;
            state.stack_set(base, Val::Bool(true));
            state.top = base + 1;
            Ok(1)
        }
        Err(error_val) => {
            let base = state.base;
            state.stack_set(base, Val::Bool(false));
            state.stack_set(base + 1, error_val);
            state.top = base + 2;
            Ok(2)
        }
    }
}

/// Converts an f64 to its 8-byte native-endian binary representation.
pub fn t_d2s(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(n) = arg(state, 0) else {
        return Err(type_error(state, 0, "number"));
    };

    let bytes = n.to_ne_bytes();
    let s = state.gc.intern_string(&bytes);
    state.replace_args_with(Val::Str(s))
}

/// Converts an 8-byte native-endian binary string back to an f64.
pub fn t_s2d(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Str(str_ref) = arg(state, 0) else {
        return Err(type_error(state, 0, "string"));
    };

    let empty: &[u8] = &[];
    let data = state
        .gc
        .string_arena
        .get(str_ref)
        .map_or(empty, super::super::vm::string::LuaString::data);

    if data.len() < 8 {
        return Err(arg_error(state, 1, "string must be at least 8 bytes"));
    }

    let mut buf = [0u8; 8];
    buf.copy_from_slice(&data[..8]);
    let n = f64::from_ne_bytes(buf);

    state.replace_args_with(Val::Num(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::instructions::OpCode;

    #[test]
    fn remote_state_is_released_on_close_or_collection() -> LuaResult<()> {
        use std::sync::Arc;
        for close in [false, true] {
            let mut host = LuaState::new();
            t_newstate(&mut host)?;
            let handle = remote_arg(&host, "test")?;
            let marker = Arc::new(());
            remote_state(&mut host, handle, "test")?.set_app_data(marker.clone());
            if close {
                t_closestate(&mut host)?;
                assert_eq!(Arc::strong_count(&marker), 1);
            }
            host.pop();
            host.full_gc()?;
            assert_eq!(Arc::strong_count(&marker), 1);
        }
        Ok(())
    }

    #[test]
    fn log2_values() {
        assert_eq!(lua_o_log2(0), -1);
        assert_eq!(lua_o_log2(1), 0);
        assert_eq!(lua_o_log2(2), 1);
        assert_eq!(lua_o_log2(3), 1);
        assert_eq!(lua_o_log2(4), 2);
        assert_eq!(lua_o_log2(7), 2);
        assert_eq!(lua_o_log2(8), 3);
        assert_eq!(lua_o_log2(255), 7);
        assert_eq!(lua_o_log2(256), 8);
        assert_eq!(lua_o_log2(1024), 10);
    }

    #[test]
    fn buildop_iabc() {
        let instr = Instruction::abc(OpCode::Move, 1, 2, 0);
        let s = buildop(instr, 5, 0);
        assert!(s.contains("MOVE"));
        assert!(s.starts_with("(   5)    0 - "));
    }

    #[test]
    fn buildop_iabx() {
        let instr = Instruction::a_bx(OpCode::LoadK, 0, 1);
        let s = buildop(instr, 1, 0);
        assert!(s.contains("LOADK"));
    }

    #[test]
    fn buildop_iasbx() {
        let instr = Instruction::a_sbx(OpCode::Jmp, 0, 10);
        let s = buildop(instr, 1, 0);
        assert!(s.contains("JMP"));
        assert!(s.contains("  10"));
    }
}
