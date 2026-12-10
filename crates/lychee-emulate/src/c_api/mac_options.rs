// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_mac_options.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::methods::create_string_static;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

const OS_SHORTCUTS_CVAR: &str = "MacDisableOsShortcuts";

const GAME_BUNDLE_NAME: &str = "World of Warcraft";

fn are_os_shortcuts_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let requested = {
        let host = sim(state)?;
        host.cvars
            .get(&host.world, &*host.data_provider, OS_SHORTCUTS_CVAR)
            .as_deref()
            .is_some_and(crate::cvars::CVarStorage::bool_value)
    };
    lua_values!(state, Val::Bool(requested), Val::Bool(false))
}

fn set_os_shortcuts_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disable = !matches!(stack_val(state, 1), Val::Nil | Val::Bool(false));
    let value = if disable { "1" } else { "0" };
    let mut host = crate::lua_api::sim_mut(state)?;
    let host = &mut *host;
    host.cvars
        .set(&mut host.world, OS_SHORTCUTS_CVAR, value.to_owned());
    Ok(0)
}

fn permission_not_granted(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, Val::Bool(false))
}

fn open_system_panel(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}
c_ns_fns! { install, "C_MacOptions";
    "AreOSShortcutsDisabled" => are_os_shortcuts_disabled,
    "GetGameBundleName" => lua_get!(|state| create_string_static(state, GAME_BUNDLE_NAME)),
    "HasNewStyleInputMonitoring" => permission_not_granted,
    "IsInputMonitoringEnabled" => permission_not_granted,
    "IsMicrophoneEnabled" => permission_not_granted,
    "IsUniversalAccessEnabled" => permission_not_granted,
    "OpenInputMonitoring" => open_system_panel,
    "OpenMicrophoneRequestDialogue" => open_system_panel,
    "OpenUniversalAccess" => open_system_panel,
    "SetOSShortcutsDisabled" => set_os_shortcuts_disabled,
}
