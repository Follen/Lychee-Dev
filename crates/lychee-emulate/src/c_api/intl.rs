// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_intl, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, runtime_error, vm::state::LuaState};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    use lychee_lua_vm::LuaApiMut;
    state.register_function("strcmputf8i", |s| {
        let a = String::from_stack(s, 1)?.to_lowercase();
        let b = String::from_stack(s, 2)?.to_lowercase();
        collate(s, &a, &b)
    })?;
    super::register_namespace(
        state,
        "C_Intl",
        &[
            ("GetCurrentLocale", locale),
            ("FormatNumber", format_number),
            ("CompareStrings", compare),
        ],
    )
}
fn locale(state: &mut LuaState) -> LuaResult<u32> {
    let locale = sim(state)?.profile.locale.clone();
    locale.into_stack(state)
}
fn format_number(state: &mut LuaState) -> LuaResult<u32> {
    let value = f64::from_stack(state, 1)?;
    let style = i32::from_stack(state, 2)?;
    let result = {
        let s = sim(state)?;
        let locale = &s.profile.locale;
        match style {
            0 => s.intl_provider.format_number(locale, value),
            2 => s.intl_provider.format_percent(locale, value),
            _ => return Err(runtime_error("unsupported C_Intl number style")),
        }
    };
    result
        .ok_or_else(|| runtime_error("ICU number formatter unavailable"))?
        .into_stack(state)
}
fn compare(state: &mut LuaState) -> LuaResult<u32> {
    let a = String::from_stack(state, 1)?;
    let b = String::from_stack(state, 2)?;
    let strength = i32::from_stack(state, 3)?;
    if strength != 2 {
        return Err(runtime_error(
            "only default tertiary collation is available",
        ));
    }
    collate(state, &a, &b)
}
fn collate(state: &mut LuaState, a: &str, b: &str) -> LuaResult<u32> {
    let result = {
        let s = sim(state)?;
        s.intl_provider.compare_collation(&s.profile.locale, a, b)
    };
    (result.ok_or_else(|| runtime_error("ICU collation unavailable"))? as i32).into_stack(state)
}
