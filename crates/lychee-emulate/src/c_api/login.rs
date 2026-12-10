// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_login.rs, GPL-3.0-only).
use crate::lua_api::methods::{create_table, table_set};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug)]
pub struct LoginState {
    pub aurora_state: i32,
    pub connected: bool,
    pub connection_state: i32,
    pub realm_list_available: bool,
    pub realms_cheat_button_visible: bool,
    pub selected_experience_preset: bool,
    pub logon_queue: Option<(i32, i32)>,
}
impl Default for LoginState {
    fn default() -> Self {
        Self {
            aurora_state: 1,
            connected: true,
            connection_state: 1,
            realm_list_available: false,
            realms_cheat_button_visible: false,
            selected_experience_preset: false,
            logon_queue: None,
        }
    }
}
fn c_login_is_login_ready(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(true));
    Ok(1)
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
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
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
    for (key, value) in [
        ("auroraState", Val::Num(f64::from(aurora))),
        ("connectedToWoW", Val::Bool(connected)),
        ("wowConnectionState", Val::Num(f64::from(connection))),
        ("hasRealmList", Val::Bool(realms)),
        ("waitingForRealmList", Val::Bool(false)),
        ("superDistrictChoicePending", Val::Bool(false)),
        ("keepingCharacterListOnRealmJoin", Val::Bool(false)),
        ("waitingForRuleSets", Val::Bool(false)),
        (
            "hasSelectedExperiencePreset",
            Val::Bool(has_selected_preset),
        ),
    ] {
        table_set(state, result, key, value);
    }
    state.push(result);
    Ok(1)
}

fn push_standard_login_state(
    state: &mut LuaState,
    (aurora, connected, connection, realms): (i32, bool, i32, bool),
) -> LuaResult<u32> {
    state.push(Val::Num(f64::from(aurora)));
    state.push(Val::Bool(connected));
    state.push(Val::Num(f64::from(connection)));
    state.push(Val::Bool(realms));
    state.push(Val::Bool(false));
    Ok(5)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_Login",
            &[("GetLogonQueueInfo", |s| {
                let queue = sim(s)?.gameplay.glue_login.logon_queue;
                let values = match queue {
                    Some((pos, seconds)) if pos > 1 => (true, pos - 1, seconds),
                    _ => (false, 0, 0),
                };
                crate::bridge::IntoStack::into_stack(values, s)
            })],
        )?;
    }
    super::register_namespace(
        state,
        "C_Login",
        &[
            ("IsLoginReady", c_login_is_login_ready),
            ("GetState", c_login_get_state),
        ],
    )
}
