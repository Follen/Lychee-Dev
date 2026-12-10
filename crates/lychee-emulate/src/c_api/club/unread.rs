// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/club_unread.rs, GPL-3.0-only).
use super::{model::Stream, read_club, string_arg, sync_guild};
use crate::{bridge::FromStack, c_api::set_table_array, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
const NOTIFY_ALL: u8 = 2;
c_ns_fns! { install, "C_Club";
    "GetStreamInfo" => get_stream_info,
    "IsSubscribedToStream" => is_subscribed_to_stream,
    "DoesAnyCommunityHaveUnreadMessages" => any_unread,
    "GetClubStreamNotificationSettings" => notification_settings,
    "GetStreamViewMarker" => view_marker,
    "AdvanceStreamViewMarker" => advance_view_marker,
    "GetStreams" => get_streams,
}
fn get_streams(state: &mut LuaState) -> LuaResult<u32> {
    let club = read_club(state)?;
    let array = create_table(state);
    if let Some(club) = club {
        for (index, stream) in club.streams.iter().enumerate() {
            let row = build_stream(state, stream);
            set_table_array(state, array, index as i64 + 1, row);
        }
    }
    lua_values!(state, array)
}

fn read_stream(state: &mut LuaState) -> LuaResult<Option<Stream>> {
    let stream_id = f64::from_stack(state, 2)?;
    Ok(read_club(state)?.and_then(|club| {
        club.streams
            .into_iter()
            .find(|stream| stream.id as f64 == stream_id)
    }))
}

fn get_stream_info(state: &mut LuaState) -> LuaResult<u32> {
    let stream = read_stream(state)?;
    lua_values!(
        state,
        stream
            .as_ref()
            .map(|stream| build_stream(state, stream))
            .unwrap_or(Val::Nil)
    )
}

fn is_subscribed_to_stream(state: &mut LuaState) -> LuaResult<u32> {
    let club_id = string_arg(state, 1)?;
    let subscribed = match read_stream(state)? {
        Some(stream) => !borrow_state(state)?
            .gameplay
            .clubs
            .unsubscribed_streams
            .contains(&(club_id, stream.id)),
        None => false,
    };
    lua_values!(state, Val::Bool(subscribed))
}

fn any_unread(state: &mut LuaState) -> LuaResult<u32> {
    sync_guild(state)?;
    // INFERRED from CommunitiesUtil's per-community predicate, not native proof
    // of the aggregate's guild/mention/exclusion policies (those are UNKNOWN).
    let unread = borrow_state(state)?
        .gameplay
        .clubs
        .clubs
        .values()
        .any(|club| {
            club.streams.iter().any(|stream| {
                stream.notification_filter == Some(NOTIFY_ALL) && stream.last_read_time.is_some()
            })
        });
    lua_values!(state, Val::Bool(unread))
}

fn notification_settings(state: &mut LuaState) -> LuaResult<u32> {
    let club = read_club(state)?;
    let array = create_table(state);
    if let Some(club) = club {
        let settings = club
            .streams
            .iter()
            .filter_map(|stream| stream.notification_filter.map(|filter| (stream.id, filter)));
        for (index, (stream_id, filter)) in settings.enumerate() {
            let row = lua_obj!(state, {
                "streamId" => Val::Num(stream_id as f64),
                "filter" => Val::Num(filter as f64),
            });
            set_table_array(state, array, index as i64 + 1, row);
        }
    }
    lua_values!(state, array)
}

fn view_marker(state: &mut LuaState) -> LuaResult<u32> {
    let marker = read_stream(state)?.and_then(|stream| stream.last_read_time);
    lua_values!(
        state,
        marker.map(|time| Val::Num(time as f64)).unwrap_or(Val::Nil)
    )
}

fn advance_view_marker(state: &mut LuaState) -> LuaResult<u32> {
    let club_id = string_arg(state, 1)?;
    let stream_id = f64::from_stack(state, 2)?;
    sync_guild(state)?;
    let changed = clear_marker(state, &club_id, stream_id)?;
    if changed {
        let club = create_string(state, &club_id);
        // State is current before synchronous consumers observe the nil marker.
        // Native event deduplication/idempotence policy remains UNKNOWN.
        crate::lua_api::frame::event(
            state,
            "STREAM_VIEW_MARKER_UPDATED",
            &[club, Val::Num(stream_id), Val::Nil],
        )?;
    }
    Ok(0)
}

fn clear_marker(state: &LuaState, club_id: &str, stream_id: f64) -> LuaResult<bool> {
    let mut sim = borrow_state_mut(state)?;
    let stream = sim.gameplay.clubs.clubs.get_mut(club_id).and_then(|club| {
        club.streams
            .iter_mut()
            .find(|stream| stream.id as f64 == stream_id)
    });
    Ok(stream.is_some_and(|stream| stream.last_read_time.take().is_some()))
}

fn build_stream(state: &mut LuaState, stream: &Stream) -> Val {
    let row = create_table(state);
    let name = create_string(state, &stream.name);
    let subject = create_string(state, &stream.subject);
    lua_fields!(state, row, {
        "streamId" => Val::Num(stream.id as f64),
        "name" => name,
        "subject" => subject,
        "streamType" => Val::Num(stream.stream_type as f64),
        "creationTime" => Val::Num(stream.creation_time as f64),
        "leadersAndModeratorsOnly" => Val::Bool(stream.leaders_and_moderators_only),
    });
    row
}
