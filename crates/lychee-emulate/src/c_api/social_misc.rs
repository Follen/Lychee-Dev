use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{
        frame::event,
        methods::{create_string, create_table},
        sim,
    },
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/state_backed_queries.rs, GPL-3.0-only).

fn info(s: &mut LuaState) -> LuaResult<u32> {
    let _unit = Option::<String>::from_stack(s, 1)?;
    let host = sim(s)?;
    let guild = &host.gameplay.guild;
    let name = some_or_return!(guild.name.clone(), Ok(0));
    let rank = guild
        .members
        .iter()
        .find(|member| {
            Some(member.name.as_str()) == host.world.units.get("player").map(|p| p.name.as_str())
        })
        .and_then(|member| usize::try_from(member.rank_index).ok())
        .and_then(|i| guild.ranks.get(i))
        .map(|rank| rank.name.clone());
    let count = guild.members.len() as u32;
    drop(host);
    (name, rank, count).into_stack(s)
}
c_ns_fns! { guild, "C_Guild";
    "GetGuildInfo" => info,
    "IsInGuild" => sim_get!(|h| h.gameplay.guild.name.is_some()),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/forever_tutorial_and_names.rs, GPL-3.0-only).

pub(super) const SURNAME_SEPARATOR: &str = " ";

pub(super) const LINK_SEPARATOR: &str = "-";

fn link_name(state: &mut LuaState) -> LuaResult<u32> {
    let full_name = String::from_stack(state, 1)?;
    let link_name = full_name.replacen(SURNAME_SEPARATOR, LINK_SEPARATOR, 1);
    lua_values!(state, create_string(state, &link_name))
}
c_ns_fns! { name_util, "C_NameUtil";
    "ReplaceSurnameSeparatorWithLinkSeparator" => link_name,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_social_contract_glue.rs, GPL-3.0-only).

fn get_should_show_social_contract(state: &mut LuaState) -> LuaResult<u32> {
    let should_show = !sim(state)?.gameplay.social_contract_accepted;
    event(
        state,
        "SOCIAL_CONTRACT_STATUS_UPDATE",
        &[Val::Bool(should_show)],
    )?;
    Ok(0)
}

c_ns_fns! { social_contract_glue, "C_SocialContractGlue";
    "GetShouldShowSocialContract" => get_should_show_social_contract,
    "TryUpdateSocialContract" => sim_set!(|h| h.gameplay.social_contract_accepted = true),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_social.rs, GPL-3.0-only).

fn c_social_get_friend_info(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let entry = {
        let sim = sim(state)?;
        let idx = usize::try_from(friend_index.saturating_sub(1)).unwrap_or(usize::MAX);
        sim.gameplay.friends.list.get(idx).cloned()
    };
    let friend = some_or_return!(entry, lua_values!(state, Val::Nil));
    lua_values!(state, push_friend_info_table(state, &friend))
}

fn c_social_get_friends(state: &mut LuaState) -> LuaResult<u32> {
    let friends = sim(state)?.gameplay.friends.list.clone();
    lua_values!(
        state,
        lua_array!(state, friend in friends.iter() => push_friend_info_table(state, friend)),
    )
}

c_ns_fns! { social_friends, "C_Social";
    "GetFriendInfo" => c_social_get_friend_info,
    "GetFriends" => c_social_get_friends,
}

fn push_friend_info_table(state: &mut LuaState, friend: &super::friend_list::SocialFriend) -> Val {
    let t = create_table(state);

    let name = create_string(state, &friend.name);
    let area = create_string(state, &friend.area);
    let class_name = create_string(state, &friend.class_name);
    let note = create_string(state, &friend.note);
    let guid = create_string(state, &friend.guid);

    lua_fields!(state, t, {
        "name" => name,
        "level" => Val::Num(friend.level as f64),
        "area" => area,
        "className" => class_name,
        "notes" => note,
        "connected" => Val::Bool(friend.is_online),
        "guid" => guid,
        "afk" => Val::Bool(false),
        "dnd" => Val::Bool(false),
        "rafLinkType" => Val::Num(0.0),
    });

    t
}
