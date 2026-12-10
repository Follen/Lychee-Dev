// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_login.rs, c_api/c_player_info_guid/player_location.rs, GPL-3.0-only).
use super::*;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Default, Clone)]
pub struct ServiceLogin {
    pub logged_in: bool,
    pub can_use_voice_chat: bool,
    pub pending_channel_joins: BTreeSet<(i32, Option<String>, Option<String>)>,
    pub join_club_voice_channel_errors: BTreeMap<String, i32>,
    pub active_guids: BTreeSet<String>,
}
pub(super) fn location_guid(s: &mut LuaState) -> LuaResult<Option<String>> {
    use lychee_lua_vm::table_security::unwrap_secret;
    let location = unwrap_secret(s, stack_val(s, 1))?;
    if location.is_nil() {
        return Ok(None);
    }
    if !matches!(location, Val::Table(_)) {
        return Err(runtime_error("expected PlayerLocation table"));
    }
    let mut field = |key| -> LuaResult<Option<String>> {
        let value = table_get_static(s, location, key);
        Ok(val_to_string(s, unwrap_secret(s, value)?))
    };
    let unit = field("unit")?;
    let guid = field("guid")?;
    let host = borrow_state(s)?;
    let guid = unit
        .as_ref()
        .and_then(|u| host.world.units.get(u))
        .map(|u| u.guid.as_str())
        .or(guid.as_deref());
    Ok(guid.map(str::to_owned))
}
fn using_voice(s: &mut LuaState) -> LuaResult<u32> {
    let guid = location_guid(s)?;
    let host = borrow_state(s)?;
    let active = guid.is_some_and(|id| host.gameplay.voice.login.active_guids.contains(&id));
    drop(host);
    s.push(Val::Bool(active));
    Ok(1)
}
fn query_logged_in(state: &mut LuaState) -> LuaResult<u32> {
    let logged_in = borrow_state(state)?.gameplay.voice.login.logged_in;
    state.push(Val::Bool(logged_in));
    Ok(1)
}

fn query_can_use_voice_chat(state: &mut LuaState) -> LuaResult<u32> {
    let can_use = borrow_state(state)?.gameplay.voice.login.can_use_voice_chat;
    state.push(Val::Bool(can_use));
    Ok(1)
}

fn is_channel_join_pending(state: &mut LuaState) -> LuaResult<u32> {
    let key = pending_channel_join_key(state)?;
    let pending = borrow_state(state)?
        .gameplay
        .voice
        .login
        .pending_channel_joins
        .contains(&key);
    state.push(Val::Bool(pending));
    Ok(1)
}

fn pending_channel_join_key(
    state: &mut LuaState,
) -> LuaResult<(i32, Option<String>, Option<String>)> {
    let channel_type = i32::from_stack(state, 1)?;
    let club_id = optional_string_arg(state, 2)?;
    let stream_id = optional_stream_id_arg(state, 3)?;
    Ok((channel_type, club_id, stream_id))
}

fn optional_string_arg(state: &mut LuaState, index: i32) -> LuaResult<Option<String>> {
    if matches!(stack_val(state, index), Val::Nil) {
        Ok(None)
    } else {
        String::from_stack(state, index).map(Some)
    }
}

fn optional_stream_id_arg(state: &mut LuaState, index: i32) -> LuaResult<Option<String>> {
    if matches!(stack_val(state, index), Val::Nil) {
        Ok(None)
    } else {
        f64::from_stack(state, index).map(|stream_id| Some(stream_id.to_string()))
    }
}

fn get_join_club_voice_channel_error(state: &mut LuaState) -> LuaResult<u32> {
    let club_id = String::from_stack(state, 1)?;
    let reason = borrow_state(state)?
        .gameplay
        .voice
        .login
        .join_club_voice_channel_errors
        .get(&club_id)
        .copied();
    state.push(reason.map_or(Val::Nil, |reason| Val::Num(f64::from(reason))));
    Ok(1)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_VoiceChat",
            &[
                ("IsLoggedIn", query_logged_in),
                ("CanPlayerUseVoiceChat", query_can_use_voice_chat),
                (
                    "GetJoinClubVoiceChannelError",
                    get_join_club_voice_channel_error,
                ),
                ("IsChannelJoinPending", is_channel_join_pending),
                ("IsPlayerUsingVoice", using_voice),
            ],
        )?;
    }
    Ok(())
}
