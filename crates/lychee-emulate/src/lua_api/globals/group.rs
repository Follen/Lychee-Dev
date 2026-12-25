use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct Group {
    pub cross_faction: bool,
    pub unit_ranges: BTreeMap<String, bool>,
    pub raid_markers_enabled: bool,
    pub raid_markers: BTreeMap<u32, Option<String>>,
    pub loose_target: bool,
    pub raid_indices: BTreeMap<String, u32>,
    /// Reaction of an observed pair of GUIDs on the native 1 (hated) to 8 (exalted) scale.
    pub ready_responses: BTreeMap<String, bool>,
    pub ready_expires: Option<f64>,
    pub lfg_restricted: bool,
    pub reactions: BTreeMap<(String, String), u8>,
    pub ai_guids: BTreeSet<String>,
    pub other_party_guids: BTreeSet<String>,
    pub walk_in: bool,
    pub allow_conversion: bool,
    pub raid: bool,
    pub assistants: BTreeSet<String>,
    pub everyone_assistant: bool,
    /// Member unit tokens mapped to their assigned roles, including the local player.
    pub roles: BTreeMap<String, String>,
    pub leader: Option<String>,
    pub loot_method: Option<u32>,
    pub party_loot_master: Option<u32>,
    pub raid_loot_master: Option<u32>,
    pub restrict_pings: u32,
    pub abandon_vote_active: bool,
    pub abandon_vote_response: Option<bool>,
    pub abandon_vote_responses_count: u32,
    pub abandon_vote_cooldown: f64,
    pub abandon_shutdown_time: f64,
    pub delve_in_progress: bool,
    pub delve_complete: bool,
    pub pending_invites: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RatedBracket {
    pub rating: u32,
    pub season_best: u32,
    pub weekly_best: u32,
    pub season_played: u32,
    pub season_won: u32,
    pub week_played: u32,
    pub week_won: u32,
    pub last_week_best: u32,
    pub has_won: bool,
    pub tier: Option<u32>,
    pub rank: u32,
    pub team_size: u32,
    pub season_rounds: (u32, u32),
    pub week_rounds: (u32, u32),
}
#[derive(Default)]
pub struct Arena {
    pub brackets: BTreeMap<u32, RatedBracket>,
    pub selected_roles: [bool; 3],
    pub considered_arena: bool,
    pub match_state: u8,
    pub crowd_control: BTreeMap<String, (u32, f64, f64)>,
    pub season: u32,
    pub team_season: bool,
    pub opponent_specs: Vec<u32>,
    pub rated_info_requested: bool,
    pub rewards_requested: bool,
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetNextAvailableRaidTargetMarkerIndex", |s| {
        let start = i32::from_stack(s, 1)?;
        if !(1..=8).contains(&start) {
            return Err(lychee_lua_vm::runtime_error(
                "startIndex must be between 1 and 8",
            ));
        }
        let reverse = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
        let wrap = Option::<bool>::from_stack(s, 3)?.unwrap_or(false);
        let allow_dead = Option::<bool>::from_stack(s, 4)?.unwrap_or(false);
        let h = sim(s)?;
        let mut used = [false; 9];
        for (guid, &marker) in &h.gameplay.raid_targets {
            let reusable = allow_dead
                && h.world
                    .units
                    .values()
                    .any(|u| &u.guid == guid && u.health <= 0)
                && h.world
                    .units
                    .get("player")
                    .and_then(|p| {
                        h.gameplay
                            .group
                            .reactions
                            .get(&(p.guid.clone(), guid.clone()))
                    })
                    .is_some_and(|r| *r < 5);
            if !reusable && (1..=8).contains(&marker) {
                used[marker as usize] = true;
            }
        }
        let dir = if reverse { -1 } else { 1 };
        let found = (0..8)
            .map(|i| start + i * dir)
            .take_while(|i| wrap || (1..=8).contains(i))
            .map(|i| (i - 1).rem_euclid(8) + 1)
            .find(|&i| !used[i as usize])
            .unwrap_or_default();
        drop(h);
        found.into_stack(s)
    })?;
    lua.register_function(
        "IsRaidMarkerSystemEnabled",
        sim_global_get!(|host| host.gameplay.group.raid_markers_enabled),
    )?;
    lua.register_function("IsRaidMarkerActive", |s| {
        let id = u32::from_stack(s, 1)?;
        let active = sim(s)?.gameplay.group.raid_markers.contains_key(&id);
        active.into_stack(s)
    })?;
    lua.register_function("PlaceRaidMarker", |s| {
        let index = u32::from_stack(s, 1)?;
        let unit = Option::<String>::from_stack(s, 2)?;
        let mut h = sim_mut(s)?;
        if !h.gameplay.group.raid_markers_enabled || !(1..=8).contains(&index) {
            return Ok(0);
        }
        h.gameplay.group.raid_markers.insert(index, unit);
        drop(h);
        crate::lua_api::frame::event(s, "RAID_TARGET_UPDATE", &[])?;
        Ok(0)
    })?;
    lua.register_function("ClearRaidMarker", |s| {
        let index = Option::<u32>::from_stack(s, 1)?;
        let mut h = sim_mut(s)?;
        let marks = &mut h.gameplay.group.raid_markers;
        let changed = if let Some(i) = index {
            marks.remove(&i).is_some()
        } else {
            let changed = !marks.is_empty();
            marks.clear();
            changed
        };
        drop(h);
        if changed {
            crate::lua_api::frame::event(s, "RAID_TARGET_UPDATE", &[])?;
        }
        Ok(0)
    })?;
    globals_table! { lua;
        GetRaidTargetIndex => crate::c_api::unit_auras::get_raid_target_index,
        IsTargetLoose => sim_global_get!(|host| host.gameplay.group.loose_target),
    }?;
    lua.register_function("UnitLeadsAnyGroup", |s| {
        let token = String::from_stack(s, 1)?;
        let v = sim(s)?.gameplay.group.leader.as_ref() == Some(&token);
        v.into_stack(s)
    })?;
    lua.register_function("UnitInRange", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let host = sim(s)?;
        let value = if token == "player" {
            Some(true)
        } else {
            host.gameplay.group.unit_ranges.get(&token).copied()
        };
        drop(host);
        (value, value.is_some()).into_stack(s)
    })?;
    lua.register_function("UnitIsPlayer", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let value =
            super::unit_identity::unit(&h, &token).is_some_and(|u| u.guid.starts_with("Player-"));
        drop(h);
        value.into_stack(s)
    })?;
    lua.register_function("UnitInParty", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let roles = &h.gameplay.group.roles;
        let value = roles.contains_key(&token)
            || (!roles.is_empty() && matches!(token.as_str(), "player" | "pet" | "vehicle"));
        drop(h);
        value.into_stack(s)
    })?;
    lua.register_function("UnitInRaid", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let group = &h.gameplay.group;
        let value = group
            .raid
            .then(|| group.raid_indices.get(&token).copied())
            .flatten();
        drop(h);
        value.into_stack(s)
    })?;
    for name in ["UnitIsEnemy", "UnitCanAttack"] {
        lua.register_function(name, |s| {
            let r = reaction(s, 1, 2)?;
            r.is_some_and(|r| r < 4).into_stack(s)
        })?;
    }
    for name in ["UnitIsFriend", "UnitCanAssist", "UnitCanCooperate"] {
        lua.register_function(name, |s| {
            let r = reaction(s, 1, 2)?;
            r.is_some_and(|r| r > 4).into_stack(s)
        })?;
    }
    lua.register_function("UnitSelectionColor", |s| {
        let r = reaction(s, 0, 1)?.unwrap_or(4);
        let color = if r < 4 {
            (1., 0., 0.)
        } else if r > 4 {
            (0., 1., 0.)
        } else {
            (1., 1., 0.)
        };
        color.into_stack(s)
    })?;
    lua.register_function("UnitInOtherParty", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let v = super::unit_identity::unit(&h, &token)
            .is_some_and(|u| h.gameplay.group.other_party_guids.contains(&u.guid));
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function("UnitInPartyIsAI", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let group = &h.gameplay.group;
        let v = !group.roles.is_empty()
            && super::unit_identity::unit(&h, &token)
                .is_some_and(|u| group.ai_guids.contains(&u.guid));
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function("UnitIsHumanPlayer", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let v = super::unit_identity::unit(&h, &token).is_some_and(|u| {
            u.guid.starts_with("Player-") && !h.gameplay.group.ai_guids.contains(&u.guid)
        });
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function("IsPVPTimerRunning", |s| {
        let h = sim(s)?;
        let active = h
            .gameplay
            .pvp_flag_expiry
            .is_some_and(|at| at > h.clock.seconds());
        drop(h);
        active.into_stack(s)
    })?;
    lua.register_function("GetPVPTimer", |s| {
        let h = sim(s)?;
        let ms = h
            .gameplay
            .pvp_flag_expiry
            .map_or(0., |d| (d - h.clock.seconds()).max(0.) * 1000.);
        drop(h);
        ms.into_stack(s)
    })?;
    lua.register_function("GetPVPRoles", |s| {
        let [t, h, d] = sim(s)?.gameplay.arena.selected_roles;
        (t, h, d).into_stack(s)
    })?;
    lua.register_function("SetPVPRoles", |s| {
        let roles = [
            bool::from_stack(s, 1)?,
            bool::from_stack(s, 2)?,
            bool::from_stack(s, 3)?,
        ];
        let changed = {
            let mut h = sim_mut(s)?;
            let a = &mut h.gameplay.arena;
            let changed = a.selected_roles != roles;
            a.selected_roles = roles;
            changed
        };
        if changed {
            crate::lua_api::frame::event(s, "PVP_ROLE_UPDATE", &[])?;
        }
        Ok(0)
    })?;
    lua.register_function("GetPersonalRatedInfo", |s| {
        let i = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let b = h
            .gameplay
            .arena
            .brackets
            .get(&i)
            .copied()
            .unwrap_or_default();
        let main = h.profile.source_family.is_mainline_family();
        drop(h);
        (b.rating, b.season_best, b.weekly_best, b.season_played).into_stack(s)?;
        (b.season_won, b.week_played, b.week_won, b.last_week_best).into_stack(s)?;
        (b.has_won, b.tier, b.rank).into_stack(s)?;
        if main {
            (
                b.season_rounds.0,
                b.season_rounds.1,
                b.week_rounds.0,
                b.week_rounds.1,
            )
                .into_stack(s)?;
            Ok(15)
        } else {
            b.team_size.into_stack(s)?;
            Ok(12)
        }
    })?;
    globals_table! { lua;
        GetCurrentArenaSeasonUsesTeams => sim_global_get!(|host| host.gameplay.arena.team_season),
        GetCurrentArenaSeason => sim_global_get!(|host| host.gameplay.arena.season),
    }?;
    lua.register_function("GetNumArenaOpponents", |s| {
        let h = sim(s)?;
        let n = (1..=5)
            .filter(|i| h.world.units.contains_key(&format!("arena{i}")))
            .count() as u32;
        drop(h);
        n.into_stack(s)
    })?;
    lua.register_function("GetNumArenaOpponentSpecs", |s| {
        let count = sim(s)?.gameplay.arena.opponent_specs.len();
        (count as u32).into_stack(s)
    })?;
    lua.register_function("GetArenaOpponentSpec", |s| {
        let index = u32::from_stack(s, 1)?;
        let spec = sim(s)?
            .gameplay
            .arena
            .opponent_specs
            .get(index.wrapping_sub(1) as usize)
            .copied()
            .unwrap_or_default();
        spec.into_stack(s)
    })?;
    lua.register_function("RequestRatedInfo", |s| {
        sim_mut(s)?.gameplay.arena.rated_info_requested = true;
        Ok(0)
    })?;
    lua.register_function("RequestPVPRewards", |s| {
        sim_mut(s)?.gameplay.arena.rewards_requested = true;
        Ok(0)
    })?;
    lua.register_function("IsInGroup", |s| {
        let grouped = !sim(s)?.gameplay.group.roles.is_empty();
        grouped.into_stack(s)
    })?;
    lua.register_function("IsInRaid", sim_global_get!(|host| host.gameplay.group.raid))?;
    lua.register_function("UnitIsGroupAssistant", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let g = &h.gameplay.group;
        let v = g.raid
            && (g.assistants.contains(&token)
                || g.everyone_assistant && g.roles.contains_key(&token));
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function(
        "IsEveryoneAssistant",
        sim_global_get!(|host| host.gameplay.group.everyone_assistant),
    )?;
    lua.register_function("GetNumGroupMembers", |s| {
        let count = sim(s)?.gameplay.group.roles.len();
        (count as u32).into_stack(s)
    })?;
    lua.register_function("GetNumSubgroupMembers", |s| {
        let host = sim(s)?;
        let count = host
            .gameplay
            .group
            .roles
            .keys()
            .filter(|unit| unit.starts_with("party"))
            .count();
        drop(host);
        (count as u32).into_stack(s)
    })?;
    lua.register_function("UnitIsGroupLeader", |s| {
        let unit = String::from_stack(s, 1)?;
        let leader = sim(s)?.gameplay.group.leader.as_deref() == Some(&unit);
        leader.into_stack(s)
    })?;
    lua.register_function("GetReadyCheckStatus", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let g = &h.gameplay.group;
        let status = match g.ready_responses.get(&token) {
            Some(true) => Some("ready"),
            Some(false) => Some("notready"),
            None if g.ready_expires.is_some_and(|v| v > h.clock.seconds()) => Some("waiting"),
            None => None,
        };
        drop(h);
        status.into_stack(s)
    })?;
    lua.register_function(
        "HasLFGRestrictions",
        sim_global_get!(|host| host.gameplay.group.lfg_restricted),
    )?;
    lua.register_function("UnitGroupRolesAssignedEnum", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let role = match sim(s)?.gameplay.group.roles.get(&token).map(String::as_str) {
            Some("TANK") => 0,
            Some("HEALER") => 1,
            Some("DAMAGER") => 2,
            _ => -1,
        };
        role.into_stack(s)
    })?;
    lua.register_function("UnitGroupRolesAssigned", |s| {
        let unit = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let role = sim(s)?
            .gameplay
            .group
            .roles
            .get(&unit)
            .cloned()
            .unwrap_or_else(|| "NONE".into());
        role.into_stack(s)
    })?;
    lua.register_function("GetGroupMemberCounts", |s| {
        let host = sim(s)?;
        let mut counts =
            BTreeMap::from([("TANK", 0), ("HEALER", 0), ("DAMAGER", 0), ("NOROLE", 0)]);
        for role in host.gameplay.group.roles.values() {
            let key = match role.as_str() {
                "TANK" => "TANK",
                "HEALER" => "HEALER",
                "DAMAGER" => "DAMAGER",
                _ => "NOROLE",
            };
            *counts.entry(key).or_default() += 1;
        }
        drop(host);
        json_to_lua_value(s, serde_json::json!(counts)).into_stack(s)
    })?;
    lua.register_function("GetRaidRosterInfo", |s| {
        let index = i32::from_stack(s, 1)?;
        if index < 1 {
            return Ok(0);
        }
        let host = sim(s)?;
        let unit = format!("raid{index}");
        let Some(u) = host.world.units.get(&unit).or_else(|| {
            if host.gameplay.group.raid && index == 1 {
                host.world.units.get("player")
            } else {
                None
            }
        }) else {
            return Ok(0);
        };
        let name = u.name.clone();
        let rank: u32 = if host.gameplay.group.leader.as_deref() == Some(unit.as_str()) {
            2
        } else if host.gameplay.group.assistants.contains(&unit)
            || host.gameplay.group.everyone_assistant
        {
            1
        } else {
            0
        };
        let subgroup = ((index - 1) / 5 + 1) as u32;
        let level = u.level;
        let file_name = u.class_file.clone();
        let class = file_name.clone();
        let zone = host.world.zone_name.clone();
        let status = host.gameplay.unit_status.get(&unit);
        let online = status.is_none_or(|st| st.connected);
        let is_dead = u.health <= 0;
        let combat_role = host
            .gameplay
            .group
            .roles
            .get(&unit)
            .cloned()
            .unwrap_or_else(|| "NONE".into());
        let role = if combat_role == "TANK" {
            "MAINTANK"
        } else {
            ""
        };
        let is_ml = host.gameplay.group.raid_loot_master == Some(index as u32);
        drop(host);
        name.into_stack(s)?;
        rank.into_stack(s)?;
        subgroup.into_stack(s)?;
        level.into_stack(s)?;
        class.into_stack(s)?;
        file_name.into_stack(s)?;
        zone.into_stack(s)?;
        online.into_stack(s)?;
        is_dead.into_stack(s)?;
        role.into_stack(s)?;
        is_ml.into_stack(s)?;
        combat_role.into_stack(s)?;
        Ok(12)
    })
}

fn reaction(s: &LuaState, from: i32, to: i32) -> LuaResult<Option<u8>> {
    let first = if from == 0 {
        "player".to_owned()
    } else {
        Option::<String>::from_stack(s, from)?.unwrap_or_default()
    };
    let second = Option::<String>::from_stack(s, to)?.unwrap_or_default();
    Ok(reaction_for(&*sim(s)?, &first, &second))
}
pub(super) fn reaction_for(h: &crate::SimState, first: &str, second: &str) -> Option<u8> {
    let a = super::unit_identity::unit(h, first)?;
    let b = super::unit_identity::unit(h, second)?;
    if a.guid == b.guid {
        return Some(5);
    }
    h.gameplay
        .group
        .reactions
        .get(&(a.guid.clone(), b.guid.clone()))
        .copied()
        .or_else(|| {
            let same_group =
                |token: &str| token == "player" || h.gameplay.group.roles.contains_key(token);
            (same_group(first) && same_group(second)).then_some(5)
        })
}
