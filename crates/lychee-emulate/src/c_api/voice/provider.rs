// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/startup_service_observations.rs, GPL-3.0-only).
use super::*;
#[derive(Clone, Debug, Default)]
pub struct Preference {
    pub active_voice_provider_id: u8,
    pub preferred_voice_provider_id: u8,
    pub party_voice_provider_id: Option<u8>,
}
fn active_voice_provider(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?
        .gameplay
        .voice
        .provider
        .active_voice_provider_id;
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}

fn preferred_locales(state: &mut LuaState) -> LuaResult<u32> {
    let rows = borrow_state(state)?
        .gameplay
        .account
        .preferred_locales
        .clone();
    let ids = create_table(state);
    let names = create_table(state);
    for (index, (id, name)) in rows.into_iter().enumerate() {
        let name = create_string(state, &name);
        crate::c_api::set_table_array(state, ids, index as i64 + 1, Val::Num(f64::from(id)));
        crate::c_api::set_table_array(state, names, index as i64 + 1, name);
    }
    state.push(ids);
    state.push(names);
    Ok(2)
}

fn discord_voice_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?.gameplay.discord.voice_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn provider_id(state: &LuaState, index: i32) -> LuaResult<u8> {
    match stack_val(state, index) {
        Val::Num(0.0) => Ok(0),
        Val::Num(1.0) => Ok(1),
        _ => Err(runtime_error("expected Legacy or Discord voice provider")),
    }
}

fn select_provider(state: &mut LuaState) -> LuaResult<u32> {
    let id = provider_id(state, 1)?;
    change_provider(state, id)?;
    state.push(Val::Bool(true));
    Ok(1)
}

fn restore_provider(state: &mut LuaState) -> LuaResult<u32> {
    let id = {
        let sim = borrow_state(state)?;
        let preferences = &sim.gameplay.voice.provider;
        preferences
            .party_voice_provider_id
            .unwrap_or(preferences.preferred_voice_provider_id)
    };
    let changed = change_provider(state, id)?;
    state.push(Val::Bool(changed));
    Ok(1)
}

fn change_provider(state: &mut LuaState, id: u8) -> LuaResult<bool> {
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let provider = &mut sim.gameplay.voice.provider.active_voice_provider_id;
        let changed = *provider != id;
        *provider = id;
        changed
    };
    if changed {
        crate::lua_api::frame::event(
            state,
            "VOICE_CHAT_ACTIVE_VOICE_PROVIDER_CHANGED",
            &[Val::Num(f64::from(id))],
        )?;
    }
    Ok(changed)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_AccountServices",
            &[("GetPreferredLocales", preferred_locales)],
        )?;
        crate::c_api::register_namespace(
            s,
            "C_Discord",
            &[("IsVoiceEnabled", discord_voice_enabled)],
        )?;
        crate::c_api::register_namespace(
            s,
            "C_VoiceChat",
            &[
                ("GetActiveVoiceProviderID", active_voice_provider),
                ("SetActiveVoiceProvider", select_provider),
                ("RestoreActiveVoiceProvider", restore_provider),
            ],
        )?;
    }
    Ok(())
}
