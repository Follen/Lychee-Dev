use crate::c_api::source_family;
pub(crate) mod campaign;
mod extended;
pub(crate) mod line;
pub(crate) mod log;
pub(crate) mod offer;
pub(crate) mod portrait;
pub(crate) mod session;
pub(crate) mod task;
// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_QuestLog", {
        "GetMaxNumQuests" => sim_get!(gameplay.quest_log.capacity.unwrap_or(25)),
        "IsOnQuest" => sim_get!(|h, id: i32| {
            h.gameplay
                .quest_log
                .entries
                .iter()
                .any(|e| e.quest_id == Some(id))
        }),
        "GetInfo" => quest_log_info,
        "GetQuestObjectives" => |s| {
            let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let rows = sim(s)?
                .gameplay
                .quest_log
                .quest_objectives
                .get(&qid)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetTitleForQuestID" => sim_get!(|h, id: i32| {
            h.gameplay
                .quest_log
                .entries
                .iter()
                .find(|e| e.quest_id == Some(id))
                .map(|e| e.title.clone())
        }),
        "IsComplete" => sim_get!(|h, id: i32| {
            h.gameplay
                .quest_log
                .entries
                .iter()
                .any(|e| e.quest_id == Some(id) && e.is_complete)
        }),
        "GetLogIndexForQuestID" => sim_get!(|h, id: i32| {
            h.gameplay
                .quest_log
                .entries
                .iter()
                .position(|e| e.quest_id == Some(id))
                .map(|i| (i + 1) as u32)
        }),
        "GetNumQuestWatches" => sim_get!(gameplay.quest_log.watches.len() as u32),
        "GetQuestIDForQuestWatchIndex" => sim_get!(|h, index: u32| {
            index
                .checked_sub(1)
                .and_then(|i| h.gameplay.quest_log.watches.get(i as usize))
                .copied()
        }),
        "AddQuestWatch" => |s| {
            let id = u32::from_stack(s, 1)?;
            let mut h = sim_mut(s)?;
            if !h.gameplay.quest_log.watches.contains(&id) {
                h.gameplay.quest_log.watches.push(id);
            }
            drop(h);
            true.into_stack(s)
        },
        "RemoveQuestWatch" => |s| {
            let id = u32::from_stack(s, 1)?;
            let mut h = sim_mut(s)?;
            let before = h.gameplay.quest_log.watches.len();
            h.gameplay.quest_log.watches.retain(|&q| q != id);
            let removed = h.gameplay.quest_log.watches.len() != before;
            drop(h);
            removed.into_stack(s)
        },
        "IsQuestTrivial" => |s| false.into_stack(s),
        "GetTrivialRange" => |s| 0_u32.into_stack(s),
    })?;
    extended::install(state)?;
    c_ns!(state, "C_TaskQuest", {
        "GetQuestsOnMap" => |s| {
            let map = u32::from_stack(s, 1)?;
            let h = sim(s)?;
            let rows = h.gameplay.tasks.pins.get(&map).cloned().unwrap_or_default();
            drop(h);
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
    })?;
    use lychee_lua_vm::LuaApiMut;
    state.register_function("QuestPOIUpdateIcons", |s| {
        let mut h = sim_mut(s)?;
        let log = &mut h.gameplay.quest_log;
        log.visible_poi_quests = log
            .entries
            .iter()
            .filter(|e| e.has_local_poi || e.is_on_map)
            .filter_map(|e| e.quest_id)
            .collect();
        Ok(0)
    })?;
    state.register_function(
        "QuestMapUpdateAllQuests",
        sim_get!(|h| h
            .gameplay
            .quest_log
            .entries
            .iter()
            .filter(|e| e.quest_id.is_some() && (e.has_local_poi || e.is_on_map))
            .count() as u32),
    )?;
    state.register_function("SortQuests", |s| {
        let mut h = sim_mut(s)?;
        let l = &mut h.gameplay.quest_log;
        let selected = l
            .selected
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| l.entries.get(i as usize))
            .and_then(|e| e.quest_id);
        for group in l.entries.split_mut(|e| e.quest_id.is_none()) {
            group.sort_by(|a, b| a.title.cmp(&b.title));
        }
        if let Some(id) = selected {
            l.selected = l
                .entries
                .iter()
                .position(|e| e.quest_id == Some(id))
                .map(|i| i as i32 + 1);
        }
        Ok(0)
    })?;
    state.register_function(
        "SortQuestSortTypes",
        sim_set!(|h| h
            .gameplay
            .quest_log
            .sort_types
            .sort_by(|a, b| a.1.cmp(&b.1))),
    )?;
    state.register_function(
        "GetNumQuestWatches",
        sim_get!(gameplay.quest_log.watches.len() as u32),
    )?;
    state.register_function(
        "GetNumAutoQuestPopUps",
        sim_get!(gameplay.quest_log.auto_popups.len() as u32),
    )?;
    state.register_function("GetAutoQuestPopUp", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let v = index
            .checked_sub(1)
            .and_then(|i| h.gameplay.quest_log.auto_popups.get(i as usize))
            .cloned();
        drop(h);
        match v {
            Some(pair) => pair.into_stack(s),
            None => Ok(0),
        }
    })?;
    state.register_function("GetQuestTimers", |s| {
        let h = sim(s)?;
        let now = h.clock.seconds();
        let ts = h
            .gameplay
            .quest_log
            .timers
            .values()
            .filter_map(|end| (*end > now).then_some(end - now))
            .collect::<Vec<_>>();
        drop(h);
        let n = ts.len();
        for t in ts {
            t.into_stack(s)?;
        }
        Ok(n as u32)
    })?;
    c_ns!(state, "C_QuestLog", {
        "SetMapForQuestPOIs" => lua_action!(|s, id: Option<u32>| {
            sim_mut(s)?.gameplay.quest_log.poi_map = id
        }),
        "GetQuestTimers" => |s| {
            let h = sim(s)?;
            let now = h.clock.seconds();
            let rows = h
                .gameplay
                .quest_log
                .timers
                .iter()
                .filter(|(_, end)| **end > now)
                .map(
                    |(id, end)| serde_json::json!({"questID":id,"questTimer":(end-now).ceil()}),
                )
                .collect();
            drop(h);
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
    })?;
    c_ns!(state, "C_GossipInfo", {
        "GetPoiForUiMapID" => sim_get!(|h, map: u32| {
            h.gameplay
                .quest_log
                .gossip_pois
                .get(&map)
                .map(|(id, _)| *id)
        }),
        "GetPoiInfo" => |s| {
            lua_args!(s; map: u32, poi: u32);
            let v = sim(s)?
                .gameplay
                .quest_log
                .gossip_pois
                .get(&map)
                .filter(|r| r.0 == poi)
                .map(|r| r.1.clone())
                .unwrap_or_default();
            json_to_lua_value(s, v).into_stack(s)
        },
        "GetAvailableQuests" => get_available_quests,
        "GetActiveQuests" => get_active_quests,
    })?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_QuestLog", {
            "GetQuestLogPortraitGiver" => portrait::get_portrait,
            "GetNumQuestLogEntries" => log::count,
        })?;
        campaign::install(state)?;
        line::register(state)?;
        task::install(state)?;
        offer::install(state)?;
        session::install(state)?;
        c_ns!(state, "C_QuestInfoSystem", { "GetQuestHasShortExpirationWarning" => short_expiration })?;
        c_ns!(state, "C_ContentTracking", {
            "GetTrackedIDs" => tracked_ids,
            "IsTracking" => sim_get!(|h, kind: u32, id: i32| {
                h.gameplay
                    .tracked_content_ids
                    .get(&kind)
                    .is_some_and(|ids| ids.contains(&id))
            }),
            "GetCollectableSourceTrackingEnabled" => sim_get!(gameplay.collectable_source_tracking_enabled),
        })?;
    }
    c_ns!(state, "C_QuestLog", { "RequestLoadQuestByID" => request_load_quest_by_id })?;
    Ok(())
}
fn get_available_quests(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s.gameplay.available_quests.clone();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
}

fn quest_log_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = Option::<i32>::from_stack(state, 1)?
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| usize::try_from(n).ok());
    let row = index.and_then(|i| sim(state).ok()?.gameplay.quest_log.entries.get(i).cloned());
    let Some((idx, row)) = index.zip(row) else {
        return Ok(0);
    };
    let info = serde_json::json!({
        "title": row.title,
        "questLogIndex": idx + 1,
        "questID": row.quest_id.unwrap_or(0),
        "level": row.level,
        "difficultyLevel": row.level,
        "suggestedGroup": 0,
        "frequency": 0,
        "isHeader": row.quest_id.is_none(),
        "isCollapsed": row.is_collapsed,
        "startEvent": false,
        "isTask": row.is_task,
        "isBounty": row.is_bounty,
        "isStory": row.is_story,
        "isScaling": false,
        "isOnMap": row.is_on_map,
        "hasLocalPOI": row.has_local_poi,
        "isHidden": false,
        "isAutoComplete": false,
        "overridesSortOrder": false,
        "readyForTranslation": true,
    });
    json_to_lua_value(state, info).into_stack(state)
}

fn get_active_quests(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s.gameplay.active_quests.clone();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
}

fn request_load_quest_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    use crate::event::{Event, EventArg};
    let id = u32::from_stack(state, 1)?;
    let found = matches!(data.quest_exists(id), DataLookup::Found { .. });
    drop(s);
    sim_mut(state)?.events.push(Event {
        name: "QUEST_DATA_LOAD_RESULT".into(),
        args: vec![EventArg::Number(id.into()), EventArg::Boolean(found)],
    });
    Ok(0)
}

fn short_expiration(state: &mut LuaState) -> LuaResult<u32> {
    let value =
        lychee_lua_vm::table_security::unwrap_secret(state, crate::bridge::stack_val(state, 1))?;
    let id = match value {
        lychee_lua_vm::Val::Nil => None,
        lychee_lua_vm::Val::Num(n)
            if (0.0..=f64::from(u32::MAX)).contains(&n) && n.fract() == 0.0 =>
        {
            Some(n as u32)
        }
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "questID must be a finite integral u32 or nil",
            ));
        }
    };
    let s = sim(state)?;
    let flagged = id.is_some_and(|id| s.gameplay.quest_short_expiration_warnings.contains(&id));
    drop(s);
    flagged.into_stack(state)
}
fn tracked_ids(state: &mut LuaState) -> LuaResult<u32> {
    let kind = u32::from_stack(state, 1)?;
    let s = sim(state)?;
    let ids = s
        .gameplay
        .tracked_content_ids
        .get(&kind)
        .cloned()
        .unwrap_or_default();
    drop(s);
    let row = crate::lua_api::methods::create_table(state);
    if let lychee_lua_vm::Val::Table(t) = row {
        for (i, id) in ids.into_iter().enumerate() {
            crate::lua_api::methods::table_set_num(
                state,
                t,
                (i + 1) as f64,
                lychee_lua_vm::Val::Num(f64::from(id)),
            );
        }
    }
    row.into_stack(state)
}
