use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::create_table;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone)]
pub struct GameplaySystemsState {
    pub mounts: BTreeMap<u32, MountRecord>,
    pub active_mount_id: Option<u32>,
    pub mount_search: String,
    pub mount_collected_filters: BTreeMap<u32, bool>,
    pub mount_source_filters: BTreeMap<u32, bool>,
    pub mount_type_filters: BTreeMap<u32, bool>,
    pub favorite_transmog_appearances: BTreeSet<u32>,
    pub transmog_search: String,
    pub transmog_show_missing_tooltip: bool,
    pub war_mode_desired: bool,
    pub war_mode_active: bool,
    pub pvp_desired: bool,
    pub pvp_brawl_active: bool,
    pub honor_level: u32,
    pub honor_xp: u32,
    pub honor_max: u32,
    pub lfg_search_results: Vec<u32>,
    pub lfg_active_entry: Option<serde_json::Value>,
    pub lfg_applications: BTreeMap<u32, String>,
    pub mplus_current_affixes: Vec<u32>,
    pub mplus_season_id: u32,
    pub mplus_run_history: Vec<serde_json::Value>,
    pub gossip_open: bool,
    pub gossip_options: Vec<serde_json::Value>,
    pub minimap_tracking: BTreeMap<u32, bool>,
    pub encounter_timeline_events: Vec<serde_json::Value>,
    pub encounter_timeline_paused: bool,
}

#[derive(Clone, Default)]
pub struct MountRecord {
    pub mount_id: u32,
    pub name: String,
    pub spell_id: u32,
    pub icon: u32,
    pub is_collected: bool,
    pub is_favorite: bool,
    pub is_usable: bool,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let family = sim(state)?.profile.source_family;
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;

    install_mount_journal(state, is_modern)?;
    install_transmog_collection(state, is_modern)?;
    install_pvp(state, is_modern)?;
    install_lfg_and_mplus(state, is_modern)?;
    install_guild_calendar_gossip_minimap(state, is_modern)?;
    Ok(())
}

fn install_mount_journal(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    if !is_modern {
        return Ok(());
    }
    c_ns!(state, "C_MountJournal", {
        "GetNumMounts" => |s| {
            let n = sim(s)?.gameplay.systems.mounts.len() as u32;
            n.into_stack(s)
        },
        "GetNumDisplayedMounts" => |s| {
            let n = sim(s)?.gameplay.systems.mounts.len() as u32;
            n.into_stack(s)
        },
        "GetMountIDs" => |s| {
            let ids: Vec<u32> = sim(s)?.gameplay.systems.mounts.keys().copied().collect();
            json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
        },
        "GetMountInfoByID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let rec = {
                let h = sim(s)?;
                let active = h.gameplay.systems.active_mount_id == Some(id);
                h.gameplay.systems.mounts.get(&id).cloned().map(|m| (m, active))
            };
            let Some((m, active)) = rec else {
                return Ok(0);
            };
            let name = crate::lua_api::methods::create_string(s, &m.name);
            lua_values!(
                s,
                name,
                m.spell_id,
                m.icon,
                active,
                m.is_usable,
                0_u32,
                m.is_favorite,
                false,
                Val::Nil,
                false,
                m.is_collected,
                m.mount_id
            )
        },
        "GetDisplayedMountInfo" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let rec = idx.checked_sub(1).and_then(|i| {
                let h = sim(s).ok()?;
                let m = h.gameplay.systems.mounts.values().nth(i)?.clone();
                let active = h.gameplay.systems.active_mount_id == Some(m.mount_id);
                Some((m, active))
            });
            let Some((m, active)) = rec else {
                return Ok(0);
            };
            let name = crate::lua_api::methods::create_string(s, &m.name);
            lua_values!(
                s,
                name,
                m.spell_id,
                m.icon,
                active,
                m.is_usable,
                0_u32,
                m.is_favorite,
                false,
                Val::Nil,
                false,
                m.is_collected,
                m.mount_id
            )
        },
        "SummonByID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            if sim(s)?.world.in_combat {
                return Ok(0);
            }
            {
                let mut h = sim_mut(s)?;
                let chosen = if id == 0 {
                    h.gameplay.systems.mounts.keys().next().copied()
                } else {
                    Some(id)
                };
                h.gameplay.systems.active_mount_id = chosen;
                h.gameplay.movement.mounted = chosen.is_some();
            }
            crate::lua_api::frame::event(s, "MOUNT_JOURNAL_USABILITY_CHANGED", &[])?;
            Ok(0)
        },
        "Dismiss" => |s| {
            {
                let mut h = sim_mut(s)?;
                h.gameplay.systems.active_mount_id = None;
                h.gameplay.movement.mounted = false;
            }
            crate::lua_api::frame::event(s, "MOUNT_JOURNAL_USABILITY_CHANGED", &[])?;
            Ok(0)
        },
        "SetIsFavorite" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let fav = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            if let Some(i) = idx.checked_sub(1) {
                let mut h = sim_mut(s)?;
                if let Some(m) = h.gameplay.systems.mounts.values_mut().nth(i) {
                    m.is_favorite = fav;
                }
                drop(h);
                crate::lua_api::frame::event(s, "MOUNT_JOURNAL_SEARCH_UPDATED", &[])?;
            }
            Ok(0)
        },
        "GetIsFavorite" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let (fav, can) = idx
                .checked_sub(1)
                .and_then(|i| {
                    sim(s)
                        .ok()?
                        .gameplay
                        .systems
                        .mounts
                        .values()
                        .nth(i)
                        .map(|m| (m.is_favorite, m.is_collected))
                })
                .unwrap_or((false, false));
            (fav, can).into_stack(s)
        },
        "SetSearch" => |s| {
            let q = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            sim_mut(s)?.gameplay.systems.mount_search = q;
            crate::lua_api::frame::event(s, "MOUNT_JOURNAL_SEARCH_UPDATED", &[])?;
            Ok(0)
        },
        "SetCollectedFilterSetting" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let checked = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            sim_mut(s)?
                .gameplay
                .systems
                .mount_collected_filters
                .insert(idx, checked);
            Ok(0)
        },
        "GetCollectedFilterSetting" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let v = sim(s)?
                .gameplay
                .systems
                .mount_collected_filters
                .get(&idx)
                .copied()
                .unwrap_or(true);
            v.into_stack(s)
        },
        "SetSourceFilter" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let checked = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            sim_mut(s)?
                .gameplay
                .systems
                .mount_source_filters
                .insert(idx, checked);
            Ok(0)
        },
        "IsSourceChecked" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let v = sim(s)?
                .gameplay
                .systems
                .mount_source_filters
                .get(&idx)
                .copied()
                .unwrap_or(true);
            v.into_stack(s)
        },
        "SetTypeFilter" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let checked = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            sim_mut(s)?
                .gameplay
                .systems
                .mount_type_filters
                .insert(idx, checked);
            Ok(0)
        },
        "IsTypeChecked" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let v = sim(s)?
                .gameplay
                .systems
                .mount_type_filters
                .get(&idx)
                .copied()
                .unwrap_or(true);
            v.into_stack(s)
        },
        "SetDefaultFilters" => |s| {
            let mut h = sim_mut(s)?;
            h.gameplay.systems.mount_collected_filters.clear();
            h.gameplay.systems.mount_source_filters.clear();
            h.gameplay.systems.mount_type_filters.clear();
            h.gameplay.systems.mount_search.clear();
            Ok(0)
        },
        "IsUsingDefaultFilters" => |s| {
            let h = sim(s)?;
            let def = h.gameplay.systems.mount_collected_filters.is_empty()
                && h.gameplay.systems.mount_source_filters.is_empty()
                && h.gameplay.systems.mount_type_filters.is_empty()
                && h.gameplay.systems.mount_search.is_empty();
            drop(h);
            def.into_stack(s)
        },
    })?;
    Ok(())
}

fn install_transmog_collection(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    if !is_modern {
        return Ok(());
    }
    c_ns!(state, "C_TransmogCollection", {
        "SetIsAppearanceFavorite" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let fav = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            if id > 0 {
                let mut h = sim_mut(s)?;
                if fav {
                    h.gameplay.systems.favorite_transmog_appearances.insert(id);
                } else {
                    h.gameplay.systems.favorite_transmog_appearances.remove(&id);
                }
                drop(h);
                crate::lua_api::frame::event(s, "TRANSMOG_COLLECTION_UPDATED", &[])?;
            }
            Ok(0)
        },
        "GetIsAppearanceFavorite" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let fav = sim(s)?
                .gameplay
                .systems
                .favorite_transmog_appearances
                .contains(&id);
            fav.into_stack(s)
        },
        "SetSearch" => |s| {
            let _ty = Option::<u32>::from_stack(s, 1)?;
            let text = Option::<String>::from_stack(s, 2)?.unwrap_or_default();
            sim_mut(s)?.gameplay.systems.transmog_search = text;
            crate::lua_api::frame::event(s, "TRANSMOG_SEARCH_UPDATED", &[])?;
            true.into_stack(s)
        },
        "ClearSearch" => |s| {
            sim_mut(s)?.gameplay.systems.transmog_search.clear();
            true.into_stack(s)
        },
        "SetShowMissingSourceInItemTooltips" => |s| {
            let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
            sim_mut(s)?.gameplay.systems.transmog_show_missing_tooltip = v;
            Ok(0)
        },
        "GetShowMissingSourceInItemTooltips" => |s| {
            let v = sim(s)?.gameplay.systems.transmog_show_missing_tooltip;
            v.into_stack(s)
        },
    })?;
    Ok(())
}

fn install_pvp(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_PvP", {
        "IsWarModeDesired" => |s| {
            let v = sim(s)?.gameplay.systems.war_mode_desired;
            v.into_stack(s)
        },
        "IsWarModeActive" => |s| {
            let v = sim(s)?.gameplay.systems.war_mode_active;
            v.into_stack(s)
        },
        "CanToggleWarMode" => |s| {
            let can = !sim(s)?.world.in_combat;
            can.into_stack(s)
        },
        "ToggleWarMode" => |s| {
            if !sim(s)?.world.in_combat {
                let mut h = sim_mut(s)?;
                h.gameplay.systems.war_mode_desired = !h.gameplay.systems.war_mode_desired;
                h.gameplay.systems.war_mode_active = h.gameplay.systems.war_mode_desired;
                drop(h);
                let unit = crate::lua_api::methods::create_string(s, "player");
                crate::lua_api::frame::event(s, "PLAYER_FLAGS_CHANGED", &[unit])?;
            }
            Ok(0)
        },
        "IsPVPMap" => |s| {
            let v = sim(s)?.gameplay.arena.considered_arena;
            v.into_stack(s)
        },
        "IsArena" => |s| {
            let v = sim(s)?.gameplay.arena.considered_arena;
            v.into_stack(s)
        },
        "GetActiveMatchState" => |s| {
            let st = u32::from(sim(s)?.gameplay.arena.match_state);
            st.into_stack(s)
        },
        "RequestCrowdControlSpell" => |s| {
            let unit = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let u = crate::lua_api::methods::create_string(s, &unit);
            crate::lua_api::frame::event(s, "ARENA_CROWD_CONTROL_SPELL_UPDATE", &[u, Val::Num(0.0)])?;
            Ok(0)
        },
    })?;
    if is_modern {
        c_ns!(state, "C_PvP", {
            "GetHonorLevel" => |s| {
                let v = sim(s)?.gameplay.systems.honor_level;
                v.into_stack(s)
            },
            "GetWarModeRewardBonus" => |s| 10_u32.into_stack(s),
            "GetWarModeRewardBonusDefault" => |s| 10_u32.into_stack(s),
            "IsInBrawl" => |s| {
                let v = sim(s)?.gameplay.systems.pvp_brawl_active;
                v.into_stack(s)
            },
        })?;
    }
    Ok(())
}

fn install_lfg_and_mplus(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_LFGList", {
        "Search" => |s| {
            if sim(s)?.world.in_combat {
                return Ok(0);
            }
            let _cat = Option::<u32>::from_stack(s, 1)?;
            crate::lua_api::frame::event(s, "LFG_LIST_SEARCH_RESULTS_RECEIVED", &[])?;
            Ok(0)
        },
        "ClearSearchResults" => |s| {
            sim_mut(s)?.gameplay.group_finder.search_results.clear();
            Ok(0)
        },
        "GetSearchResults" => |s| {
            let ids = sim(s)?.gameplay.group_finder.search_results.clone();
            let count = ids.len() as u32;
            let tbl = json_to_lua_value(s, serde_json::json!(ids));
            (count, tbl).into_stack(s)
        },
        "HasActiveEntryInfo" => |s| {
            let has = sim(s)?.gameplay.group_finder.active_listing.is_some();
            has.into_stack(s)
        },
        "RemoveListing" => |s| {
            if sim_mut(s)?.gameplay.group_finder.active_listing.take().is_some() {
                crate::lua_api::frame::event(s, "LFG_LIST_ACTIVE_ENTRY_UPDATE", &[])?;
            }
            Ok(0)
        },
        "ApplyToGroup" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            if id > 0 {
                sim_mut(s)?
                    .gameplay
                    .group_finder
                    .applications
                    .insert(id, true);
                let status = crate::lua_api::methods::create_string(s, "applied");
                crate::lua_api::frame::event(
                    s,
                    "LFG_LIST_APPLICATION_STATUS_UPDATED",
                    &[Val::Num(f64::from(id)), status],
                )?;
            }
            Ok(0)
        },
        "CancelApplication" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            if sim_mut(s)?
                .gameplay
                .group_finder
                .applications
                .remove(&id)
                .is_some()
            {
                let status = crate::lua_api::methods::create_string(s, "cancelled");
                crate::lua_api::frame::event(
                    s,
                    "LFG_LIST_APPLICATION_STATUS_UPDATED",
                    &[Val::Num(f64::from(id)), status],
                )?;
            }
            Ok(0)
        },
    })?;

    if is_modern {
        c_ns!(state, "C_ChallengeMode", {
            "IsChallengeModeActive" => |s| {
                let v = sim(s)?.challenge_active;
                v.into_stack(s)
            },
            "GetActiveKeystoneInfo" => |s| {
                let ks = sim(s)?.gameplay.keystone;
                let (lvl, affixes) = match ks {
                    Some((_map, level)) => (level, sim(s)?.gameplay.systems.mplus_current_affixes.clone()),
                    None => (0, vec![]),
                };
                let tbl = json_to_lua_value(s, serde_json::json!(affixes));
                (lvl, tbl, false).into_stack(s)
            },
            "GetActiveChallengeMapID" => |s| {
                let id = sim(s)?.gameplay.keystone.map(|(m, _)| m);
                id.into_stack(s)
            },
            "RequestLeaders" => |s| {
                let map_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                crate::lua_api::frame::event(
                    s,
                    "CHALLENGE_MODE_LEADERS_UPDATE",
                    &[Val::Num(f64::from(map_id))],
                )?;
                Ok(0)
            },
        })?;
        c_ns!(state, "C_MythicPlus", {
            "RequestMapInfo" => |s| {
                crate::lua_api::frame::event(s, "MYTHIC_PLUS_CURRENT_AFFIX_UPDATE", &[])?;
                Ok(0)
            },
            "RequestCurrentAffixes" => |s| {
                crate::lua_api::frame::event(s, "MYTHIC_PLUS_CURRENT_AFFIX_UPDATE", &[])?;
                Ok(0)
            },
            "GetCurrentAffixes" => |s| {
                let rows: Vec<serde_json::Value> = sim(s)?
                    .gameplay
                    .systems
                    .mplus_current_affixes
                    .iter()
                    .map(|&id| serde_json::json!({ "id": id, "seasonID": 0 }))
                    .collect();
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            },
            "GetCurrentSeason" => |s| {
                let v = sim(s)?.gameplay.systems.mplus_season_id;
                v.into_stack(s)
            },
            "GetRunHistory" => |s| {
                let rows = sim(s)?.gameplay.systems.mplus_run_history.clone();
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            },
            "GetOwnedKeystoneChallengeMapID" => |s| {
                let id = sim(s)?.gameplay.keystone.map(|(m, _)| m);
                id.into_stack(s)
            },
        })?;
    }
    Ok(())
}

fn install_guild_calendar_gossip_minimap(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_GuildInfo", {
        "GuildRoster" => |s| {
            crate::lua_api::frame::event(s, "GUILD_ROSTER_UPDATE", &[])?;
            Ok(0)
        },
        "CanEditOfficerNote" => |s| {
            let v = sim(s)?.gameplay.guild.name.is_some();
            v.into_stack(s)
        },
        "CanSpeakInGuildChat" => |s| {
            let v = sim(s)?.gameplay.guild.name.is_some();
            v.into_stack(s)
        },
        "GetGuildRankOrder" => |s| 1_u32.into_stack(s),
    })?;

    c_ns!(state, "C_GossipInfo", {
        "GetOptions" => |s| {
            let rows = sim(s)?.gameplay.systems.gossip_options.clone();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "SelectOption" => |s| {
            let _id = Option::<u32>::from_stack(s, 1)?;
            let mut h = sim_mut(s)?;
            h.gameplay.systems.gossip_open = false;
            drop(h);
            crate::lua_api::frame::event(s, "GOSSIP_CLOSED", &[])?;
            Ok(0)
        },
        "CloseGossip" => |s| {
            let was = {
                let mut h = sim_mut(s)?;
                let w = h.gameplay.systems.gossip_open;
                h.gameplay.systems.gossip_open = false;
                w
            };
            if was {
                crate::lua_api::frame::event(s, "GOSSIP_CLOSED", &[])?;
            }
            Ok(0)
        },
    })?;

    c_ns!(state, "C_Minimap", {
        "ClearAllTracking" => |s| {
            sim_mut(s)?.gameplay.systems.minimap_tracking.clear();
            crate::lua_api::frame::event(s, "MINIMAP_UPDATE_TRACKING", &[])?;
            Ok(0)
        },
    })?;

    if is_modern {
        c_ns!(state, "C_Calendar", {
            "CloseEvent" => |_| Ok(0),
            "GetNumPendingInvites" => |s| 0_u32.into_stack(s),
        })?;
        c_ns!(state, "C_EncounterTimeline", {
            "GetEventList" => |s| {
                let rows = sim(s)?.gameplay.systems.encounter_timeline_events.clone();
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            },
            "HasAnyEvents" => |s| {
                let has = !sim(s)?.gameplay.systems.encounter_timeline_events.is_empty();
                has.into_stack(s)
            },
            "IsPaused" => |s| {
                let p = sim(s)?.gameplay.systems.encounter_timeline_paused;
                p.into_stack(s)
            },
            "CancelAllScriptEvents" => |s| {
                sim_mut(s)?.gameplay.systems.encounter_timeline_events.clear();
                Ok(0)
            },
            "GetTrackList" => |s| create_table(s).into_stack(s),
        })?;
    }
    Ok(())
}
