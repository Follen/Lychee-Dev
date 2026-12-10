// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/voice_chat.rs and c_api/c_voice_chat_settings/forever.rs, GPL-3.0-only).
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
    pub microphone_volume: f32,
    pub output_volume: f32,
    pub muted: bool,
    pub deafened: bool,
    pub talking: bool,
    pub enabled: bool,
    pub channels: Vec<VoiceChannel>,
    pub active_channel_id: Option<i32>,
    pub connection_status: i32,
    pub master_volume_scale: f64,
    pub is_parental_disabled: bool,
    pub remote_tts_voices: Vec<(i32, String)>,
    pub local_tts_voices: Vec<(i32, String)>,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            transcription_allowed: false,
            transcribing: false,
            speak_for_me_active: false,
            can_access_settings: Default::default(),
            input_devices: Default::default(),
            output_devices: Default::default(),
            stop_count: Default::default(),
            requests: Default::default(),
            provider: Default::default(),
            session: Default::default(),
            using: false,
            connecting: false,
            messaging_lockdown: false,
            connection_ready: false,
            login: Default::default(),
            speak_for_me: false,
            microphone_volume: 1.0,
            output_volume: 1.0,
            muted: false,
            deafened: false,
            talking: false,
            enabled: true,
            channels: Vec::new(),
            active_channel_id: None,
            connection_status: 2,
            master_volume_scale: 1.0,
            is_parental_disabled: false,
            remote_tts_voices: Vec::new(),
            local_tts_voices: Vec::new(),
        }
    }
}

fn build_channel_table(state: &mut LuaState, channel_id: i32) -> Option<Val> {
    let vc = borrow_state(state).ok()?.gameplay.voice.clone();
    let ch = vc.channels.iter().find(|c| c.channel_id == channel_id)?;
    let tbl = create_table(state);
    table_set(state, tbl, "channelID", Val::Num(ch.channel_id as f64));
    table_set(state, tbl, "channelType", Val::Num(ch.channel_type as f64));
    let name_val = {
        let s = state.gc.intern_string(ch.name.as_bytes());
        Val::Str(s)
    };
    table_set(state, tbl, "channelName", name_val);
    table_set(state, tbl, "numMembers", Val::Num(ch.members.len() as f64));
    if borrow_state(state).is_ok_and(|host| host.profile.source_family.is_mainline_family()) {
        project_forever_voice_channel(state, tbl, ch, vc.active_channel_id);
    }
    Some(tbl)
}

fn get_active_channel_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.voice.active_channel_id;
    match id {
        Some(n) => state.push(Val::Num(n as f64)),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn get_active_channel_type(state: &mut LuaState) -> LuaResult<u32> {
    let channel_type = {
        let sim = borrow_state(state)?;
        let active_channel_id = sim.gameplay.voice.active_channel_id;
        active_channel_id.and_then(|channel_id| {
            sim.gameplay
                .voice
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
            state.push(tbl);
            Ok(1)
        }
        None => Ok(0),
    }
}

fn get_channels(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<i32> = borrow_state(state)?
        .gameplay
        .voice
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
    state.push(array);
    Ok(1)
}

fn get_current_voice_chat_connection_status_code(state: &mut LuaState) -> LuaResult<u32> {
    let code = borrow_state(state)?.gameplay.voice.connection_status;
    state.push(Val::Num(code as f64));
    Ok(1)
}

fn get_master_volume_scale(state: &mut LuaState) -> LuaResult<u32> {
    let scale = borrow_state(state)?.gameplay.voice.master_volume_scale;
    state.push(Val::Num(scale));
    Ok(1)
}

fn get_microphone_volume(state: &mut LuaState) -> LuaResult<u32> {
    let vol = borrow_state(state)?.gameplay.voice.microphone_volume;
    state.push(Val::Num(vol as f64));
    Ok(1)
}

fn get_output_volume(state: &mut LuaState) -> LuaResult<u32> {
    let vol = f64::from(borrow_state(state)?.gameplay.voice.output_volume);
    let value =
        if borrow_state(state).is_ok_and(|host| host.profile.source_family.is_mainline_family()) {
            (vol * 100.0).round()
        } else {
            vol
        };
    state.push(Val::Num(value));
    Ok(1)
}

fn get_num_active_channels(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.voice.channels.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_num_members(state: &mut LuaState) -> LuaResult<u32> {
    let channel_id = i32::from_stack(state, 1)?;
    let count = borrow_state(state)?
        .gameplay
        .voice
        .channels
        .iter()
        .find(|c| c.channel_id == channel_id)
        .map(|c| c.members.len())
        .unwrap_or(0);
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn is_deafened(state: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(state)?.gameplay.voice.deafened;
    state.push(Val::Bool(v));
    Ok(1)
}

fn is_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(state)?.gameplay.voice.enabled;
    state.push(Val::Bool(v));
    Ok(1)
}

fn is_muted(state: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(state)?.gameplay.voice.muted;
    state.push(Val::Bool(v));
    Ok(1)
}

fn is_parental_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(state)?.gameplay.voice.is_parental_disabled;
    state.push(Val::Bool(v));
    Ok(1)
}

fn is_talking(state: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(state)?.gameplay.voice.talking;
    state.push(Val::Bool(v));
    Ok(1)
}

fn is_transcription_allowed(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?.gameplay.voice.transcription_allowed;
    state.push(Val::Bool(enabled));
    Ok(1)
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
    let name = create_string(state, &member.name);
    table_set(state, entry, "name", name);
    table_set(
        state,
        entry,
        "memberID",
        Val::Num(f64::from(member.member_id)),
    );
    table_set(state, entry, "isActive", Val::Bool(true));
    table_set(
        state,
        entry,
        "isSpeaking",
        Val::Bool(member.is_active_speaker),
    );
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
    borrow_state_mut(state)?.gameplay.voice.master_volume_scale = scale;
    Ok(0)
}
pub(crate) fn get_tts_voices(state: &mut LuaState) -> LuaResult<u32> {
    let voices = borrow_state(state)?.gameplay.voice.local_tts_voices.clone();
    push_voices(state, &voices)
}

fn get_remote_tts_voices(state: &mut LuaState) -> LuaResult<u32> {
    let voices = borrow_state(state)?
        .gameplay
        .voice
        .remote_tts_voices
        .clone();
    push_voices(state, &voices)
}

fn push_voices(state: &mut LuaState, voices: &[(i32, String)]) -> LuaResult<u32> {
    let list = create_table(state);
    for (index, (voice_id, name)) in voices.iter().enumerate() {
        let entry = create_table(state);
        table_set(state, entry, "voiceID", Val::Num(f64::from(*voice_id)));
        let name = create_string(state, name);
        table_set(state, entry, "name", name);
        set_table_array(state, list, index as i64 + 1, entry);
    }
    state.push(list);
    Ok(1)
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
    super::register_namespace(
        state,
        "C_VoiceChat",
        &[("IsSpeakForMeActive", query_activity)],
    )?;
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        super::register_namespace(
            state,
            "C_VoiceChat",
            &[("IsVoiceChatConnected", query_connection)],
        )?;
    }
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::Forever {
        borrow_state_mut(state)?.gameplay.voice.enabled = false;
    }
    super::register_namespace(
        state,
        "C_VoiceChat",
        &[
            ("GetActiveChannelID", get_active_channel_id),
            ("GetActiveChannelType", get_active_channel_type),
            ("GetChannel", get_channel),
            ("GetChannels", get_channels),
            (
                "GetCurrentVoiceChatConnectionStatusCode",
                get_current_voice_chat_connection_status_code,
            ),
            ("GetMasterVolumeScale", get_master_volume_scale),
            ("GetMicrophoneVolume", get_microphone_volume),
            ("GetOutputVolume", get_output_volume),
            ("GetNumActiveChannels", get_num_active_channels),
            ("GetNumMembers", get_num_members),
            ("IsDeafened", is_deafened),
            ("IsEnabled", is_enabled),
            ("IsMuted", is_muted),
            ("IsParentalDisabled", is_parental_disabled),
            ("IsTalking", is_talking),
            ("IsTranscriptionAllowed", is_transcription_allowed),
            ("GetTtsVoices", get_tts_voices),
            ("GetRemoteTtsVoices", get_remote_tts_voices),
            ("SetMasterVolumeScale", set_master_volume_scale),
        ],
    )
}

fn query_activity(state: &mut LuaState) -> LuaResult<u32> {
    let active = borrow_state(state)?.gameplay.voice.speak_for_me_active;
    state.push(Val::Bool(active));
    Ok(1)
}

fn query_connection(state: &mut LuaState) -> LuaResult<u32> {
    let connected = borrow_state(state)?.gameplay.voice.connection_ready;
    state.push(Val::Bool(connected));
    Ok(1)
}
