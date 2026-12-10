// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (real/modifier_keys, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult};
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    for name in [
        "IsShiftKeyDown",
        "IsLeftShiftKeyDown",
        "IsRightShiftKeyDown",
    ] {
        lua.register_function(name, |s| {
            let down = sim(s)?.gameplay.keyboard.shift;
            down.into_stack(s)
        })?;
    }
    for name in ["IsAltKeyDown", "IsLeftAltKeyDown", "IsRightAltKeyDown"] {
        lua.register_function(name, |s| {
            let down = sim(s)?.gameplay.keyboard.alt;
            down.into_stack(s)
        })?;
    }
    for name in [
        "IsControlKeyDown",
        "IsLeftControlKeyDown",
        "IsRightControlKeyDown",
    ] {
        lua.register_function(name, |s| {
            let down = sim(s)?.gameplay.keyboard.control;
            down.into_stack(s)
        })?;
    }
    lua.register_function("IsModifierKeyDown", |s| {
        let sim = sim(s)?;
        let keys = &sim.gameplay.keyboard;
        let down = keys.shift || keys.control || keys.alt;
        drop(sim);
        down.into_stack(s)
    })?;
    lua.register_function("IsKeyDown", |s| {
        let key = String::from_stack(s, 1)?.to_ascii_uppercase();
        if key.is_empty() {
            return Ok(0);
        }
        let down = sim(s)?.gameplay.keyboard.pressed.contains(&key);
        down.into_stack(s)
    })
}
