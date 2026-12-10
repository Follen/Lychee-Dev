// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/friend_list.rs, c_api/c_friend_list_edit and who_routing, GPL-3.0-only).
use crate::{
    SimState, SourceFamily,
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
#[derive(Debug, Default)]
pub struct Friends {
    pub manager_unavailable: bool,
    pub list: Vec<SocialFriend>,
    pub ignores: Vec<String>,
    pub ignored_guids: std::collections::BTreeSet<String>,
    pub selected: Option<String>,
    pub selected_ignore: Option<String>,
    pub who: WhoRouting,
    pub chat_results: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct SocialFriend {
    /// Display name (character name or BattleTag).
    pub name: String,
    /// Character level.
    pub level: i32,
    /// Current zone/area.
    pub area: String,
    /// Class name (e.g. "Paladin").
    pub class_name: String,
    /// Player note set on this friend.
    pub note: String,
    /// Whether the friend is currently online.
    pub is_online: bool,
    /// Player GUID string (format: "Player-<realm>-<id>").
    pub guid: String,
}
#[derive(Debug, Default)]
pub struct WhoRouting {
    pub to_ui: bool,
    pub last_query: Option<String>,
    pub pending: Vec<String>,
    pub ui_results: Vec<String>,
    pub ui_query: Option<String>,
    pub excluded_classes: Vec<i32>,
    pub excluded_races: Vec<i32>,
    /// Last `C_FriendList.SortWho` order; `None` keeps the response order.
    pub sort: Option<WhoSort>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WhoSort {
    pub key: String,
    pub ascending: bool,
}

#[derive(Clone, Copy)]
struct FriendListRow {
    name: &'static str,
    level: i32,
    area: &'static str,
    class_name: &'static str,
    class_id: i32,
    race_str: &'static str,
    race_id: i32,
    gender: i32,
    full_guild_name: &'static str,
}

const FRIEND_LIST_ROWS: &[FriendListRow] = &[
    FriendListRow {
        name: "Alyth",
        level: 80,
        area: "Stormwind City",
        class_name: "Paladin",
        class_id: 2,
        race_str: "Human",
        race_id: 1,
        gender: 2,
        full_guild_name: "Heroes of Azeroth",
    },
    FriendListRow {
        name: "Brennor",
        level: 80,
        area: "Duskwood",
        class_name: "Warrior",
        class_id: 1,
        race_str: "Human",
        race_id: 1,
        gender: 2,
        full_guild_name: "Heroes of Azeroth",
    },
];

const WHO_RACE_FILTERS: &[(i32, &str)] = &[
    (1, "Human"),
    (2, "Orc"),
    (3, "Dwarf"),
    (4, "Night Elf"),
    (5, "Undead"),
    (6, "Tauren"),
    (7, "Gnome"),
    (8, "Troll"),
    (9, "Goblin"),
    (10, "Blood Elf"),
    (11, "Draenei"),
    (22, "Worgen"),
    (24, "Pandaren"),
];
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        super::register_namespace(
            state,
            "C_FriendList",
            &[("IsLegacyFriendSystemEnabled", |s| {
                let host = borrow_state(s)?;
                if host.gameplay.friends.manager_unavailable {
                    return Ok(0);
                }
                let enabled = host
                    .world
                    .cvars
                    .get("legacyFriendSystemEnabledClient")
                    .is_some_and(|value| value.parse::<i64>().is_ok_and(|n| n != 0));
                drop(host);
                s.push(Val::Bool(enabled));
                Ok(1)
            })],
        )?;
    }
    super::register_namespace(
        state,
        "C_FriendList",
        &[
            ("GetNumFriends", get_num_friends),
            ("GetNumOnlineFriends", get_num_online_friends),
            ("GetNumIgnores", get_num_ignores),
            ("GetIgnoreName", get_ignore_name),
            ("GetFriendInfoByIndex", get_friend_info_by_index),
            ("GetFriendInfoByName", get_friend_info_by_name),
            ("IsFriend", is_friend),
            ("GetWhoInfo", get_who_info),
            ("GetNumWhoResults", get_num_who_results),
            ("SetWhoToUi", set_who_to_ui),
            ("GetWhoRaceFilters", get_who_race_filters),
            ("ShowFriends", show_friends),
            ("AddFriend", add_friend),
            ("RemoveFriend", remove_friend),
            ("AddOrRemoveFriend", add_or_remove_friend),
            ("RemoveFriendByIndex", remove_friend_by_index),
            ("SetFriendNotesByIndex", set_friend_notes_by_index),
            ("GetSelectedFriend", get_selected_friend),
            ("SetSelectedFriend", set_selected_friend),
            ("AddIgnore", add_ignore),
            ("DelIgnore", del_ignore),
            ("AddOrDelIgnore", add_or_del_ignore),
            ("DelIgnoreByIndex", del_ignore_by_index),
            ("IsIgnored", is_ignored),
            ("IsOnIgnoredList", is_ignored),
            ("IsIgnoredByGuid", is_ignored_by_guid),
            ("GetFriendInfo", get_friend_info),
            ("SetFriendNotes", set_friend_notes),
            ("SendWho", c_send_who),
            ("SortWho", sort_who),
            ("GetSelectedIgnore", get_selected),
            ("SetSelectedIgnore", set_selected),
        ],
    )
}
fn get_num_friends(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.friends.list.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_num_online_friends(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?
        .gameplay
        .friends
        .list
        .iter()
        .filter(|friend| friend.is_online)
        .count();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_num_ignores(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.friends.ignores.len().min(50);
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_ignore_name(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let name = {
        let ignores = &borrow_state(state)?.gameplay.friends.ignores;
        index
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| ignores.get(index).cloned())
    };
    let value = name.map_or_else(|| Val::Nil, |name| create_string(state, &name));
    state.push(value);
    Ok(1)
}

fn get_friend_info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let Some(friend) = social_friend_by_display_index(state, index)? else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = build_friend_info_table(state, &friend);
    state.push(table);
    Ok(1)
}

fn get_friend_info_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let friend = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .friends
            .list
            .iter()
            .find(|friend| friend.name == name)
            .cloned()
    };
    let Some(friend) = friend else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = build_friend_info_table(state, &friend);
    state.push(table);
    Ok(1)
}

fn is_friend(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let is_friend = borrow_state(state)?
        .gameplay
        .friends
        .list
        .iter()
        .any(|friend| friend.name == name);
    state.push(Val::Bool(is_friend));
    Ok(1)
}

fn get_who_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let Some(row) = who_row_by_index(state, index)? else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let who_info = build_who_info_table(state, row);
    state.push(who_info);
    Ok(1)
}

fn get_who_race_filters(state: &mut LuaState) -> LuaResult<u32> {
    let filters = create_table(state);
    state.push(filters);
    let Val::Table(filters_ref) = filters else {
        return Ok(1);
    };
    for (index, (race_id, race_name)) in WHO_RACE_FILTERS.iter().enumerate() {
        let filter = create_table(state);
        if let Some(table) = state.gc.tables.get_mut(filters_ref) {
            let key = Val::Num((index + 1) as f64);
            let _ = table.raw_set(key, filter, &state.gc.string_arena);
        }
        state.gc.barrier_back(filters_ref);
        let name = create_string(state, race_name);
        table_set_static(state, filter, "name", name);
        table_set_static(state, filter, "ID", Val::Num(f64::from(*race_id)));
    }
    Ok(1)
}

fn get_num_who_results(state: &mut LuaState) -> LuaResult<u32> {
    let who_count = who_rows(&*borrow_state(state)?).count() as f64;
    state.push(Val::Num(who_count));
    state.push(Val::Num(who_count));
    Ok(2)
}

fn set_who_to_ui(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    crate::lua_api::methods::borrow_state_mut(state)?
        .gameplay
        .friends
        .who
        .to_ui = enabled;
    Ok(0)
}

fn who_row_by_index(state: &LuaState, index: i32) -> LuaResult<Option<&'static FriendListRow>> {
    let Some(zero_based) = index.checked_sub(1).and_then(|i| usize::try_from(i).ok()) else {
        return Ok(None);
    };
    let sim = borrow_state(state)?;
    let mut rows: Vec<_> = who_rows(&sim).collect();
    if let Some(sort) = sim.gameplay.friends.who.sort.as_ref() {
        rows.sort_by(|a, b| who_sort_key(a, &sort.key).cmp(&who_sort_key(b, &sort.key)));
        if !sort.ascending {
            rows.reverse();
        }
    }
    Ok(rows.get(zero_based).copied())
}

fn who_rows(sim: &crate::lua_api::SimState) -> impl Iterator<Item = &'static FriendListRow> {
    let query = sim.profile.source_family.is_mainline_family().then(|| {
        sim.gameplay
            .friends
            .who
            .ui_query
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase()
    });
    FRIEND_LIST_ROWS.iter().filter(move |row| {
        !sim.gameplay
            .friends
            .who
            .excluded_classes
            .contains(&row.class_id)
            && !sim
                .gameplay
                .friends
                .who
                .excluded_races
                .contains(&row.race_id)
            && query
                .as_deref()
                .is_none_or(|query| matches_who_query(row, query, sim.profile.source_family))
    })
}

fn matches_who_query(row: &FriendListRow, query: &str, family: SourceFamily) -> bool {
    if family == SourceFamily::Mainline
        && let Some(matched) =
            matches_retail_typed_filter(row.class_name, row.race_str, row.level, query)
    {
        return matched;
    }
    matches_local_row(row.name, row.area, row.level, query)
}

fn who_sort_key(row: &FriendListRow, key: &str) -> (i32, &'static str) {
    match key {
        "name" => (0, row.name),
        "level" => (row.level, ""),
        "class" => (0, row.class_name),
        "zone" => (0, row.area),
        "guild" => (0, row.full_guild_name),
        "race" => (0, row.race_str),
        _ => (0, ""),
    }
}

fn social_friend_by_display_index(
    state: &mut LuaState,
    index: i32,
) -> LuaResult<Option<SocialFriend>> {
    let Some(zero_based) = usize::try_from(i64::from(index) - 1).ok() else {
        return Ok(None);
    };
    let friends = friends_in_display_order(&borrow_state(state)?.gameplay.friends.list);
    Ok(friends.get(zero_based).cloned())
}

fn build_who_info_table(state: &mut LuaState, row: &FriendListRow) -> Val {
    let table = create_table(state);
    let full_name = create_string(state, row.name);
    let name = create_string(state, row.name);
    let class_str = create_string(state, row.class_name);
    let filename = create_string(state, &row.class_name.to_uppercase());
    let area = create_string(state, row.area);
    let race_str = create_string(state, row.race_str);
    let full_guild_name = create_string(state, row.full_guild_name);
    table_set_static(state, table, "fullName", full_name);
    table_set_static(state, table, "name", name);
    table_set_static(state, table, "level", Val::Num(row.level as f64));
    table_set_static(state, table, "classStr", class_str);
    table_set_static(state, table, "filename", filename);
    table_set_static(state, table, "area", area);
    table_set_static(state, table, "raceStr", race_str);
    table_set_static(state, table, "gender", Val::Num(row.gender as f64));
    table_set_static(state, table, "fullGuildName", full_guild_name);
    table
}
fn is_ignored_by_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = name_argument(state)?;
    let ignored = borrow_state(state)?
        .gameplay
        .friends
        .ignored_guids
        .contains(&guid);
    state.push(Val::Bool(ignored));
    Ok(1)
}

fn string_argument(state: &mut LuaState, index: i32) -> LuaResult<Option<String>> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, index))?;
    match value {
        Val::Nil => Ok(None),
        Val::Str(_) | Val::Num(_) => Ok(val_to_string(state, value)),
        _ => Err(runtime_error("C_FriendList: expected a string")),
    }
}

fn name_argument(state: &mut LuaState) -> LuaResult<String> {
    string_argument(state, 1)?
        .filter(|name| !name.is_empty())
        .ok_or_else(|| runtime_error("C_FriendList: name is required"))
}

fn index_argument(state: &mut LuaState, index: i32) -> LuaResult<Option<usize>> {
    let number = i64::from_stack(state, index)?;
    Ok(usize::try_from(number).ok().and_then(|n| n.checked_sub(1)))
}

fn friend_position(sim: &SimState, name: &str) -> Option<usize> {
    sim.gameplay
        .friends
        .list
        .iter()
        .position(|friend| friend.name.eq_ignore_ascii_case(name))
}

fn friend_name_at(sim: &SimState, slot: Option<usize>) -> Option<String> {
    friends_in_display_order(&sim.gameplay.friends.list)
        .get(slot?)
        .map(|friend| friend.name.clone())
}

fn offline_friend(name: String, note: String) -> SocialFriend {
    SocialFriend {
        name,
        level: 0,
        area: String::new(),
        class_name: String::new(),
        note,
        is_online: false,
        guid: String::new(),
    }
}

fn insert_friend(sim: &mut SimState, name: String, note: String) {
    if friend_position(sim, &name).is_none() {
        sim.gameplay.friends.list.push(offline_friend(name, note));
        sim.events.push_simple("FRIENDLIST_UPDATE");
    }
}

fn delete_friend(sim: &mut SimState, name: &str) -> bool {
    let Some(position) = friend_position(sim, name) else {
        return false;
    };
    let removed = sim.gameplay.friends.list.remove(position);
    if sim.gameplay.friends.selected.as_deref() == Some(removed.name.as_str()) {
        sim.gameplay.friends.selected = None;
    }
    sim.events.push_simple("FRIENDLIST_UPDATE");
    true
}

fn add_friend(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let note = string_argument(state, 2)?.unwrap_or_default();
    insert_friend(&mut *borrow_state_mut(state)?, name, note);
    Ok(0)
}

fn remove_friend(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let removed = delete_friend(&mut *borrow_state_mut(state)?, &name);
    state.push(Val::Bool(removed));
    Ok(1)
}

fn add_or_remove_friend(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let note = string_argument(state, 2)?.unwrap_or_default();
    let mut sim = borrow_state_mut(state)?;
    if !delete_friend(&mut sim, &name) {
        insert_friend(&mut sim, name, note);
    }
    Ok(0)
}

fn remove_friend_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let slot = index_argument(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(name) = friend_name_at(&sim, slot) {
        delete_friend(&mut sim, &name);
    }
    Ok(0)
}

fn set_friend_notes_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let slot = index_argument(state, 1)?;
    let note = string_argument(state, 2)?.unwrap_or_default();
    let mut sim = borrow_state_mut(state)?;
    let position = friend_name_at(&sim, slot).and_then(|name| friend_position(&sim, &name));
    if let Some(position) = position {
        sim.gameplay.friends.list[position].note = note;
        sim.events.push_simple("FRIENDLIST_UPDATE");
    }
    Ok(0)
}

fn get_selected_friend(state: &mut LuaState) -> LuaResult<u32> {
    let index = {
        let sim = borrow_state(state)?;
        sim.gameplay.friends.selected.as_ref().and_then(|name| {
            friends_in_display_order(&sim.gameplay.friends.list)
                .iter()
                .position(|friend| &friend.name == name)
        })
    };
    state.push(index.map_or(Val::Nil, |slot| Val::Num((slot + 1) as f64)));
    Ok(1)
}

fn set_selected_friend(state: &mut LuaState) -> LuaResult<u32> {
    let slot = index_argument(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.friends.selected = friend_name_at(&sim, slot);
    Ok(0)
}

fn ignore_position(sim: &SimState, name: &str) -> Option<usize> {
    sim.gameplay
        .friends
        .ignores
        .iter()
        .position(|ignored| ignored.eq_ignore_ascii_case(name))
}

fn insert_ignore(sim: &mut SimState, name: String) -> bool {
    if ignore_position(sim, &name).is_some() {
        return false;
    }
    sim.gameplay.friends.ignores.push(name);
    sim.events.push_simple("IGNORELIST_UPDATE");
    true
}

fn delete_ignore(sim: &mut SimState, slot: Option<usize>) -> bool {
    let Some(slot) = slot.filter(|slot| *slot < sim.gameplay.friends.ignores.len()) else {
        return false;
    };
    let removed = sim.gameplay.friends.ignores.remove(slot);
    if sim.gameplay.friends.selected_ignore.as_deref() == Some(removed.as_str()) {
        sim.gameplay.friends.selected_ignore = None;
    }
    sim.events.push_simple("IGNORELIST_UPDATE");
    true
}

fn add_ignore(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let added = insert_ignore(&mut *borrow_state_mut(state)?, name);
    state.push(Val::Bool(added));
    Ok(1)
}

fn del_ignore(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let mut sim = borrow_state_mut(state)?;
    let slot = ignore_position(&sim, &name);
    let removed = delete_ignore(&mut sim, slot);
    drop(sim);
    state.push(Val::Bool(removed));
    Ok(1)
}

fn add_or_del_ignore(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let mut sim = borrow_state_mut(state)?;
    let slot = ignore_position(&sim, &name);
    if !delete_ignore(&mut sim, slot) {
        insert_ignore(&mut sim, name);
    }
    Ok(0)
}

fn del_ignore_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let slot = index_argument(state, 1)?;
    delete_ignore(&mut *borrow_state_mut(state)?, slot);
    Ok(0)
}

fn is_ignored(state: &mut LuaState) -> LuaResult<u32> {
    let name = name_argument(state)?;
    let ignored = ignore_position(&*borrow_state(state)?, &name).is_some();
    state.push(Val::Bool(ignored));
    Ok(1)
}
pub(crate) fn friends_in_display_order(friends: &[SocialFriend]) -> Vec<SocialFriend> {
    let mut ordered = friends.to_vec();
    ordered.sort_by_key(|friend| !friend.is_online);
    ordered
}

pub(crate) fn show_friends(state: &mut LuaState) -> lychee_lua_vm::LuaResult<u32> {
    borrow_state_mut(state)?
        .events
        .push_simple("FRIENDLIST_UPDATE");
    Ok(0)
}

pub(crate) fn build_friend_info_table(state: &mut LuaState, friend: &SocialFriend) -> Val {
    let table = create_table(state);
    let name = create_string(state, &friend.name);
    let full_name = create_string(state, &friend.name);
    let area = create_string(state, &friend.area);
    let class_name = create_string(state, &friend.class_name);
    let class_str = create_string(state, &friend.class_name);
    let filename = create_string(state, &friend.class_name.to_uppercase());
    let notes = create_string(state, &friend.note);
    let guid = create_string(state, &friend.guid);
    let race_str = create_string(state, "Human");
    let full_guild_name = create_string(state, "Heroes of Azeroth");
    table_set_static(state, table, "name", name);
    table_set_static(state, table, "fullName", full_name);
    table_set_static(state, table, "level", Val::Num(friend.level as f64));
    table_set_static(state, table, "area", area);
    table_set_static(state, table, "className", class_name);
    table_set_static(state, table, "classStr", class_str);
    table_set_static(state, table, "filename", filename);
    table_set_static(state, table, "notes", notes);
    table_set_static(state, table, "connected", Val::Bool(friend.is_online));
    table_set_static(state, table, "guid", guid);
    table_set_static(state, table, "raceStr", race_str);
    table_set_static(state, table, "gender", Val::Num(2.0));
    table_set_static(state, table, "fullGuildName", full_guild_name);
    table
}
fn get_selected(state: &mut LuaState) -> LuaResult<u32> {
    let selected = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .friends
            .selected_ignore
            .as_ref()
            .and_then(|identity| {
                sim.gameplay
                    .friends
                    .ignores
                    .iter()
                    .position(|name| name == identity)
                    .map(|index| index + 1)
            })
    };
    state.push(selected.map_or(Val::Nil, |index| Val::Num(index as f64)));
    Ok(1)
}
fn set_selected(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.friends.selected_ignore = index
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| sim.gameplay.friends.ignores.get(index).cloned());
    Ok(0)
}
fn get_friend_info(state: &mut LuaState) -> LuaResult<u32> {
    let argument = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let name = val_to_string(state, argument).ok_or_else(|| {
        lychee_lua_vm::runtime_error(
            "C_FriendList.GetFriendInfo: argument 1 must be a UTF-8 string",
        )
    })?;
    let friend = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .friends
            .list
            .iter()
            .find(|friend| friend.name == name)
            .cloned()
    };
    let info = match friend {
        Some(friend) => build_friend_info_table(state, &friend),
        None => Val::Nil,
    };
    state.push(info);
    Ok(1)
}
fn set_friend_notes(state: &mut LuaState) -> LuaResult<u32> {
    let name_argument = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let notes_argument = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?;
    let name = val_to_string(state, name_argument).ok_or_else(|| {
        lychee_lua_vm::runtime_error(
            "C_FriendList.SetFriendNotes: argument 1 must be a UTF-8 string",
        )
    })?;
    let notes = val_to_string(state, notes_argument).ok_or_else(|| {
        lychee_lua_vm::runtime_error(
            "C_FriendList.SetFriendNotes: argument 2 must be a UTF-8 string",
        )
    })?;
    let found = {
        let mut sim = borrow_state_mut(state)?;
        match sim
            .gameplay
            .friends
            .list
            .iter_mut()
            .find(|friend| friend.name == name)
        {
            Some(friend) => {
                friend.note = notes;
                true
            }
            None => false,
        }
    };
    state.push(Val::Bool(found));
    Ok(1)
}
fn route_who_response(state: &LuaState, destination: Option<bool>) -> LuaResult<bool> {
    let query = String::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.friends.who.last_query = Some(query.clone());
    let response = sim.gameplay.friends.who.pending.clone();
    let to_ui = destination.unwrap_or(sim.gameplay.friends.who.to_ui);
    if to_ui {
        sim.gameplay.friends.who.ui_query = Some(query);
        sim.gameplay.friends.who.ui_results = response;
    } else {
        sim.gameplay.friends.chat_results.extend(response);
    }
    Ok(to_ui)
}

fn c_send_who(state: &mut LuaState) -> LuaResult<u32> {
    if !matches!(stack_val(state, 2), Val::Nil | Val::Num(_)) {
        return Err(runtime_error(
            "C_FriendList.SendWho: origin must be a number",
        ));
    }
    if !matches!(stack_val(state, 3), Val::Nil | Val::Table(_)) {
        return Err(runtime_error(
            "C_FriendList.SendWho: filters must be a SendWhoFilters table",
        ));
    }
    if borrow_state(state)?.profile.source_family == SourceFamily::Forever {
        read_who_exclusions(state)?;
    }
    if route_who_response(state, retail_origin_destination(state))? {
        borrow_state_mut(state)?
            .events
            .push_simple("WHO_LIST_UPDATE");
    }
    Ok(0)
}

fn retail_origin_destination(state: &LuaState) -> Option<bool> {
    let family = borrow_state(state).ok()?.profile.source_family;
    if family != SourceFamily::Mainline {
        return None;
    }
    match stack_val(state, 2) {
        Val::Num(1.0) => Some(true),
        Val::Num(2.0) => Some(false),
        _ => None,
    }
}

pub(crate) fn matches_local_row(name: &str, area: &str, level: i32, query: &str) -> bool {
    if let Some((zone, levels)) = query
        .strip_prefix("z-\"")
        .and_then(|tag| tag.split_once('"'))
    {
        return area.eq_ignore_ascii_case(zone)
            && (levels.trim().is_empty() || level_matches(level, levels.trim()));
    }
    if let Some(zone) = query.strip_prefix("z-") {
        return area.to_lowercase().contains(zone);
    }
    let name_filter = query.strip_prefix("n-").unwrap_or(query).trim_matches('"');
    name.to_lowercase().contains(name_filter)
}

pub(crate) fn matches_retail_typed_filter(
    class: &str,
    race: &str,
    level: i32,
    query: &str,
) -> Option<bool> {
    if let Some(class_filter) = query.strip_prefix("c-") {
        return Some(matches_class_and_level(class, level, class_filter));
    }
    if let Some(race_filter) = query.strip_prefix("r-") {
        return Some(race.to_lowercase().contains(race_filter.trim_matches('"')));
    }
    parse_level_range(query).map(|range| range.contains(&level))
}

fn matches_class_and_level(class: &str, level: i32, filter: &str) -> bool {
    let (class_filter, range) = filter
        .rsplit_once(' ')
        .and_then(|(name, levels)| Some((name, parse_level_range(levels)?)))
        .map_or((filter, None), |(name, range)| (name, Some(range)));
    class
        .to_lowercase()
        .contains(class_filter.trim_matches('"'))
        && range.is_none_or(|range| range.contains(&level))
}

fn level_matches(level: i32, levels: &str) -> bool {
    parse_level_range(levels).is_some_and(|range| range.contains(&level))
}

fn parse_level_range(levels: &str) -> Option<std::ops::RangeInclusive<i32>> {
    let (low, high) = levels.split_once('-')?;
    Some(low.parse::<i32>().ok()?..=high.parse::<i32>().ok()?)
}

fn sort_who(state: &mut LuaState) -> LuaResult<u32> {
    let key = String::from_stack(state, 1)?;
    let ascending = match stack_val(state, 2) {
        Val::Nil => None,
        Val::Bool(flag) => Some(flag),
        _ => {
            return Err(runtime_error(
                "C_FriendList.SortWho: ascending must be a boolean",
            ));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let routing = &mut sim.gameplay.friends.who;
    let ascending = ascending.unwrap_or_else(
        || !matches!(&routing.sort, Some(sort) if sort.key == key && sort.ascending),
    );
    routing.sort = Some(WhoSort { key, ascending });
    if sim.profile.source_family == SourceFamily::Mainline {
        drop(sim);
        borrow_state_mut(state)?
            .events
            .push_simple("WHO_LIST_UPDATE");
    } else {
        sim.events.push_simple("WHO_LIST_UPDATE");
    }
    Ok(0)
}

fn read_who_exclusions(state: &mut LuaState) -> LuaResult<()> {
    let filters = stack_val(state, 3);
    let classes = read_filter_ids(state, filters, "classIDs")?;
    let races = read_filter_ids(state, filters, "raceIDs")?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.friends.who.excluded_classes = classes;
    sim.gameplay.friends.who.excluded_races = races;
    Ok(())
}

fn read_filter_ids(state: &mut LuaState, filters: Val, key: &str) -> LuaResult<Vec<i32>> {
    if filters == Val::Nil {
        return Ok(Vec::new());
    }
    let value = crate::lua_api::methods::table_get(state, filters, key);
    if value == Val::Nil {
        return Ok(Vec::new());
    }
    let Val::Table(reference) = value else {
        return Err(runtime_error(
            "C_FriendList.SendWho: filter IDs must be an array",
        ));
    };
    let table = state
        .gc
        .tables
        .get(reference)
        .ok_or_else(|| runtime_error("Who filter array collected"))?;
    (1..=table.len(&state.gc.string_arena))
        .map(|index| match table.get_int(index as i64) {
            Val::Num(id) if id.fract() == 0.0 => Ok(id as i32),
            _ => Err(runtime_error(
                "C_FriendList.SendWho: filter ID must be an integer",
            )),
        })
        .collect()
}
