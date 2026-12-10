// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/guild_probes.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::frame::event as dispatch_event_now;
#[derive(Debug, Clone)]
pub struct GuildEvent {
    pub event_type: String,
    pub player1: String,
    pub player2: Option<String>,
    pub rank_name: Option<String>,
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
}
struct RosterRow {
    name: String,
    rank_name: String,
    rank_index: f64,
    level: f64,
    class_label: String,
    class_file: String,
    online: bool,
    guid: Option<String>,
}
pub(crate) fn self_rank_index(state: &mut LuaState) -> LuaResult<Option<i32>> {
    let world = &borrow_state(state)?.gameplay.guild;
    if world.name.is_none() {
        return Ok(None);
    }
    Ok(world.members.first().map(|m| m.rank_index))
}

fn is_guild_leader(state: &mut LuaState) -> LuaResult<u32> {
    let b = self_rank_index(state)?.is_some_and(|r| r == 1);
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_guild_promote(state: &mut LuaState) -> LuaResult<u32> {
    let b = self_rank_index(state)?.is_some_and(|r| r <= 2);
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_guild_demote(state: &mut LuaState) -> LuaResult<u32> {
    let b = self_rank_index(state)?.is_some_and(|r| r <= 2);
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_guild_remove(state: &mut LuaState) -> LuaResult<u32> {
    let b = borrow_state(state)?.gameplay.guild.name.is_some();
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_edit_public_note(state: &mut LuaState) -> LuaResult<u32> {
    let b = borrow_state(state)?.gameplay.guild.name.is_some();
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_edit_guild_details(state: &mut LuaState) -> LuaResult<bool> {
    let world = &borrow_state(state)?.gameplay.guild;
    Ok(world.name.is_some() && world.is_officer)
}

fn can_edit_motd(state: &mut LuaState) -> LuaResult<u32> {
    let b = can_edit_guild_details(state)?;
    state.push(Val::Bool(b));
    Ok(1)
}

fn can_edit_guild_info(state: &mut LuaState) -> LuaResult<u32> {
    if can_edit_guild_details(state)? {
        state.push(Val::Bool(true));
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

fn is_guild_member(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let found = borrow_state(state)?
        .gameplay
        .guild
        .members
        .iter()
        .any(|member| member.guid.as_deref() == Some(guid.as_str()));
    state.push(Val::Bool(found));
    Ok(1)
}

fn query_guild_event_log(state: &mut LuaState) -> LuaResult<u32> {
    dispatch_event_now(state, "GUILD_EVENT_LOG_UPDATE", &[])?;
    Ok(0)
}

fn get_num_guild_events(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?.gameplay.guild.log.len() as f64;
    state.push(Val::Num(n));
    Ok(1)
}

fn get_guild_event_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let zero_based = match usize::try_from(index.saturating_sub(1)) {
        Ok(i) => i,
        Err(_) => return push_nil_event_row(state),
    };
    let event = {
        let st = borrow_state(state)?;
        st.gameplay.guild.log.get(zero_based).cloned()
    };
    let Some(event) = event else {
        return push_nil_event_row(state);
    };
    let event_type = create_string(state, &event.event_type);
    let player1 = create_string(state, &event.player1);
    state.push(event_type);
    state.push(player1);
    match event.player2 {
        Some(name) => {
            let v = create_string(state, &name);
            state.push(v);
        }
        None => state.push(Val::Nil),
    }
    match event.rank_name {
        Some(rank) => {
            let v = create_string(state, &rank);
            state.push(v);
        }
        None => state.push(Val::Nil),
    }
    state.push(Val::Num(event.year as f64));
    state.push(Val::Num(event.month as f64));
    state.push(Val::Num(event.day as f64));
    state.push(Val::Num(event.hour as f64));
    Ok(8)
}

fn push_nil_event_row(state: &mut LuaState) -> LuaResult<u32> {
    for _ in 0..8 {
        state.push(Val::Nil);
    }
    Ok(8)
}

fn guild_news_sort(state: &mut LuaState) -> LuaResult<u32> {
    dispatch_event_now(state, "GUILD_NEWS_UPDATE", &[])?;
    Ok(0)
}

fn get_num_guild_members(state: &mut LuaState) -> LuaResult<u32> {
    let (total, online) = {
        let sim = borrow_state(state)?;
        let total = sim.gameplay.guild.members.len() as f64;
        let online = sim
            .gameplay
            .guild
            .members
            .iter()
            .filter(|member| member.online)
            .count() as f64;
        (total, online)
    };
    state.push(Val::Num(total));
    state.push(Val::Num(online));
    state.push(Val::Num(0.0));
    Ok(3)
}

fn get_guild_roster_size(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?.gameplay.guild.members.len() as f64;
    state.push(Val::Num(n));
    Ok(1)
}

fn get_guild_roster_motd(state: &mut LuaState) -> LuaResult<u32> {
    let motd = borrow_state(state)?.gameplay.guild.motd.clone();
    let val = create_string(state, &motd);
    state.push(val);
    Ok(1)
}

fn get_guild_roster_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let Ok(zero_based) = usize::try_from(index.saturating_sub(1)) else {
        return push_nil_roster_row(state);
    };
    let maybe_row = {
        let st = borrow_state(state)?;
        build_roster_row(&st, zero_based)
    };
    let Some(row) = maybe_row else {
        return push_nil_roster_row(state);
    };

    push_roster_row_values(state, &row);
    Ok(guild_roster_info_field_count(state))
}

fn push_roster_row_values(state: &mut LuaState, row: &RosterRow) {
    let name = create_string(state, &row.name);
    let rank = create_string(state, &row.rank_name);
    let class_label = create_string(state, &row.class_label);
    let class_file = create_string(state, &row.class_file);
    let empty = create_string_static(state, "");

    state.push(name); // 1: name
    state.push(rank); // 2: rankName
    state.push(Val::Num(row.rank_index)); // 3: rankIndex
    state.push(Val::Num(row.level)); // 4: level
    state.push(class_label); // 5: class
    state.push(empty); // 6: zone
    state.push(empty); // 7: note
    state.push(empty); // 8: officernote
    state.push(Val::Bool(row.online)); // 9: online
    state.push(Val::Num(0.0)); // 10: status
    state.push(class_file); // 11: classFileName
    state.push(Val::Num(0.0)); // 12: achievementPoints
    state.push(Val::Num(0.0)); // 13: achievementRank
    state.push(Val::Bool(false)); // 14: isMobile
    state.push(Val::Bool(false)); // 15: isSoREligible
    state.push(Val::Num(0.0)); // 16: standingID
    push_roster_guid(state, row);
}

fn push_roster_guid(state: &mut LuaState, row: &RosterRow) {
    if guild_roster_info_field_count(state) != 17 {
        return;
    }
    let guid = row
        .guid
        .as_deref()
        .map(|guid| create_string(state, guid))
        .unwrap_or(Val::Nil);
    state.push(guid);
}

fn build_roster_row(st: &crate::SimState, zero_based: usize) -> Option<RosterRow> {
    let member = st.gameplay.guild.members.get(zero_based)?;
    let rank_name = st
        .gameplay
        .guild
        .ranks
        .get((member.rank_index.saturating_sub(1)).max(0) as usize)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| "Member".into());
    let class_file = st
        .world
        .units
        .get("player")
        .map_or("", |p| p.class_file.as_str());
    let class_label = match st.data_provider.localized_classes(false) {
        DataLookup::Found { value, .. } => value
            .get(class_file)
            .cloned()
            .unwrap_or_else(|| class_file.into()),
        _ => class_file.into(),
    };
    Some(RosterRow {
        name: member.name.clone(),
        rank_name,
        rank_index: member.rank_index as f64 - 1.0,
        level: st.world.units.get("player").map_or(0, |p| p.level) as f64,
        class_label,
        class_file: class_file.to_owned(),
        online: member.online,
        guid: member.guid.clone(),
    })
}

fn push_nil_roster_row(state: &mut LuaState) -> LuaResult<u32> {
    for _ in 0..guild_roster_info_field_count(state) {
        state.push(Val::Nil);
    }
    Ok(guild_roster_info_field_count(state))
}
fn guild_roster_info_field_count(s: &LuaState) -> u32 {
    if borrow_state(s).is_ok_and(|host| host.profile.source_family.is_mainline_family()) {
        17
    } else {
        16
    }
}
fn can_view_guild_recipes(s: &mut LuaState) -> LuaResult<u32> {
    let v = borrow_state(s)?.gameplay.guild.recipes_viewable;
    v.into_stack(s)
}
fn num_news(s: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(s)?.gameplay.guild.news_count;
    n.into_stack(s)
}
fn query_news(s: &mut LuaState) -> LuaResult<u32> {
    {
        let mut host = borrow_state_mut(s)?;
        let now = host.clock.now_us;
        if host.profile.source_family.is_mainline_family() {
            let guild = &mut host.gameplay.guild;
            if guild.name.is_none()
                || guild
                    .last_news_request
                    .is_some_and(|last| now.saturating_sub(last) < 900_000_000)
            {
                return Ok(0);
            }
            guild.last_news_request = Some(now);
        }
    }
    dispatch_event_now(s, "GUILD_NEWS_UPDATE", &[])?;
    Ok(0)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("IsGuildMember", is_guild_member)?;
    lua.register_function("CanGuildRemove", can_guild_remove)?;
    lua.register_function("CanEditPublicNote", can_edit_public_note)?;
    lua.register_function("CanEditMOTD", can_edit_motd)?;
    lua.register_function("CanEditGuildInfo", can_edit_guild_info)?;
    lua.register_function("CanGuildPromote", can_guild_promote)?;
    lua.register_function("CanGuildDemote", can_guild_demote)?;
    lua.register_function("IsGuildLeader", is_guild_leader)?;
    lua.register_function("GuildNewsSort", guild_news_sort)?;
    lua.register_function("QueryGuildEventLog", query_guild_event_log)?;
    lua.register_function("GetNumGuildEvents", get_num_guild_events)?;
    lua.register_function("GetGuildEventInfo", get_guild_event_info)?;
    lua.register_function("GetNumGuildMembers", get_num_guild_members)?;
    lua.register_function("GetGuildRosterSize", get_guild_roster_size)?;
    lua.register_function("GetGuildRosterMOTD", get_guild_roster_motd)?;
    lua.register_function("GetGuildRosterInfo", get_guild_roster_info)?;
    lua.register_function("CanViewGuildRecipes", can_view_guild_recipes)?;
    lua.register_function("GetNumGuildNews", num_news)?;
    lua.register_function("QueryGuildNews", query_news)?;
    Ok(())
}
