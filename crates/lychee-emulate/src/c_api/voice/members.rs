// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_channels/members.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::frame::event as dispatch_event_now;
use lychee_lua_vm::table_security::{
    wrap_host_secret_bool, wrap_host_secret_number, wrap_host_secret_string,
};
fn member(state: &LuaState) -> LuaResult<Option<VoiceMember>> {
    let id = i32::from_stack(state, 1)?;
    let channel = i32::from_stack(state, 2)?;
    let sim = borrow_state(state)?;
    Ok(sim
        .gameplay
        .voice
        .channels
        .iter()
        .find(|row| row.channel_id == channel)
        .and_then(|row| row.members.iter().find(|member| member.member_id == id))
        .cloned())
}

fn lookup_id(
    state: &LuaState,
    channel: i32,
    predicate: impl Fn(&VoiceMember) -> bool,
) -> LuaResult<Option<i32>> {
    let sim = borrow_state(state)?;
    Ok(sim
        .gameplay
        .voice
        .channels
        .iter()
        .find(|row| row.channel_id == channel)
        .and_then(|row| row.members.iter().find(|member| predicate(member)))
        .map(|member| member.member_id))
}

fn publish_number(state: &mut LuaState, number: Option<f64>, restricted: bool) -> LuaResult<u32> {
    let value = match number {
        Some(number) if restricted => wrap_host_secret_number(state, number),
        Some(number) => Val::Num(number),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}

fn publish_string(state: &mut LuaState, text: Option<String>) -> LuaResult<u32> {
    let restricted = borrow_state(state)?.gameplay.voice.messaging_lockdown;
    let value = match text {
        Some(text) if restricted => wrap_host_secret_string(state, &text),
        Some(text) => create_string(state, &text),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}

fn get_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = member(state)?
        .map(|member| member.guid)
        .ok_or_else(|| runtime_error("Unknown voice member"))?;
    publish_string(state, Some(guid))
}

fn get_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = member(state)?.map(|member| member.name);
    publish_string(state, name)
}

fn get_id(state: &mut LuaState) -> LuaResult<u32> {
    let channel = i32::from_stack(state, 1)?;
    let guid = String::from_stack(state, 2)?;
    let id = lookup_id(state, channel, |member| member.guid == guid)?.map(f64::from);
    let restricted = borrow_state(state)?.gameplay.voice.messaging_lockdown;
    publish_number(state, id, restricted)
}

fn local_id(state: &mut LuaState) -> LuaResult<u32> {
    let channel = i32::from_stack(state, 1)?;
    let id = lookup_id(state, channel, |member| member.is_local_player)?.map(f64::from);
    publish_number(state, id, false)
}

fn is_local(state: &mut LuaState) -> LuaResult<u32> {
    let value = member(state)?.is_some_and(|member| member.is_local_player);
    state.push(Val::Bool(value));
    Ok(1)
}

fn is_silenced(state: &mut LuaState) -> LuaResult<u32> {
    let restricted = borrow_state(state)?.gameplay.voice.messaging_lockdown;
    let value = match member(state)? {
        Some(member) if restricted => wrap_host_secret_bool(state, member.is_silenced),
        Some(member) => Val::Bool(member.is_silenced),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}

fn get_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(member) = member(state)? else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let restricted = borrow_state(state)?.gameplay.voice.messaging_lockdown;
    let row = create_table(state);
    state.push(row);
    if restricted {
        write_restricted_member(state, row, &member);
    } else {
        super::channels::write_member(state, row, &member);
    }
    Ok(1)
}

fn write_restricted_member(state: &mut LuaState, row: Val, member: &VoiceMember) {
    for (key, number) in [
        ("memberID", f64::from(member.member_id)),
        ("energy", member.energy),
    ] {
        let value = wrap_host_secret_number(state, number);
        table_set(state, row, key, value);
    }
    for (key, flag) in [
        ("isActive", member.is_active),
        ("isSpeaking", member.is_active_speaker),
        ("isMutedForAll", member.is_muted_for_all),
        ("isSilenced", member.is_silenced),
        ("isMutedForMe", member.is_muted_for_me),
    ] {
        let value = wrap_host_secret_bool(state, flag);
        table_set(state, row, key, value);
    }
    let name = wrap_host_secret_string(state, &member.name);
    table_set(state, row, "name", name);
}

fn by_location(state: &mut LuaState) -> LuaResult<Option<VoiceMember>> {
    let Some(guid) = super::login::location_guid(state)? else {
        return Ok(None);
    };
    Ok(borrow_state(state)?
        .gameplay
        .voice
        .channels
        .iter()
        .flat_map(|channel| &channel.members)
        .find(|member| member.guid == guid)
        .cloned())
}

fn get_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = by_location(state)?.map(|member| member.volume);
    publish_number(state, volume, false)
}

fn is_muted(state: &mut LuaState) -> LuaResult<u32> {
    let value = by_location(state)?.map_or(Val::Nil, |member| Val::Bool(member.is_muted_for_me));
    state.push(value);
    Ok(1)
}

fn update_members(
    state: &mut LuaState,
    guid: &str,
    mut update: impl FnMut(&mut VoiceMember) -> bool,
) -> LuaResult<Vec<(i32, i32)>> {
    let mut sim = borrow_state_mut(state)?;
    let mut changed = Vec::new();
    for channel in &mut sim.gameplay.voice.channels {
        for member in &mut channel.members {
            if member.guid == guid && update(member) {
                changed.push((member.member_id, channel.channel_id));
            }
        }
    }
    Ok(changed)
}

fn toggle_mute(state: &mut LuaState) -> LuaResult<u32> {
    let Some(member) = by_location(state)? else {
        return Ok(0);
    };
    let muted = !member.is_muted_for_me;
    let changed = update_members(state, &member.guid, |member| {
        let old = std::mem::replace(&mut member.is_muted_for_me, muted);
        old != muted
    })?;
    for (member, channel) in changed {
        dispatch_event_now(
            state,
            "VOICE_CHAT_CHANNEL_MEMBER_MUTE_FOR_ME_CHANGED",
            &[
                Val::Num(f64::from(member)),
                Val::Num(f64::from(channel)),
                Val::Bool(muted),
            ],
        )?;
    }
    Ok(0)
}

fn set_volume(state: &mut LuaState) -> LuaResult<u32> {
    let volume = f64::from_stack(state, 2)?;
    if !(0.0..=100.0).contains(&volume) {
        return Err(runtime_error("Member volume must be a number in [0, 100]"));
    }
    let Some(member) = by_location(state)? else {
        return Ok(0);
    };
    let changed = update_members(state, &member.guid, |member| {
        let old = std::mem::replace(&mut member.volume, volume);
        old != volume
    })?;
    for (member, channel) in changed {
        volume_changed(state, member, channel, volume)?;
    }
    Ok(0)
}

fn volume_changed(state: &mut LuaState, member: i32, channel: i32, volume: f64) -> LuaResult<()> {
    let restricted = borrow_state(state)?.gameplay.voice.messaging_lockdown;
    let values = [f64::from(member), f64::from(channel), volume];
    let args = values.map(|value| {
        let value = if restricted {
            wrap_host_secret_number(state, value)
        } else {
            Val::Num(value)
        };
        state.push(value);
        value
    });
    let result = dispatch_event_now(state, "VOICE_CHAT_CHANNEL_MEMBER_VOLUME_CHANGED", &args);
    state.top -= args.len();
    result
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
            ("GetMemberGUID", get_guid),
            ("GetMemberID", get_id),
            ("GetMemberInfo", get_info),
            ("GetMemberName", get_name),
            ("GetLocalPlayerMemberID", local_id),
            ("IsMemberLocalPlayer", is_local),
            ("IsMemberSilenced", is_silenced),
            ("GetMemberVolume", get_volume),
            ("SetMemberVolume", set_volume),
            ("IsMemberMuted", is_muted),
            ("ToggleMemberMuted", toggle_mute),
        ],
    )
}
