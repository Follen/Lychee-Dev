use crate::lua_api::methods::{create_string, table_set_static};
// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_social.rs, GPL-3.0-only).
use super::set_table_array;
use crate::bridge::FromStack;
use crate::lua_api::methods::create_table;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn c_social_get_friend_info(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let entry = {
        let sim = sim(state)?;
        let idx = usize::try_from(friend_index.saturating_sub(1)).unwrap_or(usize::MAX);
        sim.gameplay.friends.list.get(idx).cloned()
    };
    let Some(friend) = entry else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let t = push_friend_info_table(state, &friend);
    state.push(t);
    Ok(1)
}

fn c_social_get_friends(state: &mut LuaState) -> LuaResult<u32> {
    let friends = sim(state)?.gameplay.friends.list.clone();
    let arr = create_table(state);
    for (i, friend) in friends.iter().enumerate() {
        let entry = push_friend_info_table(state, friend);
        set_table_array(state, arr, i as i64 + 1, entry);
    }
    state.push(arr);
    Ok(1)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Social",
        &[
            ("GetFriendInfo", c_social_get_friend_info),
            ("GetFriends", c_social_get_friends),
        ],
    )
}

fn push_friend_info_table(state: &mut LuaState, friend: &super::friend_list::SocialFriend) -> Val {
    let t = create_table(state);

    let name = create_string(state, &friend.name);
    let area = create_string(state, &friend.area);
    let class_name = create_string(state, &friend.class_name);
    let note = create_string(state, &friend.note);
    let guid = create_string(state, &friend.guid);

    table_set_static(state, t, "name", name);
    table_set_static(state, t, "level", Val::Num(friend.level as f64));
    table_set_static(state, t, "area", area);
    table_set_static(state, t, "className", class_name);
    table_set_static(state, t, "notes", note);
    table_set_static(state, t, "connected", Val::Bool(friend.is_online));
    table_set_static(state, t, "guid", guid);
    table_set_static(state, t, "afk", Val::Bool(false));
    table_set_static(state, t, "dnd", Val::Bool(false));
    table_set_static(state, t, "rafLinkType", Val::Num(0.0));

    t
}
