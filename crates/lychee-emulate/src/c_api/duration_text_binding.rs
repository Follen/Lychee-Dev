// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/duration_text_binding.rs, GPL-3.0-only).
use crate::{
    bridge::{stack_val, table_set_rust_fn_static},
    lua_api::methods::{
        call_function_state, create_string, create_table, registry_get, registry_set,
        table_get_static, table_set_static,
    },
};
use lychee_lua_vm::{
    LuaResult, RustFn, Val, runtime_error,
    vm::{state::LuaState, value::Userdata},
};
struct Binding;
fn fields(s: &LuaState, at: i32) -> LuaResult<Val> {
    let Val::Userdata(id) = stack_val(s, at) else {
        return Err(runtime_error("expected duration text binding"));
    };
    s.gc.userdata
        .get(id)
        .filter(|u| u.downcast_ref::<Binding>().is_some())
        .and_then(|u| u.env())
        .map(Val::Table)
        .ok_or_else(|| runtime_error("invalid duration text binding"))
}
fn reset(s: &mut LuaState, env: Val) {
    for key in [
        "font",
        "formatter",
        "duration",
        "expired",
        "zero",
        "components",
        "curve",
        "property",
    ] {
        table_set_static(s, env, key, Val::Nil);
    }
    table_set_static(s, env, "enabled", Val::Bool(false));
    let format = create_string(s, "{}");
    table_set_static(s, env, "format", format);
}
fn create(s: &mut LuaState) -> LuaResult<u32> {
    let Val::Table(mt) = registry_get(s, "durationTextBinding.mt") else {
        return Err(runtime_error("duration binding metatable missing"));
    };
    let env = create_table(s);
    let Val::Table(t) = env else { unreachable!() };
    let mut object = Userdata::with_metatable(Box::new(Binding), mt);
    object.set_env(Some(t));
    let id = s.gc.alloc_userdata(object);
    let arg = stack_val(s, 1);
    s.push(Val::Userdata(id));
    reset(s, env);
    table_set_static(s, env, "duration", arg);
    Ok(1)
}
fn set(s: &mut LuaState, key: &'static str) -> LuaResult<u32> {
    let env = fields(s, 1)?;
    let val = stack_val(s, 2);
    table_set_static(s, env, key, val);
    Ok(0)
}
fn get(s: &mut LuaState, key: &'static str) -> LuaResult<u32> {
    let env = fields(s, 1)?;
    let val = table_get_static(s, env, key);
    s.push(val);
    Ok(1)
}
fn update(s: &mut LuaState) -> LuaResult<u32> {
    let env = fields(s, 1)?;
    let font = table_get_static(s, env, "font");
    let duration = table_get_static(s, env, "duration");
    let formatter = table_get_static(s, env, "formatter");
    if duration.is_nil() || font.is_nil() || formatter.is_nil() {
        return Ok(0);
    }
    let sec = super::duration::remaining(s, duration)?;
    // Both methods are looked up through the Lua object's published metatable.
    let key = create_string(s, "FormatNumber");
    let format = s.gettable(formatter, key)?;
    let text = call_function_state(s, format, &[formatter, sec])?;
    let key = create_string(s, "SetText");
    let set_text = s.gettable(font, key)?;
    call_function_state(s, set_text, &[font, text])?;
    Ok(0)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    let mt = create_table(s);
    let Val::Table(id) = mt else { unreachable!() };
    registry_set(s, "durationTextBinding.mt", mt);
    table_set_static(s, mt, "__index", mt);
    table_set_static(s, mt, "__metatable", Val::Bool(false));
    let methods: &[(&str, RustFn)] = &[
        ("SetToDefaults", |s| {
            let env = fields(s, 1)?;
            reset(s, env);
            Ok(0)
        }),
        ("Assign", |s| {
            let dst = fields(s, 1)?;
            let src = fields(s, 2)?;
            for key in [
                "font",
                "formatter",
                "duration",
                "expired",
                "zero",
                "components",
                "curve",
                "property",
                "enabled",
                "format",
            ] {
                let val = table_get_static(s, src, key);
                table_set_static(s, dst, key, val);
            }
            Ok(0)
        }),
        ("SetFontString", |s| set(s, "font")),
        ("GetFontString", |s| get(s, "font")),
        ("SetDuration", |s| set(s, "duration")),
        ("GetDuration", |s| get(s, "duration")),
        ("SetFormatter", |s| set(s, "formatter")),
        ("SetExpiredText", |s| set(s, "expired")),
        ("GetExpiredText", |s| get(s, "expired")),
        ("SetZeroDurationText", |s| set(s, "zero")),
        ("GetZeroDurationText", |s| get(s, "zero")),
        ("SetTextFormat", |s| {
            let env = fields(s, 1)?;
            table_set_static(s, env, "components", stack_val(s, 3));
            set(s, "format")
        }),
        ("SetTextColorCurve", |s| {
            let env = fields(s, 1)?;
            table_set_static(s, env, "property", stack_val(s, 3));
            set(s, "curve")
        }),
        ("SetEnabled", |s| {
            let enabled = stack_val(s, 2).is_truthy();
            let env = fields(s, 1)?;
            table_set_static(s, env, "enabled", Val::Bool(enabled));
            if enabled { update(s) } else { Ok(0) }
        }),
        ("IsEnabled", |s| get(s, "enabled")),
        ("UpdateFontString", update),
    ];
    for &(name, f) in methods {
        table_set_rust_fn_static(s, id, name, f)?;
    }
    super::register_namespace(
        s,
        "C_DurationUtil",
        &[("CreateDurationTextBinding", create)],
    )
}
