use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (ch, family) = {
        let h = sim(state)?;
        (h.profile.channel, h.profile.source_family)
    };
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );

    c_ns!(state, "C_PartyInfo", {
        "IsPartyWalkIn" => |s| {
            let v = sim(s)?.gameplay.group.walk_in;
            v.into_stack(s)
        },
        "ChallengeModeRestrictionsActive" => |s| {
            let v = sim(s)?.challenge_active;
            v.into_stack(s)
        },
        "ConfirmLeaveParty" => leave_party,
        "DoCountdown" => |s| {
            let secs = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0);
            if secs < 0.0 || !secs.is_finite() || sim(s)?.world.in_combat {
                return false.into_stack(s);
            }
            crate::lua_api::frame::event(
                s,
                "START_TIMER",
                &[Val::Num(0.0), Val::Num(secs), Val::Num(secs)],
            )?;
            true.into_stack(s)
        },
        "GetActiveCategories" => |s| {
            let in_group = {
                let h = sim(s)?;
                group_member_count(&h) > 1
            };
            let cats: Vec<u32> = if in_group { vec![1] } else { vec![] };
            json_to_lua_value(s, serde_json::json!(cats)).into_stack(s)
        },
        "GetAvailableLootMethods" => |s| {
            json_to_lua_value(s, serde_json::json!([0, 1, 2, 3, 4])).into_stack(s)
        },
        "GetInviteConfirmationInvalidQueues" => |s| {
            crate::lua_api::methods::create_table(s).into_stack(s)
        },
        "GetMinLevel" => |s| {
            let min = {
                let h = sim(s)?;
                h.world
                    .units
                    .iter()
                    .filter(|(k, _)| is_group_unit(k))
                    .map(|(_, u)| u.level.max(1) as u32)
                    .min()
                    .unwrap_or(1)
            };
            min.into_stack(s)
        },
        "InviteUnit" => invite_unit,
        "IsPartyFull" => |s| {
            let full = {
                let h = sim(s)?;
                let cap = if h.gameplay.group.raid { 40 } else { 5 };
                group_member_count(&h) >= cap
            };
            full.into_stack(s)
        },
        "SetLootMethod" => |s| {
            let method = Option::<u32>::from_stack(s, 1)?;
            if sim(s)?.world.in_combat {
                return false.into_stack(s);
            }
            let Some(m) = method else {
                return false.into_stack(s);
            };
            sim_mut(s)?.gameplay.group.loot_method = Some(m);
            crate::lua_api::frame::event(s, "PARTY_LOOT_METHOD_CHANGED", &[])?;
            true.into_stack(s)
        },
    })?;

    if ch != ChannelId::Beta {
        c_ns!(state, "C_PartyInfo", {
            "DoReadyCheck" => |s| {
                if sim(s)?.world.in_combat {
                    return Ok(0);
                }
                let initiator = {
                    let mut h = sim_mut(s)?;
                    let now = h.clock.seconds();
                    h.gameplay.group.ready_responses.clear();
                    h.gameplay.group.ready_responses.insert("player".into(), true);
                    h.gameplay.group.ready_expires = Some(now + 35.0);
                    h.world
                        .units
                        .get("player")
                        .map(|u| u.name.clone())
                        .unwrap_or_else(|| "Player".into())
                };
                let init_val = crate::lua_api::methods::create_string(s, &initiator);
                crate::lua_api::frame::event(s, "READY_CHECK", &[init_val, Val::Num(35.0)])?;
                Ok(0)
            },
            "ConfirmReadyCheck" => |s| {
                let ready = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                if sim(s)?.world.in_combat {
                    return Ok(0);
                }
                sim_mut(s)?
                    .gameplay
                    .group
                    .ready_responses
                    .insert("player".into(), ready);
                let unit_val = crate::lua_api::methods::create_string(s, "player");
                crate::lua_api::frame::event(
                    s,
                    "READY_CHECK_CONFIRM",
                    &[unit_val, Val::Bool(ready)],
                )?;
                Ok(0)
            },
            "PromoteToLeader" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                if name.is_empty() || sim(s)?.world.in_combat {
                    return Ok(0);
                }
                sim_mut(s)?.gameplay.group.leader = Some(name);
                crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                Ok(0)
            },
            "PromoteToAssistant" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                if !name.is_empty() && !sim(s)?.world.in_combat {
                    sim_mut(s)?.gameplay.group.assistants.insert(name);
                    crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                }
                Ok(0)
            },
            "DemoteAssistant" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                if !name.is_empty() && !sim(s)?.world.in_combat {
                    sim_mut(s)?.gameplay.group.assistants.remove(&name);
                    crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                }
                Ok(0)
            },
            "SetEveryoneIsAssistant" => |s| {
                let flag = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                if sim(s)?.world.in_combat {
                    return false.into_stack(s);
                }
                sim_mut(s)?.gameplay.group.everyone_assistant = flag;
                crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                true.into_stack(s)
            },
            "UninviteUnit" => |s| {
                let name = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                if !name.is_empty() && !sim(s)?.world.in_combat {
                    let mut h = sim_mut(s)?;
                    let key = h
                        .world
                        .units
                        .iter()
                        .find(|(k, u)| k.as_str() != "player" && is_group_unit(k) && u.name == name)
                        .map(|(k, _)| k.clone());
                    if let Some(k) = key {
                        h.world.units.remove(&k);
                        drop(h);
                        crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                    }
                }
                Ok(0)
            },
            "GetLootMethodStyle" => |s| 0_u32.into_stack(s),
            "IsLootMethodAvailable" => |s| {
                let m = Option::<u32>::from_stack(s, 1)?.unwrap_or(99);
                (m <= 4).into_stack(s)
            },
            "IsGUIDInGroup" => |s| {
                let guid = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                let found = {
                    let h = sim(s)?;
                    h.world
                        .units
                        .iter()
                        .any(|(k, u)| is_group_unit(k) && u.guid == guid)
                };
                found.into_stack(s)
            },
        })?;
    }

    if is_modern {
        c_ns!(state, "C_PartyInfo", {
            "CanFormCrossFactionParties" => |s| {
                let v = sim(s)?.gameplay.group.cross_faction;
                v.into_stack(s)
            },
            "CanInvite" => |s| {
                let can = {
                    let h = sim(s)?;
                    group_member_count(&h) <= 1
                        || h.gameplay
                            .group
                            .leader
                            .as_deref()
                            .is_none_or(|l| l == "player")
                };
                can.into_stack(s)
            },
            "CanStartInstanceAbandonVote" => |s| {
                let can = {
                    let h = sim(s)?;
                    h.challenge_active && !h.gameplay.group.abandon_vote_active
                };
                can.into_stack(s)
            },
            "StartInstanceAbandonVote" => |s| {
                if !sim(s)?.world.in_combat {
                    let mut h = sim_mut(s)?;
                    h.gameplay.group.abandon_vote_active = true;
                    h.gameplay.group.abandon_vote_response = Some(true);
                    h.gameplay.group.abandon_vote_responses_count = 1;
                }
                Ok(0)
            },
            "SetInstanceAbandonVoteResponse" => |s| {
                let resp = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                if !sim(s)?.world.in_combat {
                    let mut h = sim_mut(s)?;
                    h.gameplay.group.abandon_vote_response = Some(resp);
                    h.gameplay.group.abandon_vote_responses_count =
                        h.gameplay.group.abandon_vote_responses_count.max(1);
                }
                Ok(0)
            },
            "GetInstanceAbandonVoteResponse" => |s| {
                let r = sim(s)?.gameplay.group.abandon_vote_response;
                r.into_stack(s)
            },
            "GetNumInstanceAbandonGroupVoteResponses" => |s| {
                let n = sim(s)?.gameplay.group.abandon_vote_responses_count;
                n.into_stack(s)
            },
            "GetInstanceAbandonVoteRequirements" => |s| (4_u32, 2_u32).into_stack(s),
            "GetInstanceAbandonVoteCooldownTime" => |s| {
                let rem = sim(s)?.gameplay.group.abandon_vote_cooldown;
                (300.0_f64, rem).into_stack(s)
            },
            "GetInstanceAbandonShutdownTime" => |s| {
                let rem = sim(s)?.gameplay.group.abandon_shutdown_time;
                (60.0_f64, rem).into_stack(s)
            },
            "ConvertToRaid" => convert_to_raid,
            "ConfirmConvertToRaid" => convert_to_raid,
            "ConvertToParty" => |s| {
                if !sim(s)?.world.in_combat {
                    sim_mut(s)?.gameplay.group.raid = false;
                    crate::lua_api::frame::event(s, "GROUP_ROSTER_UPDATE", &[])?;
                }
                Ok(0)
            },
            "ConfirmInviteUnit" => invite_unit,
            "ConfirmInviteTravelPass" => invite_unit,
            "RequestInviteFromUnit" => |_| Ok(0),
            "ConfirmRequestInviteFromUnit" => |_| Ok(0),
            "LeaveParty" => leave_party,
            "DelveTeleportOut" => |s| {
                sim_mut(s)?.gameplay.group.delve_in_progress = false;
                Ok(0)
            },
            "IsDelveInProgress" => |s| {
                let v = sim(s)?.gameplay.group.delve_in_progress;
                v.into_stack(s)
            },
            "IsDelveComplete" => |s| {
                let v = sim(s)?.gameplay.group.delve_complete;
                v.into_stack(s)
            },
            "GetInviteReferralInfo" => |_| Ok(0),
            "GetMinItemLevel" => |s| {
                let name = sim(s)?
                    .world
                    .units
                    .get("player")
                    .map(|u| u.name.clone())
                    .unwrap_or_default();
                let ilvl = sim(s)?.gameplay.inventory.minimum_item_level.unwrap_or(0);
                (ilvl, name).into_stack(s)
            },
            "GetRestrictPings" => |s| {
                let v = sim(s)?.gameplay.group.restrict_pings;
                v.into_stack(s)
            },
            "SetRestrictPings" => |s| {
                let v = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if !sim(s)?.world.in_combat {
                    sim_mut(s)?.gameplay.group.restrict_pings = v;
                }
                Ok(0)
            },
            "IsChallengeModeKeystoneOwner" => |s| {
                let own = sim(s)?.gameplay.keystone.is_some();
                own.into_stack(s)
            },
            "IsPartyInJailersTower" => |s| false.into_stack(s),
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_PartyInfo", {
            "IsRaidListEnabled" => |s| false.into_stack(s),
            "IsRaidListSupported" => |s| false.into_stack(s),
        })?;
    }

    if matches!(ch, ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2) {
        c_ns!(state, "C_PartyInfo", {
            "CanPromoteToLeader" => |s| {
                let can = {
                    let h = sim(s)?;
                    group_member_count(&h) > 1
                        && h.gameplay
                            .group
                            .leader
                            .as_deref()
                            .is_none_or(|l| l == "player")
                };
                can.into_stack(s)
            },
        })?;
    }

    Ok(())
}

fn is_group_unit(k: &str) -> bool {
    k == "player" || k.starts_with("party") || k.starts_with("raid")
}

fn group_member_count(h: &crate::SimState) -> usize {
    h.world
        .units
        .keys()
        .filter(|k| is_group_unit(k))
        .count()
        .max(1)
}

fn invite_unit(state: &mut LuaState) -> LuaResult<u32> {
    let target = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    if !target.is_empty() {
        sim_mut(state)?.gameplay.group.pending_invites.push(target);
    }
    Ok(0)
}

fn convert_to_raid(state: &mut LuaState) -> LuaResult<u32> {
    if !sim(state)?.world.in_combat {
        sim_mut(state)?.gameplay.group.raid = true;
        crate::lua_api::frame::event(state, "GROUP_ROSTER_UPDATE", &[])?;
    }
    Ok(0)
}

fn leave_party(state: &mut LuaState) -> LuaResult<u32> {
    let had = {
        let mut h = sim_mut(state)?;
        let before = h.world.units.len();
        h.world
            .units
            .retain(|k, _| !k.starts_with("party") && !k.starts_with("raid"));
        h.gameplay.group.raid = false;
        h.gameplay.group.leader = None;
        h.gameplay.group.assistants.clear();
        h.world.units.len() != before
    };
    if had {
        crate::lua_api::frame::event(state, "GROUP_LEFT", &[])?;
        crate::lua_api::frame::event(state, "GROUP_ROSTER_UPDATE", &[])?;
    }
    Ok(0)
}
