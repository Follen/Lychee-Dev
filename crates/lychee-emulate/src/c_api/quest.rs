pub(crate) mod campaign;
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
    super::register_namespace(
        state,
        "C_QuestLog",
        &[("GetMaxNumQuests", |s| {
            let n = sim(s)?.gameplay.quest_log.capacity.unwrap_or(25);
            n.into_stack(s)
        })],
    )?;
    super::register_namespace(
        state,
        "C_TaskQuest",
        &[("GetQuestsOnMap", |s| {
            let map = u32::from_stack(s, 1)?;
            let h = sim(s)?;
            let rows = h.gameplay.tasks.pins.get(&map).cloned().unwrap_or_default();
            drop(h);
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        })],
    )?;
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
    state.register_function("QuestMapUpdateAllQuests", |s| {
        let h = sim(s)?;
        let n = h
            .gameplay
            .quest_log
            .entries
            .iter()
            .filter(|e| e.quest_id.is_some() && (e.has_local_poi || e.is_on_map))
            .count() as u32;
        drop(h);
        n.into_stack(s)
    })?;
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
    state.register_function("SortQuestSortTypes", |s| {
        sim_mut(s)?
            .gameplay
            .quest_log
            .sort_types
            .sort_by(|a, b| a.1.cmp(&b.1));
        Ok(0)
    })?;
    state.register_function("GetNumQuestWatches", |s| {
        let n = sim(s)?.gameplay.quest_log.watches.len() as u32;
        n.into_stack(s)
    })?;
    state.register_function("GetNumAutoQuestPopUps", |s| {
        let n = sim(s)?.gameplay.quest_log.auto_popups.len() as u32;
        n.into_stack(s)
    })?;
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
    super::register_namespace(
        state,
        "C_QuestLog",
        &[
            ("SetMapForQuestPOIs", |s| {
                let id = Option::<u32>::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.quest_log.poi_map = id;
                Ok(0)
            }),
            ("GetQuestTimers", |s| {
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
            }),
        ],
    )?;
    super::register_namespace(
        state,
        "C_GossipInfo",
        &[
            ("GetPoiForUiMapID", |s| {
                let map = u32::from_stack(s, 1)?;
                let v = sim(s)?
                    .gameplay
                    .quest_log
                    .gossip_pois
                    .get(&map)
                    .map(|(id, _)| *id);
                v.into_stack(s)
            }),
            ("GetPoiInfo", |s| {
                let map = u32::from_stack(s, 1)?;
                let poi = u32::from_stack(s, 2)?;
                let v = sim(s)?
                    .gameplay
                    .quest_log
                    .gossip_pois
                    .get(&map)
                    .filter(|r| r.0 == poi)
                    .map(|r| r.1.clone())
                    .unwrap_or_default();
                json_to_lua_value(s, v).into_stack(s)
            }),
            ("GetAvailableQuests", get_available_quests),
            ("GetActiveQuests", get_active_quests),
        ],
    )?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_QuestLog",
            &[
                ("GetQuestLogPortraitGiver", portrait::get_portrait),
                ("GetNumQuestLogEntries", log::count),
            ],
        )?;
        campaign::install(state)?;
        line::register(state)?;
        task::install(state)?;
        offer::install(state)?;
        session::install(state)?;
        super::register_namespace(
            state,
            "C_QuestInfoSystem",
            &[("GetQuestHasShortExpirationWarning", short_expiration)],
        )?;
        super::register_namespace(
            state,
            "C_ContentTracking",
            &[
                ("GetTrackedIDs", tracked_ids),
                ("IsTracking", is_tracking),
                ("GetCollectableSourceTrackingEnabled", collectable_tracking),
            ],
        )?;
    }
    super::register_namespace(
        state,
        "C_QuestLog",
        &[("RequestLoadQuestByID", request_load_quest_by_id)],
    )?;
    Ok(())
}
fn get_available_quests(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s.gameplay.available_quests.clone();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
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
fn is_tracking(state: &mut LuaState) -> LuaResult<u32> {
    let kind = u32::from_stack(state, 1)?;
    let id = i32::from_stack(state, 2)?;
    let active = sim(state)?
        .gameplay
        .tracked_content_ids
        .get(&kind)
        .is_some_and(|ids| ids.contains(&id));
    active.into_stack(state)
}
fn collectable_tracking(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.collectable_source_tracking_enabled;
    active.into_stack(state)
}
