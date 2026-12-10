// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_settings/forever.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::frame::event as dispatch_event_now;
#[derive(Debug, Default, Clone)]
pub struct VoiceSession {
    pub capture_listens_to_local_user: Option<bool>,
    pub discovery_pending: bool,
    pub silenced: bool,
    pub parental_muted: bool,
}
const OPERATION_PENDING: f64 = 1.0;
const ALREADY_LOGGED_IN: f64 = 6.0;
const DISABLED: f64 = 18.0;
fn activate(state: &mut LuaState) -> LuaResult<u32> {
    let channel = i32::from_stack(state, 1)?;
    activate_channel(state, channel)?;
    Ok(0)
}

fn activate_channel(state: &mut LuaState, channel: i32) -> LuaResult<()> {
    let previous = {
        let mut sim = borrow_state_mut(state)?;
        let voice = &mut sim.gameplay.voice;
        if voice.active_channel_id == Some(channel)
            || !voice.channels.iter().any(|row| row.channel_id == channel)
        {
            return Ok(());
        }
        voice.using = true;
        voice.active_channel_id.replace(channel)
    };
    if let Some(old) = previous {
        dispatch_event_now(
            state,
            "VOICE_CHAT_CHANNEL_DEACTIVATED",
            &[Val::Num(f64::from(old))],
        )?;
    }
    dispatch_event_now(
        state,
        "VOICE_CHAT_CHANNEL_ACTIVATED",
        &[Val::Num(f64::from(channel))],
    )
}

fn deactivate(state: &mut LuaState) -> LuaResult<u32> {
    let channel = i32::from_stack(state, 1)?;
    if borrow_state(state)?.gameplay.voice.active_channel_id == Some(channel) {
        clear_active_channel(state)?;
    }
    Ok(0)
}

fn clear_active_channel(state: &mut LuaState) -> LuaResult<()> {
    let old = {
        let mut sim = borrow_state_mut(state)?;
        sim.gameplay.voice.using = false;
        sim.gameplay.voice.active_channel_id.take()
    };
    if let Some(channel) = old {
        dispatch_event_now(
            state,
            "VOICE_CHAT_CHANNEL_DEACTIVATED",
            &[Val::Num(f64::from(channel))],
        )?;
    }
    Ok(())
}

fn join_by_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = i32::from_stack(state, 1)?;
    let activate = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
    let channel = borrow_state(state)?
        .gameplay
        .voice
        .channels
        .iter()
        .find(|row| row.channel_type == kind)
        .map(|row| row.channel_id);
    if let Some(channel) = channel {
        if activate {
            activate_channel(state, channel)?;
        }
    } else {
        borrow_state_mut(state)?
            .gameplay
            .voice
            .login
            .pending_channel_joins
            .insert((kind, None, None));
    }
    Ok(0)
}

fn login(state: &mut LuaState) -> LuaResult<u32> {
    let _channel_type = Option::<i32>::from_stack(state, 1)?;
    let status = {
        let mut sim = borrow_state_mut(state)?;
        let voice = &mut sim.gameplay.voice;
        if !voice.enabled {
            DISABLED
        } else if voice.login.logged_in {
            ALREADY_LOGGED_IN
        } else {
            voice.connecting = true;
            OPERATION_PENDING
        }
    };
    state.push(Val::Num(status));
    Ok(1)
}

fn begin_capture(state: &mut LuaState) -> LuaResult<u32> {
    let listens = bool::from_stack(state, 1)?;
    let previous = borrow_state_mut(state)?
        .gameplay
        .voice
        .session
        .capture_listens_to_local_user
        .replace(listens);
    if previous.is_none() {
        clear_active_channel(state)?;
        dispatch_event_now(state, "VOICE_CHAT_AUDIO_CAPTURE_STARTED", &[])?;
    }
    Ok(0)
}

fn end_capture(state: &mut LuaState) -> LuaResult<u32> {
    let previous = borrow_state_mut(state)?
        .gameplay
        .voice
        .session
        .capture_listens_to_local_user
        .take();
    if previous.is_some() {
        dispatch_event_now(state, "VOICE_CHAT_AUDIO_CAPTURE_STOPPED", &[])?;
    }
    Ok(0)
}

fn should_discover(state: &mut LuaState) -> LuaResult<u32> {
    let pending = borrow_state(state)?
        .gameplay
        .voice
        .session
        .discovery_pending;
    state.push(Val::Bool(pending));
    Ok(1)
}

fn mark_discovered(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .voice
        .session
        .discovery_pending = false;
    Ok(0)
}

fn is_silenced(state: &mut LuaState) -> LuaResult<u32> {
    let silenced = borrow_state(state)?.gameplay.voice.session.silenced;
    state.push(Val::Bool(silenced));
    Ok(1)
}

fn is_parental_muted(state: &mut LuaState) -> LuaResult<u32> {
    let muted = borrow_state(state)?.gameplay.voice.session.parental_muted;
    state.push(Val::Bool(muted));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    crate::c_api::register_namespace(
        state,
        "C_VoiceChat",
        &[
            ("DeactivateChannel", deactivate),
            ("RequestJoinChannelByChannelType", join_by_type),
            ("Login", login),
            ("ShouldDiscoverChannels", should_discover),
            ("MarkChannelsDiscovered", mark_discovered),
            ("IsSilenced", is_silenced),
            ("IsParentalMuted", is_parental_muted),
            ("ActivateChannel", activate),
            ("BeginLocalCapture", begin_capture),
            ("EndLocalCapture", end_capture),
        ],
    )
}
