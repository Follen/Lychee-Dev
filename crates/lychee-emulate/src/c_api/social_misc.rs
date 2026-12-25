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
    "IsInGuild" => sim_get!(gameplay.guild.name.is_some()),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/forever_tutorial_and_names.rs, GPL-3.0-only).

pub(super) const SURNAME_SEPARATOR: &str = " ";

pub(super) const LINK_SEPARATOR: &str = "-";

pub(super) fn name_util(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_NameUtil", {
        "ReplaceSurnameSeparatorWithLinkSeparator" => lua_call!(|state, full_name: String| {
            let link_name = full_name.replacen(SURNAME_SEPARATOR, LINK_SEPARATOR, 1);
            lua_values!(state, &link_name)
        }),
    })?;
    if sim(state)?.profile.channel == lychee_core::ChannelId::ForeverPtr {
        c_ns!(state, "C_NameUtil", {
            "GetMaskedNameNumber" => |s| {
                let guid = String::from_stack(s, 1)?;
                let enabled = sim(s)?.gameplay.masked_names_enabled;
                if !enabled || !guid.starts_with("Player-") {
                    return Val::Nil.into_stack(s);
                }
                let mut hash: u32 = 2166136261;
                for b in guid.as_bytes() {
                    hash ^= u32::from(*b);
                    hash = hash.wrapping_mul(16777619);
                }
                ((hash % 9999) + 1).into_stack(s)
            },
        })?;
    }
    Ok(())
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

c_ns_fns! { social_friends, "C_Social";
    "GetFriendInfo" => c_social_get_friend_info,
    "GetFriends" => |state| {
        let friends = sim(state)?.gameplay.friends.list.clone();
        lua_values!(
            state,
            lua_array!(state, friend in friends.iter() => push_friend_info_table(state, friend)),
        )
    },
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
        "level" => friend.level,
        "area" => area,
        "className" => class_name,
        "notes" => note,
        "connected" => friend.is_online,
        "guid" => guid,
        "afk" => false,
        "dnd" => false,
        "rafLinkType" => 0.0,
    });

    t
}
