// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_battle_net.rs, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{methods::*, sim, sim_mut},
};
use lychee_lua_vm::{
    LuaResult, Val, runtime_error, table_security::unwrap_secret, vm::state::LuaState,
};
mod model;
pub use model::BattleNet;
use model::*;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    for (name, f) in [
        (
            "BNFeaturesEnabled",
            features_enabled as lychee_lua_vm::RustFn,
        ),
        ("BNFeaturesEnabledAndConnected", connected),
        ("BNConnected", legacy_connected),
        ("BNGetInfo", get_info),
        ("BNGetNumFriends", get_num_friends),
        ("BNSendFriendInvite", send_friend_request),
        ("BNGetNumFriendInvites", get_num_friend_invites),
        ("BNSetSelectedFriend", set_selected_friend),
    ] {
        crate::bridge::table_set_rust_fn_static(state, state.global, name, f)?;
    }
    super::register_namespace(
        state,
        "C_BattleNet",
        &[
            (
                "AreHighResTexturesInstalled",
                c_bnet_are_high_res_textures_installed,
            ),
            (
                "CanToggleHighResTexturesWithoutClientReload",
                c_bnet_are_high_res_textures_installed,
            ),
            ("InstallHighResTextures", c_bnet_install_high_res_textures),
            ("GetFriendInviteInfo", c_bnet_get_friend_invite_info),
            ("InviteFriend", invite_friend),
            ("GetNumFriends", c_bnet_get_num_friends),
            ("GetFriendAccountInfo", c_bnet_get_friend_account_info),
            ("GetAccountInfoByGUID", c_bnet_get_account_info_by_guid),
            (
                "GetGameAccountInfoByGUID",
                c_bnet_get_game_account_info_by_guid,
            ),
            ("GetFriendNumAccounts", c_bnet_get_friend_num_accounts),
            (
                "GetCustomTitleFriendName",
                c_bnet_get_custom_title_friend_name,
            ),
            (
                "SetCustomTitleFriendName",
                c_bnet_set_custom_title_friend_name,
            ),
            ("SetFriendTags", c_bnet_set_friend_tags),
            (
                "SendVerifiedBattleNetFriendInvite",
                c_bnet_send_verified_battle_net_friend_invite,
            ),
            (
                "BNCheckTitleFriendInviteToUnit",
                c_bnet_check_title_friend_invite_to_unit,
            ),
            ("SetAppearOffline", c_bnet_set_appear_offline),
            ("AreRealIDFriendsEnabled", are_real_id_friends_enabled),
            ("GetFriendLevelFromInviteText", friend_level_from_text),
            ("SearchFriends", search_friends),
            (
                "SendTitleFriendInviteByName",
                send_title_friend_invite_by_name,
            ),
            ("SetBlocked", set_blocked),
            ("GetFriendNumGameAccounts", c_bnet_get_friend_num_accounts),
            (
                "GetFriendGameAccountInfo",
                c_bnet_get_friend_game_account_info,
            ),
            ("GetAccountInfoByID", c_bnet_get_account_info_by_id),
            ("GetGameAccountInfoByID", c_bnet_get_game_account_info_by_id),
            ("IsFriendTagSupportedForCurrentGameType", |s| {
                let tag = u32::from_stack(s, 1)?;
                let supported = sim(s)?
                    .gameplay
                    .battle_net
                    .supported_friend_tags
                    .contains(&tag);
                s.push(Val::Bool(supported));
                Ok(1)
            }),
            ("AreFriendTagsEnabled", are_friend_tags_enabled),
            (
                "AreTitleFriendCustomNamesEnabled",
                are_title_friend_custom_names_enabled,
            ),
            ("AreTitleFriendsEnabled", are_title_friends_enabled),
            ("IsBattleNetFriendsListEnabled", is_friends_list_enabled),
            ("IsBattleNetFriendsListSupported", is_friends_list_supported),
            ("SetAFK", |s| {
                let flag = Option::<bool>::from_stack(s, 1)?.unwrap_or(true);
                sim_mut(s)?.gameplay.battle_net.account.is_afk = flag;
                Ok(0)
            }),
            ("SetDND", |s| {
                let flag = Option::<bool>::from_stack(s, 1)?.unwrap_or(true);
                sim_mut(s)?.gameplay.battle_net.account.is_dnd = flag;
                Ok(0)
            }),
        ],
    )
}
pub(crate) fn record_title_friend_request(sim: &mut SimState, name: &str) {
    let name = name.trim();
    let already_sent = sim
        .gameplay
        .battle_net
        .title_requests
        .iter()
        .any(|sent| sent.eq_ignore_ascii_case(name));
    if !name.is_empty() && !already_sent {
        sim.gameplay
            .battle_net
            .title_requests
            .push(name.to_string());
    }
}

fn are_real_id_friends_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .account
        .is_real_id_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn friend_level_from_text(state: &mut LuaState) -> LuaResult<u32> {
    let text = String::from_stack(state, 1)?;
    // INFERRED precedence (R88h156); 70707 BattleNetSharedDocumentation.lua:13–15.
    let level = if text.contains('@') {
        2
    } else if text.contains('#') {
        1
    } else {
        3
    };
    state.push(Val::Num(f64::from(level)));
    Ok(1)
}

fn are_friend_tags_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .features
        .friend_tags;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn are_title_friend_custom_names_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .features
        .title_friend_custom_names;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn are_title_friends_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .features
        .title_friends;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn is_friends_list_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .features
        .friends_list_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn is_friends_list_supported(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .battle_net
        .features
        .friends_list_supported;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn c_bnet_check_title_friend_invite_to_unit(state: &mut LuaState) -> LuaResult<u32> {
    // The simulator has no title-friend unit-invite service. Keep the callable
    // probe deterministic and model-backed instead of a Lua inert default.
    state.push(Val::Bool(false));
    Ok(1)
}

fn c_bnet_set_appear_offline(state: &mut LuaState) -> LuaResult<u32> {
    let appear_offline = bool::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .battle_net
        .account
        .is_appear_offline = appear_offline;
    Ok(0)
}

fn c_bnet_get_custom_title_friend_name(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let name = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .battle_net
            .friends
            .get(friend_index_to_offset(friend_index))
            .and_then(|friend| friend.custom_title_friend_name.clone())
    };
    match name {
        Some(name) => {
            let name = create_string(state, &name);
            state.push(name);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn c_bnet_set_custom_title_friend_name(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let name = Option::<String>::from_stack(state, 2)?;
    if let Some(friend) = friend_mut_by_index(
        &mut borrow_state_mut(state)?.gameplay.battle_net.friends,
        friend_index,
    ) {
        friend.custom_title_friend_name = name.filter(|name| !name.trim().is_empty());
    }
    Ok(0)
}

fn c_bnet_set_friend_tags(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let tags = string_array_from_lua_table(state, crate::bridge::stack_val(state, 2));
    if let Some(friend) = friend_mut_by_index(
        &mut borrow_state_mut(state)?.gameplay.battle_net.friends,
        friend_index,
    ) {
        friend.friend_tags = tags;
    }
    Ok(0)
}

fn c_bnet_get_friend_invite_info(state: &mut LuaState) -> LuaResult<u32> {
    let invite_index = i32::from_stack(state, 1)?;
    let invite = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .battle_net
            .invites
            .get(friend_index_to_offset(invite_index))
            .cloned()
    };
    match invite {
        Some(invite) => {
            let table = push_friend_invite_info_table(state, &invite);
            state.push(table);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(crate) fn send_friend_request(state: &mut LuaState) -> LuaResult<u32> {
    let recipient = String::from_stack(state, 1)?;
    let message = Option::<String>::from_stack(state, 2)?.unwrap_or_default();
    let mut sim = borrow_state_mut(state)?;
    let account = &sim.gameplay.battle_net.account;
    let valid = (account.is_real_id_enabled && recipient.contains('@'))
        || (account.battle_tag.is_some() && recipient.contains('#'));
    if !valid
        || !sim.gameplay.battle_net.connection.features_enabled
        || !sim.gameplay.battle_net.connection.connected
    {
        return Ok(0);
    }
    if !sim
        .gameplay
        .battle_net
        .outgoing
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(&recipient))
    {
        sim.gameplay.battle_net.outgoing.push((recipient, message));
    }
    Ok(0)
}

fn c_bnet_send_verified_battle_net_friend_invite(state: &mut LuaState) -> LuaResult<u32> {
    let Some(raw_name) = Option::<String>::from_stack(state, 1)? else {
        return Ok(0);
    };
    let battle_tag = raw_name.trim();
    if battle_tag.is_empty() {
        return Ok(0);
    }

    let mut sim = borrow_state_mut(state)?;
    if sim
        .gameplay
        .battle_net
        .invites
        .iter()
        .any(|invite| is_same_bnet_invite(invite, battle_tag))
    {
        return Ok(0);
    }

    let now = sim.clock.seconds() as i64;
    let invite_id = next_bnet_invite_id(&sim.gameplay.battle_net.invites);
    sim.gameplay
        .battle_net
        .invites
        .push(pending_bnet_friend_invite(battle_tag, invite_id, now));
    Ok(0)
}

fn friend_index_to_offset(friend_index: i32) -> usize {
    usize::try_from(i64::from(friend_index) - 1).unwrap_or(usize::MAX)
}

fn friend_mut_by_index(friends: &mut [BnetFriend], friend_index: i32) -> Option<&mut BnetFriend> {
    friends.get_mut(friend_index_to_offset(friend_index))
}

pub(super) fn string_array_from_lua_table(state: &LuaState, value: Val) -> Vec<String> {
    let Val::Table(table_ref) = value else {
        return Vec::new();
    };
    state
        .gc
        .tables
        .get(table_ref)
        .map(|table| {
            table
                .array_slice()
                .iter()
                .copied()
                .take_while(|value| !matches!(value, Val::Nil))
                .filter_map(|value| val_to_string(state, value))
                .collect()
        })
        .unwrap_or_default()
}

fn create_friend_tags_table(state: &mut LuaState, tags: &[String]) -> Val {
    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        return table;
    };
    for (index, tag) in tags.iter().enumerate() {
        let tag = create_string(state, tag);
        table_set_num(state, table_ref, (index + 1) as f64, tag);
    }
    table
}

fn is_same_bnet_invite(invite: &BnetFriendInvite, name: &str) -> bool {
    invite.battle_tag.eq_ignore_ascii_case(name) || invite.account_name.eq_ignore_ascii_case(name)
}

fn next_bnet_invite_id(invites: &[BnetFriendInvite]) -> i32 {
    invites
        .iter()
        .map(|invite| invite.invite_id)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

fn pending_bnet_friend_invite(battle_tag: &str, invite_id: i32, now: i64) -> BnetFriendInvite {
    BnetFriendInvite {
        invite_id,
        battle_tag: battle_tag.to_string(),
        account_name: account_name_from_invite(battle_tag),
        friend_level: 1,
        creation_timestamp: now,
    }
}

fn push_friend_invite_info_table(state: &mut LuaState, invite: &BnetFriendInvite) -> Val {
    let table = create_table(state);
    let account_name = create_string(state, &invite.account_name);
    let battle_tag = create_string(state, &invite.battle_tag);
    table_set(state, table, "inviteID", Val::Num(invite.invite_id as f64));
    table_set(state, table, "accountName", account_name);
    table_set(state, table, "battleTag", battle_tag);
    table_set(
        state,
        table,
        "friendLevel",
        Val::Num(invite.friend_level as f64),
    );
    table_set(
        state,
        table,
        "creationTimestamp",
        Val::Num(invite.creation_timestamp as f64),
    );
    table
}

fn c_bnet_are_high_res_textures_installed(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let installed = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), "useHighResTextures")
        .as_deref()
        .is_some_and(crate::cvars::CVarStorage::bool_value);
    drop(s);
    state.push(Val::Bool(installed));
    Ok(1)
}

fn c_bnet_get_num_friends(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.battle_net.friends.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn account_name_from_invite(name: &str) -> String {
    name.split('#').next().unwrap_or(name).to_string()
}

fn c_bnet_get_friend_account_info(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let entry = {
        let sim = borrow_state(state)?;
        let idx = usize::try_from(i64::from(friend_index) - 1).unwrap_or(usize::MAX);
        sim.gameplay.battle_net.friends.get(idx).cloned()
    };
    let Some(friend) = entry else {
        state.push(Val::Nil);
        return Ok(1);
    };
    // Pick the first game account (retail: caller can pass wowAccountGUID
    // as arg 2 to select a specific one; we return the first online one
    // or the first available).
    let game_account = friend.game_accounts.first().cloned();
    let t = push_account_info_table(state, &friend, game_account.as_ref());
    state.push(t);
    Ok(1)
}

fn c_bnet_get_account_info_by_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = match crate::bridge::stack_val(state, 1) {
        Val::Str(_) => {
            crate::lua_api::methods::val_to_string(state, crate::bridge::stack_val(state, 1))
                .unwrap_or_default()
        }
        _ => {
            state.push(Val::Nil);
            return Ok(1);
        }
    };
    let entry = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .battle_net
            .friends
            .iter()
            .find(|f| f.bnet_account_guid == guid)
            .cloned()
    };
    let Some(friend) = entry else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let game_account = friend.game_accounts.first().cloned();
    let t = push_account_info_table(state, &friend, game_account.as_ref());
    state.push(t);
    Ok(1)
}

fn c_bnet_get_account_info_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let account_id = i32::from_stack(state, 1)?;
    let friend = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .battle_net
            .friends
            .iter()
            .find(|friend| friend.bnet_account_id == account_id)
            .cloned()
    };
    let Some(friend) = friend else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let game_account = friend.game_accounts.first().cloned();
    let account_info = push_account_info_table(state, &friend, game_account.as_ref());
    state.push(account_info);
    Ok(1)
}

fn c_bnet_get_friend_game_account_info(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let account_index = i32::from_stack(state, 2)?;
    let game_account = {
        let sim = borrow_state(state)?;
        one_based_index(friend_index)
            .and_then(|index| sim.gameplay.battle_net.friends.get(index))
            .and_then(|friend| {
                one_based_index(account_index).and_then(|index| friend.game_accounts.get(index))
            })
            .cloned()
    };
    let Some(game_account) = game_account else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let info = push_game_account_info_table(state, &game_account);
    state.push(info);
    Ok(1)
}

fn one_based_index(index: i32) -> Option<usize> {
    usize::try_from(index).ok()?.checked_sub(1)
}

fn c_bnet_get_game_account_info_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let account = borrow_state(state)?
        .gameplay
        .battle_net
        .friends
        .iter()
        .flat_map(|friend| friend.game_accounts.iter())
        .find(|account| account.game_account_id == id)
        .cloned();
    let result = account.as_ref().map_or(Val::Nil, |account| {
        push_game_account_info_table(state, account)
    });
    state.push(result);
    Ok(1)
}

fn c_bnet_get_game_account_info_by_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = match crate::bridge::stack_val(state, 1) {
        Val::Str(_) => {
            crate::lua_api::methods::val_to_string(state, crate::bridge::stack_val(state, 1))
                .unwrap_or_default()
        }
        _ => {
            state.push(Val::Nil);
            return Ok(1);
        }
    };
    let entry = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .battle_net
            .friends
            .iter()
            .flat_map(|f| f.game_accounts.iter())
            .find(|g| g.wow_account_guid == guid)
            .cloned()
    };
    let Some(ga) = entry else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let t = push_game_account_info_table(state, &ga);
    state.push(t);
    Ok(1)
}

fn c_bnet_get_friend_num_accounts(state: &mut LuaState) -> LuaResult<u32> {
    let friend_index = i32::from_stack(state, 1)?;
    let count = {
        let sim = borrow_state(state)?;
        usize::try_from(i64::from(friend_index) - 1)
            .ok()
            .and_then(|idx| sim.gameplay.battle_net.friends.get(idx))
            .map(|f| f.game_accounts.len())
            .unwrap_or(0)
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn c_bnet_install_high_res_textures(state: &mut LuaState) -> LuaResult<u32> {
    let mut s = sim_mut(state)?;
    let SimState { cvars, world, .. } = &mut *s;
    cvars.set(world, "useHighResTextures", "1".into());
    Ok(0)
}

fn push_account_info_table(
    state: &mut LuaState,
    friend: &BnetFriend,
    game_account: Option<&BnetGameAccount>,
) -> Val {
    let t = create_table(state);
    write_account_identity_fields(state, t, friend);
    write_account_status_fields(state, t, friend);
    write_patch_12_1_account_fields(state, t, friend);
    attach_game_account_field(state, t, game_account);
    t
}

fn push_game_account_info_table(state: &mut LuaState, ga: &BnetGameAccount) -> Val {
    let t = create_table(state);
    write_game_account_character(state, t, ga);
    write_game_account_presence(state, t, ga);
    write_game_account_meta(state, t, ga);
    write_patch_12_1_game_account_fields(state, t, ga);
    t
}

fn write_game_account_character(state: &mut LuaState, t: Val, ga: &BnetGameAccount) {
    let character_name = create_string(state, &ga.character_name);
    let realm_name = create_string(state, &ga.realm_name);
    let realm_display_name = create_string(state, &ga.realm_display_name);
    let class_name = create_string(state, &ga.class_name);
    let faction_name = create_string(state, &ga.faction_name);
    let race_name = create_string(state, &ga.race_name);
    table_set(state, t, "characterName", character_name);
    table_set(state, t, "realmName", realm_name);
    table_set(state, t, "realmDisplayName", realm_display_name);
    table_set(state, t, "realmID", Val::Num(ga.realm_id as f64));
    table_set(state, t, "classID", Val::Num(ga.class_id as f64));
    table_set(state, t, "className", class_name);
    table_set(
        state,
        t,
        "characterLevel",
        Val::Num(ga.character_level as f64),
    );
    table_set(state, t, "factionName", faction_name);
    table_set(state, t, "raceName", race_name);
}

fn write_game_account_presence(state: &mut LuaState, t: Val, ga: &BnetGameAccount) {
    let area_name = create_string(state, &ga.area_name);
    let client_program = create_string(state, &ga.client_program);
    let rich_presence = create_string(state, &ga.rich_presence);
    table_set(state, t, "areaName", area_name);
    table_set(state, t, "isOnline", Val::Bool(ga.is_online));
    table_set(state, t, "isGameAFK", Val::Bool(ga.is_game_afk));
    table_set(state, t, "isGameBusy", Val::Bool(ga.is_game_busy));
    table_set(state, t, "clientProgram", client_program);
    table_set(state, t, "richPresence", rich_presence);
    table_set(state, t, "hasFocus", Val::Bool(ga.has_focus));
}

fn write_game_account_meta(state: &mut LuaState, t: Val, ga: &BnetGameAccount) {
    let player_guid = create_string(state, &ga.player_guid);
    table_set(state, t, "canSummon", Val::Bool(ga.can_summon));
    table_set(
        state,
        t,
        "isInCurrentRegion",
        Val::Bool(ga.is_in_current_region),
    );
    table_set(
        state,
        t,
        "gameAccountID",
        Val::Num(ga.game_account_id as f64),
    );
    table_set(state, t, "wowProjectID", Val::Num(ga.wow_project_id as f64));
    table_set(
        state,
        t,
        "timerunningSeasonID",
        Val::Num(ga.timerunning_season_id as f64),
    );
    table_set(state, t, "regionID", Val::Num(ga.region_id as f64));
    table_set(state, t, "playerGuid", player_guid);
}

fn write_account_identity_fields(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    let battle_tag = create_string(state, &friend.battle_tag);
    let account_name = create_string(state, &friend.account_name);
    let note = create_string(state, &friend.note);
    let guid = create_string(state, &friend.bnet_account_guid);
    table_set(state, t, "battleTag", battle_tag);
    table_set(state, t, "accountName", account_name);
    table_set(state, t, "note", note);
    table_set(state, t, "bnetAccountGUID", guid);
    table_set(
        state,
        t,
        "bnetAccountID",
        Val::Num(friend.bnet_account_id as f64),
    );
}

fn write_account_status_fields(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    write_custom_message_fields(state, t, friend);
    write_friend_relationship_flags(state, t, friend);
    write_presence_and_link_fields(state, t, friend);
}

fn write_patch_12_1_account_fields(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    let friend_tags = create_friend_tags_table(state, &friend.friend_tags);
    table_set(
        state,
        t,
        "friendLevel",
        Val::Num(friend.friend_level as f64),
    );
    table_set(state, t, "friendTags", friend_tags);
}

fn write_patch_12_1_game_account_fields(state: &mut LuaState, t: Val, ga: &BnetGameAccount) {
    // Class token from the class ID; non-WoW accounts (class_id 0) leave it nil.
    let token = usize::try_from(i64::from(ga.class_id) - 1)
        .ok()
        .and_then(|index| {
            [
                "WARRIOR",
                "PALADIN",
                "HUNTER",
                "ROGUE",
                "PRIEST",
                "DEATHKNIGHT",
                "SHAMAN",
                "MAGE",
                "WARLOCK",
                "MONK",
                "DRUID",
                "DEMONHUNTER",
                "EVOKER",
            ]
            .get(index)
        });
    if let Some(token) = token {
        let class_filename = create_string(state, token);
        table_set(state, t, "classFilename", class_filename);
    }
}

fn write_custom_message_fields(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    let custom_message = create_string(state, &friend.custom_message);
    table_set(state, t, "customMessage", custom_message);
    table_set(
        state,
        t,
        "customMessageTime",
        Val::Num(friend.custom_message_time as f64),
    );
    table_set(state, t, "appearOffline", Val::Bool(friend.appear_offline));
}

fn write_friend_relationship_flags(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    table_set(
        state,
        t,
        "isBattleTagFriend",
        Val::Bool(friend.is_battle_tag_friend),
    );
    table_set(state, t, "isFriend", Val::Bool(friend.is_friend));
    table_set(state, t, "isFavorite", Val::Bool(friend.is_favorite));
}

fn write_presence_and_link_fields(state: &mut LuaState, t: Val, friend: &BnetFriend) {
    table_set(state, t, "isAFK", Val::Bool(friend.is_afk));
    table_set(state, t, "isDND", Val::Bool(friend.is_dnd));
    table_set(
        state,
        t,
        "lastOnlineTime",
        Val::Num(friend.last_online_time as f64),
    );
    table_set(
        state,
        t,
        "rafLinkType",
        Val::Num(friend.raf_link_type as f64),
    );
}

fn attach_game_account_field(state: &mut LuaState, t: Val, game_account: Option<&BnetGameAccount>) {
    let value = match game_account {
        Some(account) => push_game_account_info_table(state, account),
        None if sim(state).is_ok_and(|s| s.profile.source_family.is_mainline_family()) => {
            offline_game_account_info(state)
        }
        None => Val::Nil,
    };
    table_set(state, t, "gameAccountInfo", value);
}

fn offline_game_account_info(state: &mut LuaState) -> Val {
    let table = create_table(state);
    let empty_program = create_string(state, "");
    table_set(state, table, "clientProgram", empty_program);
    for field in [
        "isOnline",
        "isGameBusy",
        "isGameAFK",
        "isAppearOffline",
        "canSummon",
        "hasFocus",
        "isInCurrentRegion",
    ] {
        table_set(state, table, field, Val::Bool(false));
    }
    table_set(state, table, "gameAccountID", Val::Num(0.0));
    table_set(state, table, "regionID", Val::Num(0.0));
    table
}
#[derive(Default)]
struct FriendSearch {
    text: String,
    online: bool,
    offline: bool,
    dnd: bool,
    afk: bool,
    in_queue: bool,
    available_for_queue: bool,
    tags: Vec<String>,
}

impl FriendSearch {
    fn read(state: &mut LuaState, info: Val) -> Self {
        let mut flag = |key| matches!(table_get(state, info, key), Val::Bool(true));
        let (online, offline, dnd, afk) = (
            flag("isOnline"),
            flag("isOffline"),
            flag("isDND"),
            flag("isAFK"),
        );
        let (in_queue, available_for_queue) = (flag("isInQueue"), flag("isAvailableForQueue"));
        let text = table_get(state, info, "searchText");
        let tags = table_get(state, info, "tags");
        Self {
            text: val_to_string(state, text)
                .unwrap_or_default()
                .to_lowercase(),
            online,
            offline,
            dnd,
            afk,
            in_queue,
            available_for_queue,
            tags: string_array_from_lua_table(state, tags),
        }
    }

    fn matches(&self, friend: &BnetFriend) -> bool {
        self.matches_text(friend) && self.matches_status(friend) && self.matches_tags(friend)
    }

    fn matches_text(&self, friend: &BnetFriend) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let character_names = friend
            .game_accounts
            .iter()
            .map(|account| account.character_name.as_str());
        [
            friend.account_name.as_str(),
            friend.battle_tag.as_str(),
            friend.note.as_str(),
            friend.custom_title_friend_name.as_deref().unwrap_or(""),
        ]
        .into_iter()
        .chain(character_names)
        .any(|field| field.to_lowercase().contains(&self.text))
    }

    fn matches_status(&self, friend: &BnetFriend) -> bool {
        let online = friend.game_accounts.iter().any(|account| account.is_online);
        let afk = friend.is_afk || friend.game_accounts.iter().any(|a| a.is_game_afk);
        let dnd = friend.is_dnd || friend.game_accounts.iter().any(|a| a.is_game_busy);
        // INFERRED: queue membership is unmodeled, so no friend is in a queue
        // and every online friend is available for one.
        let candidates = [
            (self.online, online),
            (self.offline, !online),
            (self.dnd, dnd),
            (self.afk, afk),
            (self.in_queue, false),
            (self.available_for_queue, online),
        ];
        let any_requested = candidates.iter().any(|(requested, _)| *requested);
        !any_requested
            || candidates
                .iter()
                .any(|(requested, holds)| *requested && *holds)
    }

    fn matches_tags(&self, friend: &BnetFriend) -> bool {
        self.tags.is_empty() || self.tags.iter().any(|tag| friend.friend_tags.contains(tag))
    }
}

fn search_friends(state: &mut LuaState) -> LuaResult<u32> {
    let search = match stack_val(state, 1) {
        info @ Val::Table(_) => FriendSearch::read(state, info),
        _ => FriendSearch::default(),
    };
    let indices: Vec<usize> = borrow_state(state)?
        .gameplay
        .battle_net
        .friends
        .iter()
        .enumerate()
        .filter(|(_, friend)| search.matches(friend))
        .map(|(offset, _)| offset + 1)
        .collect();
    let result = create_table(state);
    let Val::Table(array) = result else {
        unreachable!("create_table must return a table");
    };
    for (position, friend_index) in indices.into_iter().enumerate() {
        table_set_num(
            state,
            array,
            (position + 1) as f64,
            Val::Num(friend_index as f64),
        );
    }
    state.push(result);
    Ok(1)
}

fn send_title_friend_invite_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    record_title_friend_request(&mut *borrow_state_mut(state)?, &name);
    Ok(0)
}

pub(crate) fn invite_friend(state: &mut LuaState) -> LuaResult<u32> {
    let account = unwrap_secret(state, stack_val(state, 1))?;
    for value in state.stack.iter().take(state.top).skip(state.base + 1) {
        unwrap_secret(state, *value)?;
    }
    let account_id = validate_game_account_id(account)?;
    // Captures a request only. Never fabricate accepted/offline friendships.
    borrow_state_mut(state)?
        .gameplay
        .battle_net
        .invited_game_account = Some(account_id);
    Ok(0)
}

fn validate_game_account_id(account: Val) -> LuaResult<i32> {
    if let Val::Num(number) = account {
        let is_integer = number.is_finite() && number.fract() == 0.0;
        let in_domain = (1.0..=i32::MAX as f64).contains(&number);
        if is_integer && in_domain {
            return Ok(number as i32);
        }
    }
    Err(runtime_error(
        "C_BattleNet.InviteFriend: gameAccountID must be a positive integral i32 number",
    ))
}
pub(crate) fn set_blocked(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let blocked = bool::from_stack(state, 2)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        update_blocked(&mut sim, id, blocked)
    };
    if changed {
        crate::lua_api::frame::event(state, "BN_BLOCK_LIST_UPDATED", &[])?;
    }
    Ok(0)
}

fn update_blocked(sim: &mut SimState, id: i32, blocked: bool) -> bool {
    let existing = sim
        .gameplay
        .battle_net
        .blocks
        .iter()
        .position(|entry| entry.blocked_id == id);
    match (existing, blocked) {
        (Some(index), false) => {
            sim.gameplay.battle_net.blocks.remove(index);
            if sim.gameplay.battle_net.selected_block == Some(id) {
                sim.gameplay.battle_net.selected_block = None;
            }
            true
        }
        (None, true) => add_blocked(sim, id),
        _ => false,
    }
}

fn add_blocked(sim: &mut SimState, id: i32) -> bool {
    let name = sim
        .gameplay
        .battle_net
        .friends
        .iter()
        .find(|friend| friend.bnet_account_id == id)
        .map(|friend| friend.account_name.clone())
        .or_else(|| {
            sim.gameplay
                .battle_net
                .invites
                .iter()
                .find(|invite| invite.invite_id == id)
                .map(|invite| invite.account_name.clone())
        });
    let Some(name) = name else {
        return false;
    };
    sim.gameplay.battle_net.blocks.push(BnetBlockedEntry {
        blocked_id: id,
        name,
    });
    true
}
fn get_info(state: &mut LuaState) -> LuaResult<u32> {
    let (info, eligible) = {
        let sim = borrow_state(state)?;
        (
            sim.gameplay.battle_net.account.clone(),
            sim.gameplay.battle_net.connection.features_enabled
                && sim.gameplay.battle_net.account_present,
        )
    };
    if !eligible {
        return Ok(0);
    }
    let battle_tag = info
        .battle_tag
        .as_deref()
        .map_or(Val::Nil, |value| create_string(state, value));
    let broadcast_text = create_string(state, &info.broadcast_text);
    state.push(Val::Nil);
    state.push(battle_tag);
    state.push(Val::Num(info.account_id as f64));
    state.push(broadcast_text);
    state.push(Val::Bool(info.is_afk));
    state.push(Val::Bool(info.is_dnd));
    state.push(Val::Bool(info.is_real_id_enabled));
    state.push(Val::Bool(info.is_appear_offline));
    Ok(8)
}
fn get_num_friends(state: &mut LuaState) -> LuaResult<u32> {
    let counts = {
        let sim = borrow_state(state)?;
        let friends = sim
            .gameplay
            .battle_net
            .friends
            .iter()
            .filter(|friend| friend.is_friend);
        let mut counts = [0, 0, 0, 0];
        for friend in friends {
            let online = friend.game_accounts.iter().any(|account| account.is_online);
            counts[0] += 1;
            counts[1] += i32::from(online);
            counts[2] += i32::from(friend.is_favorite);
            counts[3] += i32::from(online && friend.is_favorite);
        }
        counts
    };
    for count in counts {
        state.push(Val::Num(count as f64));
    }
    Ok(4)
}

fn get_num_friend_invites(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.battle_net.invites.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn set_selected_friend(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    borrow_state_mut(state)?.gameplay.battle_net.selected = Some(index);
    Ok(0)
}
fn features_enabled(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let enabled = state.profile.source_family.is_mainline_family()
        && state.gameplay.battle_net.connection.features_enabled;
    drop(state);
    enabled.into_stack(s)
}
fn connected(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let conn = &state.gameplay.battle_net.connection;
    let active =
        state.profile.source_family.is_mainline_family() && conn.features_enabled && conn.connected;
    drop(state);
    active.into_stack(s)
}
fn legacy_connected(s: &mut LuaState) -> LuaResult<u32> {
    if sim(s)?.profile.source_family.is_classic_family() {
        true.into_stack(s)
    } else {
        connected(s)
    }
}
