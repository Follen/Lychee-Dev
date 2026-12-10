// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_login.rs, GPL-3.0-only).
use crate::c_api::source_family;
use crate::lua_api::methods::create_table;
use crate::lua_api::sim;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

model_defaults! {
    #[derive(Debug)]
    pub struct LoginState {
        pub aurora_state: i32 = 1,
        pub connected: bool = true,
        pub connection_state: i32 = 1,
        pub realm_list_available: bool,
        pub realms_cheat_button_visible: bool,
        pub selected_experience_preset: bool,
        pub logon_queue: Option<(i32, i32)>,
    }
}
fn c_login_get_state(state: &mut LuaState) -> LuaResult<u32> {
    let values = {
        let host = sim(state)?;
        let login = &host.gameplay.glue_login;
        (
            login.aurora_state,
            login.connected,
            if host.profile.source_family.is_classic_family() {
                0
            } else {
                login.connection_state
            },
            login.realm_list_available,
        )
    };
    if source_family(state)? == crate::SourceFamily::Forever {
        return push_wow_forever_login_state(state, values);
    }
    push_standard_login_state(state, values)
}

fn push_wow_forever_login_state(
    state: &mut LuaState,
    (aurora, connected, connection, realms): (i32, bool, i32, bool),
) -> LuaResult<u32> {
    let has_selected_preset = sim(state)?.gameplay.glue_login.selected_experience_preset;
    let result = create_table(state);
    lua_fields!(state, result, table_set; {
        "auroraState" => aurora,
        "connectedToWoW" => connected,
        "wowConnectionState" => connection,
        "hasRealmList" => realms,
        "waitingForRealmList" => false,
        "superDistrictChoicePending" => false,
        "keepingCharacterListOnRealmJoin" => false,
        "waitingForRuleSets" => false,
        "hasSelectedExperiencePreset" => has_selected_preset,
    });
    lua_values!(state, result)
}

fn push_standard_login_state(
    state: &mut LuaState,
    (aurora, connected, connection, realms): (i32, bool, i32, bool),
) -> LuaResult<u32> {
    lua_values!(state, aurora, connected, connection, realms, false)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_Login", {
            "GetLogonQueueInfo" => |s| {
                let queue = sim(s)?.gameplay.glue_login.logon_queue;
                let values = match queue {
                    Some((pos, seconds)) if pos > 1 => (true, pos - 1, seconds),
                    _ => (false, 0, 0),
                };
                crate::bridge::IntoStack::into_stack(values, s)
            },
        })?;
    }
    c_ns!(state, "C_Login", {
        "IsLoginReady" => sim_const!(true),
        "GetState" => c_login_get_state,
    })
}
