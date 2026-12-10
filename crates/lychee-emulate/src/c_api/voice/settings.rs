// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_settings.rs, GPL-3.0-only).
use super::*;
const MODE_CVAR: &str = "VoiceCommunicationMode";
const VAD_CVAR: &str = "VoiceVADSensitivity";
const VOICE_MAX_VALUE: f64 = 100.;
fn read_cvar(s: &LuaState, key: &str) -> LuaResult<Option<String>> {
    let host = borrow_state(s)?;
    Ok(host
        .cvars
        .get(&host.world, host.data_provider.as_ref(), key))
}
pub(super) fn write_cvar(s: &LuaState, key: &str, value: String) -> LuaResult<()> {
    let mut host = borrow_state_mut(s)?;
    let crate::SimState { cvars, world, .. } = &mut *host;
    cvars.set(world, key, value);
    Ok(())
}
fn query_settings_access(state: &mut LuaState) -> LuaResult<u32> {
    let access = borrow_state(state)?.gameplay.voice.can_access_settings;
    let access = access.ok_or_else(|| {
        runtime_error("C_VoiceChat.CanAccessSettings: settings access has not been supplied")
    })?;
    state.push(Val::Bool(access));
    Ok(1)
}

fn input_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = f64::from(borrow_state(state)?.gameplay.voice.microphone_volume);
    state.push(Val::Num((volume * VOICE_MAX_VALUE).round()));
    Ok(1)
}

fn set_input_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = read_slider_value(state)?;
    borrow_state_mut(state)?.gameplay.voice.microphone_volume = (volume / VOICE_MAX_VALUE) as f32;
    write_cvar(state, "VoiceInputVolume", volume.to_string())?;
    Ok(0)
}

fn read_slider_value(state: &LuaState) -> LuaResult<f64> {
    let value = f64::from_stack(state, 1)?;
    if !(0.0..=VOICE_MAX_VALUE).contains(&value) {
        return Err(runtime_error(
            "Voice slider value must be between 0 and 100",
        ));
    }
    Ok(value)
}

fn query_numeric_cvar(state: &mut LuaState, name: &str) -> LuaResult<u32> {
    let value = read_cvar(state, name)?.and_then(|value| value.parse::<f64>().ok());
    state.push(value.map_or(Val::Nil, Val::Num));
    Ok(1)
}

fn vad_sensitivity(state: &mut LuaState) -> LuaResult<u32> {
    query_numeric_cvar(state, VAD_CVAR)
}

fn set_vad_sensitivity(state: &mut LuaState) -> LuaResult<u32> {
    let sensitivity = read_slider_value(state)?;
    write_cvar(state, VAD_CVAR, sensitivity.to_string())?;
    Ok(0)
}

fn communication_mode(state: &mut LuaState) -> LuaResult<u32> {
    query_numeric_cvar(state, MODE_CVAR)
}

fn set_communication_mode(state: &mut LuaState) -> LuaResult<u32> {
    let mode = i32::from_stack(state, 1)?;
    // CommunicationMode enum: PushToTalk = 0, OpenMic = 1.
    if !matches!(mode, 0 | 1) {
        return Err(runtime_error("Invalid CommunicationMode"));
    }
    let previous = read_cvar(state, MODE_CVAR)?;
    let value = mode.to_string();
    if previous.as_deref() != Some(value.as_str()) {
        write_cvar(state, MODE_CVAR, value)?;
        crate::lua_api::frame::event(
            state,
            "VOICE_CHAT_COMMUNICATION_MODE_CHANGED",
            &[Val::Num(f64::from(mode))],
        )?;
    }
    Ok(0)
}

fn apply_muted(state: &mut LuaState, muted: bool) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    if sim.gameplay.voice.muted != muted {
        sim.gameplay.voice.muted = muted;
        drop(sim);
        crate::lua_api::frame::event(state, "VOICE_CHAT_MUTED_CHANGED", &[Val::Bool(muted)])?;
    }
    Ok(0)
}

fn apply_deafened(state: &mut LuaState, deafened: bool) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    if sim.gameplay.voice.deafened != deafened {
        sim.gameplay.voice.deafened = deafened;
        drop(sim);
        crate::lua_api::frame::event(state, "VOICE_CHAT_DEAFENED_CHANGED", &[Val::Bool(deafened)])?;
    }
    Ok(0)
}

fn set_muted(state: &mut LuaState) -> LuaResult<u32> {
    apply_muted(state, bool::from_stack(state, 1)?)
}

fn set_deafened(state: &mut LuaState) -> LuaResult<u32> {
    apply_deafened(state, bool::from_stack(state, 1)?)
}

fn toggle_muted(state: &mut LuaState) -> LuaResult<u32> {
    let muted = borrow_state(state)?.gameplay.voice.muted;
    apply_muted(state, !muted)
}

fn toggle_deafened(state: &mut LuaState) -> LuaResult<u32> {
    let deafened = borrow_state(state)?.gameplay.voice.deafened;
    apply_deafened(state, !deafened)
}

fn set_output_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = read_slider_value(state)?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.voice.output_volume = (volume / VOICE_MAX_VALUE) as f32;
    drop(sim);
    write_cvar(state, "VoiceOutputVolume", volume.to_string())?;
    Ok(0)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_VoiceChat",
        &[("CanAccessSettings", query_settings_access)],
    )?;
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_VoiceChat",
            &[
                ("SetOutputVolume", set_output_volume),
                ("GetInputVolume", input_volume),
                ("SetInputVolume", set_input_volume),
                ("GetVADSensitivity", vad_sensitivity),
                ("SetVADSensitivity", set_vad_sensitivity),
                ("GetCommunicationMode", communication_mode),
                ("SetCommunicationMode", set_communication_mode),
                ("SetMuted", set_muted),
                ("SetDeafened", set_deafened),
                ("ToggleMuted", toggle_muted),
                ("ToggleDeafened", toggle_deafened),
            ],
        )?;
    }
    Ok(())
}
