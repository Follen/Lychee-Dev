// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/voice_chat.rs and c_api/c_voice_chat_settings/forever.rs, GPL-3.0-only).
use crate::c_api::source_family;
mod bindings;
mod capture;
mod channels;
mod devices;
mod login;
mod members;
mod provider;
mod settings;
mod speak;
use super::set_table_array;
use crate::{
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
gameplay_view!(voice_state, voice_state_mut: VoiceState => voice);

#[derive(Debug, Default, Clone)]
pub struct VoiceChannel {
    pub channel_id: i32,
    pub name: String,
    pub channel_type: i32,
    pub members: Vec<VoiceMember>,
    pub club_id: String,
    pub stream_id: String,
    pub volume: f64,
    pub is_active: bool,
    pub is_muted: bool,
    pub is_transmitting: bool,
    pub is_transcribing: bool,
}
#[derive(Debug, Default, Clone)]
pub struct VoiceMember {
    pub member_id: i32,
    pub name: String,
    pub is_active_speaker: bool,
    pub volume: f64,
    pub guid: String,
    pub is_local_player: bool,
    pub is_muted_for_me: bool,
    pub energy: f64,
    pub is_active: bool,
    pub is_muted_for_all: bool,
    pub is_silenced: bool,
}
model_defaults! {
    #[derive(Debug, Clone)]
    pub struct VoiceState {
        pub transcription_allowed: bool,
        pub transcribing: bool,
        pub speak_for_me_active: bool,
        pub can_access_settings: Option<bool>,
        pub input_devices: Option<Vec<devices::VoiceAudioDevice>>,
        pub output_devices: Option<Vec<devices::VoiceAudioDevice>>,
        pub stop_count: u64,
        pub requests: Vec<speak::SpeakTextRequest>,
        pub provider: provider::Preference,
        pub session: capture::VoiceSession,
        pub using: bool,
        pub connecting: bool,
        pub messaging_lockdown: bool,
        pub connection_ready: bool,
        pub login: login::ServiceLogin,
        pub speak_for_me: bool,
        pub microphone_volume: f32 = 1.0,
        pub output_volume: f32 = 1.0,
        pub muted: bool,
        pub deafened: bool,
        pub talking: bool,
        pub enabled: bool = true,
        pub channels: Vec<VoiceChannel>,
        pub active_channel_id: Option<i32>,
        pub connection_status: i32 = 2,
        pub master_volume_scale: f64 = 1.0,
        pub is_parental_disabled: bool,
        pub remote_tts_voices: Vec<(i32, String)>,
        pub local_tts_voices: Vec<(i32, String)>,
    }
}

fn build_channel_table(state: &mut LuaState, channel_id: i32) -> Option<Val> {
    let vc = borrow_state(state).ok()?.gameplay.voice.clone();
    let ch = vc.channels.iter().find(|c| c.channel_id == channel_id)?;
    let tbl = lua_obj!(state, {
        "channelID" => ch.channel_id,
        "channelType" => ch.channel_type,
        "channelName" => { let s = state.gc.intern_string(ch.name.as_bytes()); Val::Str(s) },
        "numMembers" => ch.members.len(),
    });
    if borrow_state(state).is_ok_and(|host| host.profile.source_family.is_mainline_family()) {
        project_forever_voice_channel(state, tbl, ch, vc.active_channel_id);
    }
    Some(tbl)
}

fn get_active_channel_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = voice_state(state)?.active_channel_id;
    match id {
        Some(n) => state.push(Val::Num(n as f64)),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn get_active_channel_type(state: &mut LuaState) -> LuaResult<u32> {
    let channel_type = {
        let voice = voice_state(state)?;
        let active_channel_id = voice.active_channel_id;
        active_channel_id.and_then(|channel_id| {
            voice
                .channels
                .iter()
                .find(|channel| channel.channel_id == channel_id)
                .map(|channel| channel.channel_type)
        })
    };

    match channel_type {
        Some(channel_type) => state.push(Val::Num(channel_type as f64)),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn get_channel(state: &mut LuaState) -> LuaResult<u32> {
    let channel_id = i32::from_stack(state, 1)?;
    match build_channel_table(state, channel_id) {
        Some(tbl) => {
            lua_values!(state, tbl)
        }
        None => Ok(0),
    }
}

fn get_channels(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<i32> = voice_state(state)?
        .channels
        .iter()
        .map(|c| c.channel_id)
        .collect();
    let array = create_table(state);
    for (i, id) in ids.into_iter().enumerate() {
        if let Some(tbl) = build_channel_table(state, id) {
            set_table_array(state, array, (i + 1) as i64, tbl);
        }
    }
    lua_values!(state, array)
}

fn get_output_volume(state: &mut LuaState) -> LuaResult<u32> {
    let vol = f64::from(voice_state(state)?.output_volume);
    let value =
        if borrow_state(state).is_ok_and(|host| host.profile.source_family.is_mainline_family()) {
            (vol * 100.0).round()
        } else {
            vol
        };
    lua_values!(state, value)
}

fn is_muted(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, voice_state(state)?.muted)
}

fn is_parental_disabled(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, voice_state(state)?.is_parental_disabled)
}

pub(crate) fn project_forever_voice_channel(
    state: &mut LuaState,
    row: Val,
    channel: &VoiceChannel,
    active: Option<i32>,
) {
    let name = create_string(state, &channel.name);
    table_set(state, row, "name", name);
    let is_active = active == Some(channel.channel_id);
    table_set(state, row, "isActive", Val::Bool(is_active));
    let list = create_table(state);
    table_set(state, row, "members", list);
    for (index, member) in channel.members.iter().enumerate() {
        let entry = create_table(state);
        set_table_array(state, list, (index + 1) as i64, entry);
        project_member(state, entry, member);
    }
}

fn project_member(state: &mut LuaState, entry: Val, member: &VoiceMember) {
    lua_fields!(state, entry, {
        "name" => &member.name,
        "memberID" => member.member_id,
        "isActive" => true,
        "isSpeaking" => member.is_active_speaker,
    });
}
fn set_master_volume_scale(state: &mut LuaState) -> LuaResult<u32> {
    let scale = match stack_val(state, 1) {
        Val::Num(scale) if (0.0..=1.0).contains(&scale) => scale,
        _ => {
            return Err(runtime_error(
                "C_VoiceChat.SetMasterVolumeScale: scale must be a number in [0, 1]",
            ));
        }
    };
    voice_state_mut(state)?.master_volume_scale = scale;
    Ok(0)
}
pub(crate) fn get_tts_voices(state: &mut LuaState) -> LuaResult<u32> {
    let voices = voice_state(state)?.local_tts_voices.clone();
    push_voices(state, &voices)
}

fn push_voices(state: &mut LuaState, voices: &[(i32, String)]) -> LuaResult<u32> {
    lua_values!(
        state,
        lua_array!(state, (voice_id, name) in voices.iter() => lua_obj!(state, { "voiceID" => *voice_id, "name" => name }))
    )
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    bindings::install(state)?;
    login::install(state)?;
    channels::install(state)?;
    members::install(state)?;
    capture::install(state)?;
    provider::install(state)?;
    settings::install(state)?;
    devices::install(state)?;
    speak::install(state)?;
    c_ns!(state, "C_VoiceChat", {
        "IsSpeakForMeActive" => sim_get!(gameplay.voice.speak_for_me_active),
    })?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_VoiceChat", {
            "IsVoiceChatConnected" => sim_get!(gameplay.voice.connection_ready),
        })?;
    }
    if matches!(
        crate::lua_api::sim(state)?.profile.channel,
        lychee_core::ChannelId::Ptr2 | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_VoiceChat", {
            "IsPartyLeaderInVoiceChat" => sim_get!(|h| {
                h.gameplay.voice.connection_ready && !h.gameplay.voice.channels.is_empty()
            }),
            "TryUseHeadsetIcon" => sim_get!(|h| h.gameplay.voice.enabled && h.gameplay.voice.connection_ready),
        })?;
    }
    if source_family(state)? == crate::SourceFamily::Forever {
        voice_state_mut(state)?.enabled = false;
    }
    c_ns!(state, "C_VoiceChat", {
        "GetActiveChannelID" => get_active_channel_id,
        "GetActiveChannelType" => get_active_channel_type,
        "GetChannel" => get_channel,
        "GetChannels" => get_channels,
        "GetCurrentVoiceChatConnectionStatusCode" => sim_get!(gameplay.voice.connection_status as f64),
        "GetMasterVolumeScale" => sim_get!(gameplay.voice.master_volume_scale),
        "GetMicrophoneVolume" => sim_get!(gameplay.voice.microphone_volume as f64),
        "GetOutputVolume" => get_output_volume,
        "GetNumActiveChannels" => sim_get!(gameplay.voice.channels.len() as f64),
        "GetNumMembers" => sim_get!(|host, channel_id: i32| {
            host.gameplay.voice.channels.iter().find(|channel| channel.channel_id == channel_id)
                .map_or(0, |channel| channel.members.len()) as f64
        }),
        "IsDeafened" => sim_get!(gameplay.voice.deafened),
        "IsEnabled" => sim_get!(gameplay.voice.enabled),
        "IsMuted" => is_muted,
        "IsParentalDisabled" => is_parental_disabled,
        "IsTalking" => sim_get!(gameplay.voice.talking),
        "IsTranscriptionAllowed" => sim_get!(gameplay.voice.transcription_allowed),
        "GetTtsVoices" => get_tts_voices,
        "GetRemoteTtsVoices" => |state| {
            let voices = voice_state(state)?.remote_tts_voices.clone();
            push_voices(state, &voices)
        },
        "SetMasterVolumeScale" => set_master_volume_scale,
    })
}
