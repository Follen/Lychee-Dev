// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/real/debug_environment.rs, GPL-3.0-only).
use super::*;

pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetCallstackHeight", |s| (s.ci as u32).into_stack(s))?;
    lua.register_function("GetErrorCallstackHeight", |s| {
        let height = sim(s)?.error_callstack_height;
        height.into_stack(s)
    })?;
    lua.register_function("SetErrorCallstackHeight", |s| {
        let height = Option::<f64>::from_stack(s, 1)?;
        sim_mut(s)?.error_callstack_height = height;
        Ok(0)
    })?;
    lua.register_function("debugstack", debugstack)?;
    lua.register_function("debuglocals", debuglocals)?;
    lua.register_function("addframetext", |s| {
        let message = String::from_stack(s, 1)?;
        if let Some(error) = message.strip_prefix("Lua Error: ") {
            sim_mut(s)?.lua_errors.push(error.to_owned());
        } else {
            sim_mut(s)?.prints.push(message);
        }
        Ok(0)
    })
}

fn debugstack(s: &mut LuaState) -> LuaResult<u32> {
    let start = Option::<u32>::from_stack(s, 1)?.unwrap_or(1) as usize;
    let top = Option::<u32>::from_stack(s, 2)?.unwrap_or(12) as usize;
    let bottom = Option::<u32>::from_stack(s, 3)?.unwrap_or(10) as usize;
    let mut lines = Vec::new();
    for frame in s.call_stack[..=s.ci].iter().rev().skip(start) {
        let Val::Function(f) = s.stack_get(frame.func) else {
            continue;
        };
        if let Some(closure) = s.gc.closures.get(f).and_then(|f| f.as_lua()) {
            let proto = &closure.proto;
            let line = proto
                .line_info
                .get(frame.saved_pc.saturating_sub(1))
                .copied()
                .unwrap_or(0);
            lines.push(format!("{}:{line}", proto.source.trim_start_matches('@')));
        } else {
            lines.push("[C]".to_owned());
        }
    }
    if lines.len() > top.saturating_add(bottom) {
        lines.splice(top..lines.len() - bottom, ["...".to_owned()]);
    }
    lines.join("\n").into_stack(s)
}

fn debuglocals(s: &mut LuaState) -> LuaResult<u32> {
    let level = Option::<u32>::from_stack(s, 1)?.unwrap_or(1) as usize;
    let skip_objects = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
    let mut lines = Vec::new();
    if let Some(index) = s.ci.checked_sub(level) {
        let frame = &s.call_stack[index];
        let origin = lychee_lua_vm::api::stack_taint_origin(s);
        if (origin.is_none() || origin == frame.taint.as_deref())
            && let Val::Function(f) = s.stack_get(frame.func)
            && let Some(closure) = s.gc.closures.get(f).and_then(|f| f.as_lua())
        {
            let proto = &closure.proto;
            let pc = frame.saved_pc.saturating_sub(1);
            for i in 1..=proto.local_vars.len() {
                let Some(name) = lychee_lua_vm::vm::debug_info::get_local_name(proto, i, pc) else {
                    break;
                };
                let v = s.stack_get(frame.base + i - 1);
                if name.starts_with('(') || lychee_lua_vm::table_security::is_secret_value(s, v) {
                    continue;
                }
                let display = match v {
                    Val::Str(_) => val_to_string(s, v).unwrap_or_default(),
                    Val::Bool(_) | Val::Nil | Val::Num(_) => v.to_string(),
                    _ if skip_objects => continue,
                    _ => v.type_name().to_owned(),
                };
                lines.push(format!("{name} = {display}"));
            }
        }
    }
    lines.join("\n").into_stack(s)
}
