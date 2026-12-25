use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::create_table;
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

    c_ns!(state, "C_QuestLog", {
        "GetMapForQuestPOIs" => |s| {
            let id = {
                let h = sim(s)?;
                h.gameplay
                    .quest_log
                    .poi_map
                    .or_else(|| h.unit_maps.get("player").copied())
                    .unwrap_or(0)
            };
            id.into_stack(s)
        },
        "GetMaxNumQuestsCanAccept" => |s| {
            let cap = {
                let h = sim(s)?;
                h.gameplay
                    .quest_log
                    .capacity
                    .unwrap_or(if h.profile.source_family.is_mainline_family() {
                        35
                    } else {
                        25
                    })
            };
            cap.into_stack(s)
        },
        "GetQuestsOnMap" => |s| {
            let map = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let rows = sim(s)?
                .gameplay
                .tasks
                .pins
                .get(&map)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "IsQuestFlaggedCompleted" => |s| {
            let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let done = sim(s)?.gameplay.quest_log.completed_quests.contains(&qid);
            done.into_stack(s)
        },
        "IsQuestFromContentPush" => |s| false.into_stack(s),
        "ShouldShowQuestRewards" => |s| {
            let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            (qid > 0).into_stack(s)
        },
    })?;

    if !is_modern {
        c_ns!(state, "C_QuestLog", {
            "GetQuestInfo" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let title = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .find(|e| e.quest_id == Some(qid))
                    .map(|e| e.title.clone());
                title.into_stack(s)
            },
        })?;
    }

    if is_modern {
        c_ns!(state, "C_QuestLog", {
            "SetSelectedQuest" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.quest_log.selected = qid;
                Ok(0)
            },
            "GetSelectedQuest" => |s| {
                let qid = sim(s)?.gameplay.quest_log.selected.unwrap_or(0);
                qid.into_stack(s)
            },
            "SetAbandonQuest" => |s| {
                let mut h = sim_mut(s)?;
                h.gameplay.quest_log.abandon_quest_id = h.gameplay.quest_log.selected;
                Ok(0)
            },
            "GetAbandonQuest" => |s| {
                let qid = sim(s)?.gameplay.quest_log.abandon_quest_id.unwrap_or(0);
                qid.into_stack(s)
            },
            "GetAbandonQuestItems" => |s| create_table(s).into_stack(s),
            "CanAbandonQuest" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let on = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .any(|e| e.quest_id == Some(qid));
                on.into_stack(s)
            },
            "AbandonQuest" => |s| {
                let removed = {
                    let mut h = sim_mut(s)?;
                    let target = h
                        .gameplay
                        .quest_log
                        .abandon_quest_id
                        .take()
                        .or(h.gameplay.quest_log.selected);
                    if let Some(qid) = target {
                        let before = h.gameplay.quest_log.entries.len();
                        h.gameplay
                            .quest_log
                            .entries
                            .retain(|e| e.quest_id != Some(qid));
                        h.gameplay.quest_log.watches.retain(|&w| w as i32 != qid);
                        (h.gameplay.quest_log.entries.len() != before).then_some(qid)
                    } else {
                        None
                    }
                };
                if let Some(qid) = removed {
                    crate::lua_api::frame::event(
                        s,
                        "QUEST_REMOVED",
                        &[Val::Num(f64::from(qid))],
                    )?;
                    crate::lua_api::frame::event(s, "QUEST_LOG_UPDATE", &[])?;
                }
                Ok(0)
            },
            "AddWorldQuestWatch" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let wt = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
                if qid == 0 {
                    return false.into_stack(s);
                }
                let mut h = sim_mut(s)?;
                if let Some(slot) = h
                    .gameplay
                    .quest_log
                    .world_watches
                    .iter_mut()
                    .find(|(q, _)| *q == qid)
                {
                    slot.1 = wt;
                } else {
                    h.gameplay.quest_log.world_watches.push((qid, wt));
                }
                drop(h);
                crate::lua_api::frame::event(
                    s,
                    "QUEST_WATCH_LIST_CHANGED",
                    &[Val::Num(f64::from(qid)), Val::Bool(true)],
                )?;
                true.into_stack(s)
            },
            "RemoveWorldQuestWatch" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let mut h = sim_mut(s)?;
                let before = h.gameplay.quest_log.world_watches.len();
                h.gameplay.quest_log.world_watches.retain(|&(q, _)| q != qid);
                let removed = h.gameplay.quest_log.world_watches.len() != before;
                drop(h);
                if removed {
                    crate::lua_api::frame::event(
                        s,
                        "QUEST_WATCH_LIST_CHANGED",
                        &[Val::Num(f64::from(qid)), Val::Bool(false)],
                    )?;
                }
                removed.into_stack(s)
            },
            "GetNumWorldQuestWatches" => |s| {
                let n = sim(s)?.gameplay.quest_log.world_watches.len() as u32;
                n.into_stack(s)
            },
            "GetQuestIDForWorldQuestWatchIndex" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
                let qid = idx
                    .checked_sub(1)
                    .and_then(|i| sim(s).ok()?.gameplay.quest_log.world_watches.get(i).map(|x| x.0));
                qid.into_stack(s)
            },
            "GetQuestWatchType" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let wt = {
                    let h = sim(s)?;
                    h.gameplay
                        .quest_log
                        .world_watches
                        .iter()
                        .find(|&&(q, _)| q == qid)
                        .map(|&(_, wt)| wt)
                        .or_else(|| h.gameplay.quest_log.watches.contains(&qid).then_some(0))
                };
                wt.into_stack(s)
            },
            "SortQuestWatches" => |s| {
                sim_mut(s)?.gameplay.quest_log.watches.sort_unstable();
                Ok(0)
            },
            "GetAllCompletedQuestIDs" => |s| {
                let ids: Vec<u32> = sim(s)?
                    .gameplay
                    .quest_log
                    .completed_quests
                    .iter()
                    .copied()
                    .collect();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            },
            "IsQuestFlaggedCompletedOnAccount" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let done = {
                    let h = sim(s)?;
                    h.gameplay.quest_log.account_completed_quests.contains(&qid)
                        || h.gameplay.quest_log.completed_quests.contains(&qid)
                };
                done.into_stack(s)
            },
            "GetQuestIDForLogIndex" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
                let qid = idx
                    .checked_sub(1)
                    .and_then(|i| sim(s).ok()?.gameplay.quest_log.entries.get(i)?.quest_id);
                qid.into_stack(s)
            },
            "GetTitleForLogIndex" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
                let title = idx
                    .checked_sub(1)
                    .and_then(|i| sim(s).ok()?.gameplay.quest_log.entries.get(i).map(|e| e.title.clone()));
                title.into_stack(s)
            },
            "GetHeaderIndexForQuest" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let header = {
                    let h = sim(s)?;
                    let mut last_header = None;
                    let mut found = None;
                    for (i, e) in h.gameplay.quest_log.entries.iter().enumerate() {
                        if e.quest_id.is_none() {
                            last_header = Some((i + 1) as u32);
                        } else if e.quest_id == Some(qid) {
                            found = last_header;
                            break;
                        }
                    }
                    found
                };
                header.into_stack(s)
            },
            "GetNumQuestObjectives" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let n = sim(s)?
                    .gameplay
                    .quest_log
                    .quest_objectives
                    .get(&qid)
                    .map_or(0, |v| v.len() as u32);
                n.into_stack(s)
            },
            "GetQuestDifficultyLevel" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let lvl = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .find(|e| e.quest_id == Some(qid))
                    .map_or(0, |e| e.level.max(0) as u32);
                lvl.into_stack(s)
            },
            "GetQuestType" => |s| {
                let _qid = Option::<i32>::from_stack(s, 1)?;
                0_u32.into_stack(s)
            },
            "GetQuestTagInfo" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let found = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .find(|e| e.quest_id == Some(qid))
                    .cloned();
                let Some(e) = found else {
                    return Ok(0);
                };
                lua_obj!(s, {
                    "tagName" => "",
                    "tagID" => 0,
                    "worldQuestType" => 0,
                    "quality" => 1,
                    "tradeskillLineID" => 0,
                    "isElite" => false,
                    "displayExpiration" => false,
                    "isTask" => e.is_task,
                })
                .into_stack(s)
            },
            "GetQuestDetailsTheme" => |_| Ok(0),
            "GetRequiredMoney" => |s| 0_u32.into_stack(s),
            "GetSuggestedGroupSize" => |s| 0_u32.into_stack(s),
            "GetTimeAllowed" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let total = sim(s)?
                    .gameplay
                    .quest_log
                    .timers
                    .get(&qid)
                    .copied()
                    .unwrap_or(0.0);
                (total, 0.0_f64).into_stack(s)
            },
            "IsOnMap" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let (on_map, local_poi) = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .find(|e| e.quest_id == Some(qid))
                    .map_or((false, false), |e| (e.is_on_map, e.has_local_poi));
                (on_map, local_poi).into_stack(s)
            },
            "ReadyForTurnIn" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let ready = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .any(|e| e.quest_id == Some(qid) && e.is_complete);
                ready.into_stack(s)
            },
            "IsFailed" => |s| false.into_stack(s),
            "IsPushableQuest" => |s| false.into_stack(s),
            "IsQuestTask" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let v = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .any(|e| e.quest_id == Some(qid) && e.is_task);
                v.into_stack(s)
            },
            "IsQuestBounty" => |s| {
                let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
                let v = sim(s)?
                    .gameplay
                    .quest_log
                    .entries
                    .iter()
                    .any(|e| e.quest_id == Some(qid) && e.is_bounty);
                v.into_stack(s)
            },
            "IsWorldQuest" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let v = sim(s)?
                    .gameplay
                    .quest_log
                    .world_watches
                    .iter()
                    .any(|&(q, _)| q == qid);
                v.into_stack(s)
            },
            "IsUnitOnQuest" => |s| {
                let unit = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
                let qid = Option::<i32>::from_stack(s, 2)?.unwrap_or(0);
                let on = unit == "player"
                    && sim(s)?
                        .gameplay
                        .quest_log
                        .entries
                        .iter()
                        .any(|e| e.quest_id == Some(qid));
                on.into_stack(s)
            },
            "UnitIsRelatedToActiveQuest" => |s| false.into_stack(s),
            "IsAccountQuest" => |s| false.into_stack(s),
            "IsImportantQuest" => |s| false.into_stack(s),
            "IsMetaQuest" => |s| false.into_stack(s),
            "IsRepeatableQuest" => |s| false.into_stack(s),
            "IsQuestCalling" => |s| false.into_stack(s),
            "IsQuestInvasion" => |s| false.into_stack(s),
            "IsQuestReplayable" => |s| false.into_stack(s),
            "IsQuestReplayedRecently" => |s| false.into_stack(s),
            "IsQuestDisabledForSession" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let dis = sim(s)?
                    .gameplay
                    .quest_log
                    .disabled_session_quests
                    .contains(&qid);
                dis.into_stack(s)
            },
            "IsThreatQuest" => |s| false.into_stack(s),
            "HasActiveThreats" => |s| false.into_stack(s),
            "GetActiveThreatMaps" => |s| create_table(s).into_stack(s),
            "GetActivePreyQuest" => |_| Ok(0),
            "GetBountiesForMapID" => |s| create_table(s).into_stack(s),
            "GetBountySetInfoForMapID" => |s| {
                let map_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let set_id = sim(s)?
                    .gameplay
                    .map_bounty_sets
                    .get(&map_id)
                    .copied()
                    .unwrap_or(0);
                (0_u32, 0_u32, set_id, false).into_stack(s)
            },
            "IsQuestCriteriaForBounty" => |s| false.into_stack(s),
            "DoesQuestAwardReputationWithFaction" => |s| false.into_stack(s),
            "GetNextWaypoint" => |_| Ok(0),
            "GetNextWaypointForMap" => |_| Ok(0),
            "GetNextWaypointText" => |s| "".into_stack(s),
            "GetQuestAdditionalHighlights" => |s| {
                lua_values!(s, 0_u32, false, false, false, false)
            },
            "GetQuestLogMajorFactionReputationRewards" => |s| create_table(s).into_stack(s),
            "GetQuestRewardCurrencies" => |s| create_table(s).into_stack(s),
            "GetQuestRewardCurrencyInfo" => |_| Ok(0),
            "GetZoneStoryInfo" => |s| (0_u32, 0_u32).into_stack(s),
            "QuestCanHaveWarModeBonus" => |s| false.into_stack(s),
            "QuestHasWarModeBonus" => |s| false.into_stack(s),
            "QuestHasQuestSessionBonus" => |s| false.into_stack(s),
            "QuestContainsFirstTimeRepBonusForPlayer" => |s| false.into_stack(s),
            "QuestIgnoresAccountCompletedFiltering" => |s| false.into_stack(s),
            "ShouldDisplayTimeRemaining" => |s| {
                let qid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let has = sim(s)?.gameplay.quest_log.timers.contains_key(&qid);
                has.into_stack(s)
            },
            "UpdateCampaignHeaders" => |_| Ok(0),
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_QuestLog", {
            "IsEliteQuest" => |s| false.into_stack(s),
        })?;
    }

    Ok(())
}
