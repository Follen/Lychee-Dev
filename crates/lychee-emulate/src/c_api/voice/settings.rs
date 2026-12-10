// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_settings.rs, GPL-3.0-only).
use super::*;
use crate::c_api::source_family;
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
    let access = super::voice_state(state)?.can_access_settings;
    let access = access.ok_or_else(|| {
        runtime_error("C_VoiceChat.CanAccessSettings: settings access has not been supplied")
    })?;
    lua_values!(state, access)
}

fn set_input_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = read_slider_value(state)?;
    super::voice_state_mut(state)?.microphone_volume = (volume / VOICE_MAX_VALUE) as f32;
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
    lua_values!(state, value.map_or(Val::Nil, Val::Num))
}

fn set_vad_sensitivity(state: &mut LuaState) -> LuaResult<u32> {
    let sensitivity = read_slider_value(state)?;
    write_cvar(state, VAD_CVAR, sensitivity.to_string())?;
    Ok(0)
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
    let mut voice = super::voice_state_mut(state)?;
    if voice.muted != muted {
        voice.muted = muted;
        drop(voice);
        crate::lua_api::frame::event(state, "VOICE_CHAT_MUTED_CHANGED", &[Val::Bool(muted)])?;
    }
    Ok(0)
}

fn apply_deafened(state: &mut LuaState, deafened: bool) -> LuaResult<u32> {
    let mut voice = super::voice_state_mut(state)?;
    if voice.deafened != deafened {
        voice.deafened = deafened;
        drop(voice);
        crate::lua_api::frame::event(state, "VOICE_CHAT_DEAFENED_CHANGED", &[Val::Bool(deafened)])?;
    }
    Ok(0)
}

fn set_output_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = read_slider_value(state)?;
    let mut voice = super::voice_state_mut(state)?;
    voice.output_volume = (volume / VOICE_MAX_VALUE) as f32;
    drop(voice);
    write_cvar(state, "VoiceOutputVolume", volume.to_string())?;
    Ok(0)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    c_ns!(s, "C_VoiceChat", { "CanAccessSettings" => query_settings_access })?;
    if source_family(s)?.is_mainline_family() {
        c_ns!(s, "C_VoiceChat", {
            "SetOutputVolume" => set_output_volume,
            "GetInputVolume" => |state| {
                let volume = f64::from(super::voice_state(state)?.microphone_volume);
                lua_values!(state, (volume * VOICE_MAX_VALUE).round())
            },
            "SetInputVolume" => set_input_volume,
            "GetVADSensitivity" => |state| query_numeric_cvar(state, VAD_CVAR),
            "SetVADSensitivity" => set_vad_sensitivity,
            "GetCommunicationMode" => |state| query_numeric_cvar(state, MODE_CVAR),
            "SetCommunicationMode" => set_communication_mode,
            "SetMuted" => |state| apply_muted(state, bool::from_stack(state, 1)?),
            "SetDeafened" => |state| apply_deafened(state, bool::from_stack(state, 1)?),
            "ToggleMuted" => |state| {
                let muted = super::voice_state(state)?.muted;
                apply_muted(state, !muted)
            },
            "ToggleDeafened" => |state| {
                let deafened = super::voice_state(state)?.deafened;
                apply_deafened(state, !deafened)
            },
        })?;
    }
    Ok(())
}
