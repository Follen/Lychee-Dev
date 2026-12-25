// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::c_api::source_family;
pub(crate) mod achievement;
pub(crate) mod battle_pets;
use crate::bridge::IntoStack;
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

/// Selected landing page and its minimap records from the current player.
#[derive(Default)]
pub struct GarrisonLandingPage {
    pub selected: Option<u32>,
    pub minimap_records: std::collections::BTreeMap<u8, bool>,
    pub covenant_condition_met: bool,
    pub covenant_id: u32,
}

fn landing_page_minimap_visible(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let n = f64::from_stack(s, 1)?;
    if !n.is_finite() {
        return Err(lychee_lua_vm::runtime_error(
            "expected a finite garrison type",
        ));
    }
    let id = n.trunc().rem_euclid(256.) as u8;
    let visible = {
        let host = sim(s)?;
        let page = &host.gameplay.garrison_landing_page;
        match page.minimap_records.get(&id) {
            Some(_) if id == 111 => page.covenant_condition_met && page.covenant_id != 0,
            Some(visible) => *visible,
            None => false,
        }
    };
    visible.into_stack(s)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    achievement::install(state)?;
    battle_pets::install(state)?;
    use lychee_lua_vm::LuaApiMut;
    state.register_function("IsWatchingHonorAsXP", sim_get!(gameplay.watching_honor))?;
    state.register_function(
        "CanHearthAndResurrectFromArea",
        sim_get!(gameplay.hearth_and_resurrect),
    )?;
    state.register_function("IsInActiveWorldPVP", sim_get!(gameplay.active_world_pvp))?;
    state.register_function("GetSpellConfirmationPromptsInfo", |s| {
        let rows = sim(s)?
            .gameplay
            .spell_confirmations
            .values()
            .cloned()
            .collect();
        json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
    })?;
    state.register_function("IsTestBuild", |s| {
        use lychee_core::ChannelId::*;
        let v = matches!(
            sim(s)?.profile.channel,
            Ptr | Ptr2 | Beta | ClassicPtr | ForeverPtr | ClassicEraPtr
        );
        v.into_stack(s)
    })?;
    state.register_function("IsPublicTestClient", |s| {
        use lychee_core::ChannelId::*;
        let v = matches!(
            sim(s)?.profile.channel,
            Ptr | Ptr2 | ClassicPtr | ForeverPtr | ClassicEraPtr
        );
        v.into_stack(s)
    })?;
    state.register_function("IsPublicBuild", |s| true.into_stack(s))?;
    state.register_function("IsBetaBuild", |s| {
        let v = sim(s)?.profile.channel == lychee_core::ChannelId::Beta;
        v.into_stack(s)
    })?;
    let channel = sim(state)?.profile.channel;
    if matches!(
        channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::ForeverPtr
    ) {
        state.register_function("GetGameFamily", |s| {
            let gf = sim(s)?
                .profile
                .source_family
                .load_context_family_game()
                .0
                .to_ascii_lowercase();
            gf.into_stack(s)
        })?;
        state.register_function("GetGameType", |s| {
            let gt = sim(s)?
                .profile
                .source_family
                .load_context_family_game()
                .1
                .to_ascii_lowercase();
            gt.into_stack(s)
        })?;
    }
    state.register_function("GetWebTicket", sim_get!(gameplay.web_ticket.clone()))?;
    state.register_function(
        "GetBackgroundLoadingStatus",
        sim_get!(gameplay.background_loading),
    )?;
    state.register_function("GetCorruption", sim_get!(gameplay.corruption))?;
    state.register_function(
        "IsTutorialFlagged",
        sim_get!(|h, id: u32| h.gameplay.tutorial_flags.contains(&id)),
    )?;
    state.register_function("IsXPUserDisabled", sim_get!(gameplay.xp_disabled))?;
    state.register_function("RequestGuildPartyState", |s| {
        sim_mut(s)?.gameplay.guild_party_requested = true;
        crate::lua_api::frame::event(s, "GUILD_PARTY_STATE_UPDATED", &[])?;
        Ok(0)
    })?;
    c_ns!(state, "C_SummonInfo", {
        "GetSummonConfirmTimeLeft" => sim_get!(|h| {
            h.gameplay
                .summon_deadline
                .map_or(0., |d| (d - h.clock.seconds()).max(0.))
        }),
    })?;
    c_ns!(state, "C_ChallengeMode", {
        "GetActiveChallengeMapID" => sim_get!(|host| {
            host.gameplay
                .active_challenge_map
                .filter(|_| host.challenge_active)
        }),
        "GetLeaverPenaltyWarningTimeLeft" => sim_get!(|h| {
            h.gameplay
                .challenge_penalty_deadline
                .map_or(0., |d| (d - h.clock.seconds()).max(0.))
        }),
    })?;
    c_ns!(state, "C_PlayerChoice", {
        "IsWaitingForPlayerChoiceResponse" => sim_get!(gameplay.waiting_player_choice),
    })?;
    state.register_function(
        "ResurrectGetOfferer",
        sim_get!(gameplay.resurrect_offerer.clone()),
    )?;
    state.register_function("GetActiveLootRollIDs", |s| {
        let h = sim(s)?;
        let ids = h
            .gameplay
            .loot_rolls
            .iter()
            .filter(|(_, end)| **end > h.clock.seconds())
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        drop(h);
        json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
    })?;
    state.register_function(
        "GetLootRollTimeLeft",
        sim_get!(
            |h, id: u32| h
                .gameplay
                .loot_rolls
                .get(&id)
                .map_or(0., |d| (d - h.clock.seconds()).max(0.) * 1000.)
        ),
    )?;
    c_ns!(state, "C_PlayerInfo", {
        "GetDisplayID" => sim_get!(|h| {
            h.gameplay
                .player_display_id
                .unwrap_or(h.gameplay.native_display_id)
        }),
        "GetAlternateFormInfo" => |s| {
            let form = sim(s)?.gameplay.alternate_form;
            (form.is_some(), form.unwrap_or_default()).into_stack(s)
        },
        "GetNativeDisplayID" => sim_get!(gameplay.native_display_id),
    })?;
    c_ns!(state, "C_EncounterTimeline", {
        "GetEventHighlightTime" => sim_get!(|h| {
            let ms = h
            .cvars
            .get(
                &h.world,
                &*h.data_provider,
                "encounterTimelineHighlightDuration",
            )
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(5000.);
            ms / 1000.
        }),
    })?;
    c_ns!(state, "C_Spell", {
        "GetSchoolString" => |s| {
            let mask = <u32 as crate::bridge::FromStack>::from_stack(s, 1)?;
            let h = sim(s)?;
            let v = h
                .gameplay
                .spell_school_names
                .get(&mask)
                .cloned()
                .or_else(|| {
                    let names = (0..7)
                        .filter(|i| mask & (1 << i) != 0)
                        .filter_map(|i| {
                            match h
                                .data_provider
                                .global_string(&format!("DAMAGE_SCHOOL{}", i + 1))
                            {
                                crate::DataLookup::Found { value, .. } => Some(value.to_string()),
                                _ => None,
                            }
                        })
                        .collect::<Vec<_>>();
                    (!names.is_empty()).then(|| names.join("/"))
                })
                .unwrap_or_default();
            drop(h);
            v.into_stack(s)
        },
    })?;
    state.register_function("GetNetStats", sim_get!(gameplay.net_stats))?;
    c_ns!(state, "C_UI", { "ShouldUIParentAvoidNotch" => sim_get!(gameplay.avoid_display_notch) })?;
    state.register_function(
        "GetFileStreamingStatus",
        sim_get!(gameplay.streaming_status),
    )?;
    state.register_function("GetActionBarToggles", |s| {
        let h = sim(s)?;
        let mask = h
            .cvars
            .get(&h.world, &*h.data_provider, "enableMultiActionBars")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or_default();
        drop(h);
        for i in 0..7 {
            (mask & (1 << i) != 0).into_stack(s)?;
        }
        Ok(7)
    })?;
    c_ns!(state, "C_PlayerInfo", { "IsPlayerNPERestricted" => sim_get!(gameplay.npe_restricted) })?;
    if source_family(state)?.is_mainline_family() {
        state.register_function("GetNegativeCorruptionEffectInfo",|s|{let rows=sim(s)?.gameplay.corruption_effects.iter().map(|(name,desc,minimum)|serde_json::json!({"name":name,"description":desc,"minCorruption":minimum})).collect();json_to_lua_value(s,serde_json::Value::Array(rows)).into_stack(s)})?;

        c_ns!(state, "C_CraftingOrders", {
            "GetPersonalOrdersInfo" => |s| {
                let orders=sim(s)?.gameplay.personal_orders.iter().map(|(p,(name,n))|serde_json::json!({"profession":p,"professionName":name,"numPersonalOrders":n})).collect();
                json_to_lua_value(s, serde_json::Value::Array(orders)).into_stack(s)
            },
        })?;
        c_ns!(state, "C_PlayerMentorship", {
            "GetMentorshipStatus" => sim_get!(gameplay.mentorship_status),
        })?;
    }
    {
        c_ns!(state, "C_MountJournal", {
            "GetNumMountsNeedingFanfare" => sim_get!(gameplay.companions.pending_fanfare.len() as u32),
        })?;
    }
    c_ns!(state, "C_PvP", {
        "GetActiveMatchState" => sim_get!(|h| u32::from(h.gameplay.arena.match_state)),
        "GetBattlefieldVehicles" => |s| {
            let id = <u32 as crate::bridge::FromStack>::from_stack(s, 1)?;
            let r = sim(s)?
                .gameplay
                .group_finder
                .vehicles
                .get(&id)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(r)).into_stack(s)
        },
        "IsActiveBattlefield" => sim_get!(gameplay.group_finder.battlefields.values().any(|b| b.status == "active")),
        "IsMatchConsideredArena" => sim_get!(gameplay.arena.considered_arena),
        "IsRatedArena" => sim_get!(gameplay.arena.considered_arena),
        "IsRatedBattleground" => |s| false.into_stack(s),
        "IsRatedSoloRBG" => |s| false.into_stack(s),
        "IsMatchActive" => sim_get!(|h| matches!(h.gameplay.arena.match_state, 1..=4)),
        "IsMatchComplete" => sim_get!(gameplay.arena.match_state == 5),
        "RequestCrowdControlSpell" => |s| {
            let token = <String as crate::bridge::FromStack>::from_stack(s, 1)?;
            let h = sim(s)?;
            let spell = h
                .world
                .units
                .get(&token)
                .and_then(|u| h.gameplay.arena.crowd_control.get(&u.guid))
                .map(|r| r.0);
            drop(h);
            if let Some(spell) = spell {
                let token = crate::lua_api::methods::create_string(s, &token);
                crate::lua_api::frame::event(
                    s,
                    "ARENA_CROWD_CONTROL_SPELL_UPDATE",
                    &[token, Val::Num(spell.into())],
                )?;
            }
            Ok(0)
        },
        "GetArenaCrowdControlInfo" => |s| {
            let unit = <String as crate::bridge::FromStack>::from_stack(s, 1)?;
            let h = sim(s)?;
            let &(spell, start, duration) = some_or_return!(h.world.units.get(&unit).and_then(|u| h.gameplay.arena.crowd_control.get(&u.guid)), Ok(0));
            let active = start + duration > h.clock.seconds();
            drop(h);
            (
                spell,
                if active { 1000. * start } else { 0. },
                if active { 1000. * duration } else { 0. },
            )
                .into_stack(s)
        },
    })?;
    c_ns!(state, "C_Commentator", {
        "IsSpectating" => sim_get!(gameplay.spectator_mode != 0),
        "GetMode" => sim_get!(gameplay.spectator_mode),
        "GetPlayerOverrideName" => sim_get!(|h, name: String| {
            h.gameplay.spectator_names.get(&name).cloned()
        }),
    })?;
    if source_family(state)? == crate::SourceFamily::Forever {
        state.register_function("SetPreferredGamepadInteractTarget", |s| {
            let v = <Option<String> as crate::bridge::FromStack>::from_stack(s, 1)?;
            sim_mut(s)?.gameplay.gamepad_interact_target = v;
            Ok(0)
        })?;
        c_ns!(state, "C_PetInfo", {
            "IsPetOrderMoveToPending" => sim_get!(gameplay.pet_move_pending),
        })?;
        c_ns!(state, "C_GamepadUI", {
            "GetFirstGamepadActionStorageSlotIndex" => sim_get!(gameplay.gamepad_player_slot.unwrap_or(4096)),
            "GetFirstGamepadActionBarStorageSlotIndexForActiveStance" => sim_get!(|h| {
                let g = &h.gameplay;
                g
                .gamepad_stances
                .get(&g.action_bar.pages.bonus_bar_index)
                .copied()
                .filter(|_| g.action_bar.pages.has_bonus_action_bar)
            }),
            "IsValidGamepadActionStorageSlotIndex" => |s| {
                let i = <u32 as crate::bridge::FromStack>::from_stack(s, 1)?;
                let first = sim(s)?.gameplay.gamepad_player_slot.unwrap_or(4096);
                i.checked_sub(first).is_some_and(|n| n < 84).into_stack(s)
            },
            "IsValidGamepadPossessBarStorageSlotIndex" => |s| {
                let i = <u32 as crate::bridge::FromStack>::from_stack(s, 1)?;
                let first = sim(s)?.gameplay.gamepad_pet_slot.unwrap_or(1);
                i.checked_sub(first).is_some_and(|n| n < 8).into_stack(s)
            },
            "GetFirstGamepadPetActionStorageSlotIndex" => sim_get!(gameplay.gamepad_pet_slot.unwrap_or(1)),
        })?;
    }
    c_ns!(state, "C_Spell", {
        "GetTargetSpellID" => sim_get!(gameplay.target_spell_id),
        "TargetSpellChecksItemCondition" => sim_get!(gameplay.targeting_item_condition),
    })?;
    c_ns!(state, "C_PartyInfo", {
        "GetLootMethod" => |s| {
            let h = sim(s)?;
            let group = &h.gameplay.group;
            let method = group.loot_method.unwrap_or(match h.profile.source_family {
                crate::SourceFamily::Forever => 3,
                crate::SourceFamily::WrathTitan => 0,
                _ => 5,
            });
            let result = (method, group.party_loot_master, group.raid_loot_master);
            drop(h);
            result.into_stack(s)
        },
    })?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_MawBuffs", { "HasAnyMawBuffs" => sim_get!(|h| !h.gameplay.maw_buffs.is_empty()) })?;
        c_ns!(state, "C_PlayerInfo", {
            "IsPlayerNPERestricted" => sim_get!(gameplay.account.new_player_restricted),
            "IsTutorialsTabAvailable" => sim_get!(gameplay.account.tutorials_tab),
        })?;
    }
    c_ns!(state, "C_PetBattles", {
        "GetNumPets" => sim_get!(|h, owner: u32| {
            h.gameplay
                .battle_pet_counts
                .get(&owner)
                .copied()
                .unwrap_or_default()
        }),
        "CanPetSwapIn" => sim_get!(|h, slot: u32| h.gameplay.battle_pet_swap_slots.contains(&slot)),
        "CanActivePetSwapOut" => sim_get!(gameplay.battle_pet_can_swap_out),
        "IsTrapAvailable" => |s| {
            let v = sim(s)?.gameplay.battle_pet_trap;
            (v.0, v.1).into_stack(s)
        },
        "IsSkipAvailable" => sim_get!(gameplay.pet_battle_can_skip),
        "GetBattleState" => sim_get!(gameplay.pet_battle_state),
        "GetSelectedAction" => |s| {
            let action = sim(s)?.gameplay.pet_battle_action;
            (action.map(|a| a.0), action.and_then(|a| a.1)).into_stack(s)
        },
    })?;
    c_ns!(state, "C_ExternalEventURL", {
        "CanShow" => sim_get!(gameplay.external_event.can_show),
        "HasURL" => sim_get!(|sim| {
            let p = &sim.gameplay.external_event;
            if sim.profile.source_family == crate::SourceFamily::Mainline {
                p.url.as_ref().is_some_and(|u| !u.is_empty())
            } else {
                p.url.is_some()
            }
        }),
        "IsNew" => |s| {
            let sim = sim(s)?;
            let event = &sim.gameplay.external_event;
            let v = if sim.profile.source_family == crate::SourceFamily::Mainline {
                event.url.as_deref().unwrap_or_default()
                    != event.last_launched.as_deref().unwrap_or_default()
            } else {
                event.is_new
            };
            drop(sim);
            v.into_stack(s)
        },
        "LaunchURL" => launch_event_url,
    })?;
    c_ns!(state, "C_TradeSkillUI", { "GetProfessionSkillLineID" => profession_skill_line })?;
    c_ns!(state, "C_PvP", {
        "GetZonePVPInfo" => zone_pvp,
        "IsInBrawl" => sim_get!(gameplay.instance.as_ref().is_some_and(|i| i.brawl)),
    })?;
    let family = source_family(state)?;
    if family.is_mainline_family() {
        c_ns!(state, "C_PvP", {
            "GetHonorRewardInfo" => |s| {
                use crate::bridge::FromStack;
                let level = u32::from_stack(s, 1)?;
                let reward = sim(s)?
                    .gameplay
                    .honor
                    .rewards
                    .range(..=level)
                    .next_back()
                    .map(|(_, row)| row.clone());
                reward
                    .map_or(Val::Nil, |r| json_to_lua_value(s, serde_json::json!(r)))
                    .into_stack(s)
            },
        })?;
    }
    if !family.is_mainline_family() {
        c_ns!(state, "C_LootHistory", {
            "GetNumItems" => |s| {
                let count = sim(s)?.gameplay.loot_history.len();
                (count as f64).into_stack(s)
            },
            "GetItem" => loot_roll,
            "GetPlayerInfo" => loot_player,
        })?;
    }
    if family.is_mainline_family() {
        c_ns!(state, "C_PlayerInfo", {
            "ShouldDisplaySurname" => sim_get!(gameplay.display_surname),
        })?;

        c_ns!(state, "C_EventScheduler", {
            "CanShowEvents" => sim_get!(|h| !h.gameplay.event_display_suppressed
            && h.gameplay
                .event_schedule
                .as_ref()
                .is_some_and(|v| !v.ongoing.is_empty() || !v.scheduled.is_empty())),
            "HasSavedReminders" => sim_get!(|h| !h.gameplay.event_reminders.is_empty()),
            "SetReminder" => sim_set!(|h, key: String| h.gameplay.event_reminders.insert(key)),
            "ClearReminder" => sim_set!(|h, key: String| h.gameplay.event_reminders.remove(&key)),
            "GetEventUiMapID" => sim_get!(|h, id: i32| {
                h.gameplay.area_pois.get(&id).and_then(|p| p.ui_map_id)
            }),
            "GetEventZoneName" => sim_get!(|h, id: i32| {
                h.gameplay.area_pois.get(&id).map(|p| p.name.clone())
            }),
            "GetActiveContinentName" => sim_get!(gameplay.event_continent.clone()),
            "RequestEvents" => request_events,
            "HasData" => sim_get!(gameplay.event_schedule.is_some()),
            "GetOngoingEvents" => get_ongoing_events,
            "GetScheduledEvents" => get_scheduled_events,
        })?;
        c_ns!(state, "C_Garrison", {
            "IsOnGarrisonMap" => sim_get!(|s| {
                s.unit_maps
                    .get("player")
                    .is_some_and(|id| s.gameplay.garrison_maps.contains(id))
            }),
            "GetLandingPageGarrisonType" => sim_get!(gameplay.garrison_landing_page.selected.unwrap_or(0)),
            "IsLandingPageMinimapButtonVisible" => landing_page_minimap_visible,
        })?;
    }
    c_ns!(state, "C_LFGList", {
        "GetPremadeGroupFinderStyle" => sim_get!(|s| {
            let style = s
            .gameplay
            .premade_group_finder_style
            .unwrap_or(match s.profile.source_family {
                crate::SourceFamily::Mainline | crate::SourceFamily::Mists => 1,
                _ => 2,
            });
            Val::Num(style.into())
        }),
        "GetAvailableRoles" => |s| {
            crate::lua_api::globals::character::available_roles(s, "player")
        },
    })?;
    c_ns!(state, "C_LFGInfo", {
        "IsInLFGFollowerDungeon" => sim_get!(gameplay.instance_difficulty == Some(208)),
    })?;
    c_ns!(state, "C_PetBattles", { "IsInBattle" => sim_get!(|s| s.pet_battle) })?;
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        c_ns!(state, "C_MythicPlus", {
            "GetOwnedKeystoneLevel" => sim_get!(gameplay.keystone.map_or(Val::Nil, |v| Val::Num(v.1.into()))),
            "GetOwnedKeystoneChallengeMapID" => sim_get!(gameplay.keystone.map_or(Val::Nil, |v| Val::Num(v.0.into()))),
        })?;
        c_ns!(state, "C_PetBattles", {
            "GetAllEffectNames" => effect_names,
            "GetAllStates" => pet_states,
            "IsPlayerNPC" => sim_get!(gameplay.pet_battle_opponent_is_npc),
            "ShouldShowPetSelect" => sim_get!(|state| {
                state.gameplay.pet_battle_selection_phase
                    && state.gameplay.pet_battle_local_should_select
            }),
        })?;
        c_ns!(state, "C_ChallengeMode", { "IsChallengeModeActive" => sim_get!(|s| s.challenge_active) })?;
    }
    Ok(())
}
fn request_events(state: &mut LuaState) -> LuaResult<u32> {
    let has_schedule = {
        let mut h = sim_mut(state)?;
        h.gameplay.schedule_requested = true;
        h.gameplay.event_schedule.is_some()
    };
    if has_schedule {
        crate::lua_api::frame::event(state, "EVENT_SCHEDULER_UPDATE", &[])?;
    }
    Ok(0)
}

fn get_ongoing_events(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s
        .gameplay
        .event_schedule
        .as_ref()
        .map(|v| v.ongoing.clone())
        .unwrap_or_default();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
}

fn get_scheduled_events(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s
        .gameplay
        .event_schedule
        .as_ref()
        .map(|v| v.scheduled.clone())
        .unwrap_or_default();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
}

fn profession_skill_line(state: &mut LuaState) -> LuaResult<u32> {
    let value = crate::bridge::stack_val(state, 1);
    if value.is_nil() {
        return Ok(0);
    }
    let enums = state.get_global_val("Enum");
    let professions = crate::lua_api::methods::table_get(state, enums, "Profession");
    for (key, id) in [
        ("FirstAid", 129),
        ("Blacksmithing", 164),
        ("Leatherworking", 165),
        ("Alchemy", 171),
        ("Herbalism", 182),
        ("Mining", 186),
        ("Engineering", 202),
        ("Enchanting", 333),
        ("Jewelcrafting", 755),
        ("Inscription", 773),
        ("Archaeology", 794),
        ("Fishing", 356),
        ("Cooking", 185),
        ("Tailoring", 197),
        ("Skinning", 393),
    ] {
        if crate::lua_api::methods::table_get(state, professions, key) == value {
            return id.into_stack(state);
        }
    }
    Ok(0)
}
use lychee_lua_vm::LuaApiMut;

fn zone_pvp(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let zone = &s.gameplay.zone_pvp;
    let info = (zone.territory.clone(), zone.sub_zone, zone.faction.clone());
    drop(s);
    info.into_stack(state)
}

fn effect_names(state: &mut LuaState) -> LuaResult<u32> {
    let names = sim(state)?.gameplay.pet_battle_effect_names.clone();
    let count = names.len();
    for name in names {
        let text = crate::lua_api::methods::create_string(state, &name);
        state.push(text);
    }
    Ok(count as u32)
}
fn loot_roll(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let index = u32::from_stack(state, 1)?.checked_sub(1);
    let row = index.and_then(|i| {
        sim(state)
            .ok()?
            .gameplay
            .loot_history
            .get(i as usize)
            .cloned()
    });
    let Some(row) = row else { return Ok(0) };
    row.roll_id.into_stack(state)?;
    row.item_link.into_stack(state)?;
    (row.players.len() as f64).into_stack(state)?;
    row.completed.into_stack(state)?;
    row.winner.map(|w| (w + 1) as f64).into_stack(state)?;
    Ok(5)
}
fn loot_player(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let item = u32::from_stack(state, 1)?.checked_sub(1);
    let player = u32::from_stack(state, 2)?.checked_sub(1);
    let s = sim(state)?;
    let row = item
        .and_then(|i| s.gameplay.loot_history.get(i as usize))
        .and_then(|r| player.and_then(|p| r.players.get(p as usize)))
        .cloned();
    drop(s);
    let Some(row) = row else { return Ok(0) };
    row.name.into_stack(state)?;
    row.class.into_stack(state)?;
    row.roll_type.into_stack(state)?;
    row.roll.into_stack(state)?;
    row.is_winner.into_stack(state)?;
    Ok(5)
}

fn pet_states(state: &mut LuaState) -> LuaResult<u32> {
    let target = crate::bridge::stack_val(state, 1);
    if let Val::Table(_) = target {
        let states = sim(state)?.gameplay.pet_battle_parser_states.clone();
        for (name, id) in states {
            crate::lua_api::methods::table_set(
                state,
                target,
                &format!("STATE_{name}"),
                Val::Num(f64::from(id)),
            );
        }
    }
    Ok(0)
}

fn launch_event_url(s: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(s)?;
    let modern = sim.profile.source_family == crate::SourceFamily::Mainline;
    let event = &mut sim.gameplay.external_event;
    let fail = modern && event.url.as_deref().is_none_or(str::is_empty);
    if event.url.is_some() && !fail {
        event.last_launched.clone_from(&event.url);
    }
    drop(sim);
    if fail {
        crate::lua_api::frame::event(s, "EXTERNAL_EVENT_LAUNCH_URL_FAILED", &[])?;
    }
    Ok(0)
}
