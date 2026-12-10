// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_channels.rs, GPL-3.0-only).
use super::*;
fn by_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = i32::from_stack(state, 1)?;
    let channel = super::voice_state(state)?
        .channels
        .iter()
        .find(|channel| channel.channel_type == kind)
        .cloned();
    push_channel(state, channel)
}

fn by_stream(state: &mut LuaState) -> LuaResult<u32> {
    let club = String::from_stack(state, 1)?;
    let stream = stream_id_arg(state)?;
    let channel = super::voice_state(state)?
        .channels
        .iter()
        .find(|channel| channel.club_id == club && channel.stream_id == stream)
        .cloned();
    push_channel(state, channel)
}

fn stream_id_arg(state: &LuaState) -> LuaResult<String> {
    match Val::from_stack(state, 2)? {
        Val::Num(n) if n.fract() == 0.0 => Ok(format!("{n:.0}")),
        _ => String::from_stack(state, 2),
    }
}

fn push_channel(state: &mut LuaState, channel: Option<VoiceChannel>) -> LuaResult<u32> {
    let Some(channel) = channel else { return Ok(0) };
    let row = create_table(state);
    state.push(row);
    write_channel_fields(state, row, &channel);
    write_channel_members(state, row, &channel.members);
    Ok(1)
}

fn write_channel_fields(state: &mut LuaState, row: Val, channel: &VoiceChannel) {
    lua_fields!(state, row, table_set; {
        "name" => &channel.name,
        "clubId" => &channel.club_id,
        "streamId" => &channel.stream_id,
        "channelID" => channel.channel_id,
        "channelType" => channel.channel_type,
        "volume" => channel.volume,
        "isActive" => channel.is_active,
        "isMuted" => channel.is_muted,
        "isTransmitting" => channel.is_transmitting,
        "isTranscribing" => channel.is_transcribing,
    });
}

fn write_channel_members(state: &mut LuaState, row: Val, records: &[VoiceMember]) {
    let members = create_table(state);
    table_set(state, row, "members", members);
    let Val::Table(array) = members else {
        unreachable!()
    };
    for (index, member) in records.iter().enumerate() {
        let value = create_table(state);
        table_set_num(state, array, (index + 1) as f64, value);
        write_member(state, value, member);
    }
}

pub(super) fn write_member(state: &mut LuaState, row: Val, member: &VoiceMember) {
    lua_fields!(state, row, {
        "name" => &member.name,
        "isMutedForMe" => member.is_muted_for_me,
        "energy" => member.energy,
        "memberID" => member.member_id,
    });
    lua_fields!(state, row, table_set; {
        "isActive" => member.is_active,
        "isSpeaking" => member.is_active_speaker,
        "isMutedForAll" => member.is_muted_for_all,
        "isSilenced" => member.is_silenced,
    });
}
c_ns_fns! { install, "C_VoiceChat";
    "IsTranscribing" => sim_get!(gameplay.voice.transcribing),
    "GetChannelForChannelType" => by_type,
    "GetChannelForCommunityStream" => by_stream,
}
