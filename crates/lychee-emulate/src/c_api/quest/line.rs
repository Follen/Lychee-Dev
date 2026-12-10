// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (quest_map_observations/quest_line, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    event::{Event, EventArg},
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
pub struct QuestLines {
    pub offers: Vec<QuestLineOffer>,
    pub lines: BTreeMap<i32, QuestLine>,
    pub active_quests: BTreeSet<i32>,
    pub loaded_offer_maps: BTreeSet<i32>,
}
fn ids_table(s: &mut LuaState, ids: Vec<i32>) -> Val {
    json_to_lua_value(s, serde_json::json!(ids))
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestLine {
    #[serde(rename = "questIDs")]
    pub quest_ids: Vec<i32>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub complete: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestLineOffer {
    #[serde(rename = "mapID")]
    pub map_id: i32,
    #[serde(rename = "questID")]
    pub quest_id: i32,
    #[serde(rename = "questLineID")]
    pub quest_line_id: i32,
    pub quest_name: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub account_completed: bool,
    #[serde(default)]
    pub force_visible: bool,
    #[serde(default)]
    pub ignore_account_filter: bool,
    #[serde(default)]
    pub presentation: OfferPresentation,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct OfferPresentation {
    pub hidden: bool,
    pub legendary: bool,
    pub local_story: bool,
    pub daily: bool,
    pub campaign: bool,
    pub important: bool,
    pub combat_ally: bool,
    pub meta: bool,
    pub displayable: bool,
    pub floor_location: Option<i32>,
}

pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    let methods: &[(&str, lychee_lua_vm::RustFn)] = &[
        ("GetAvailableQuestLines", available_offers),
        ("GetForceVisibleQuests", forced_quest_ids),
        ("GetQuestLineInfo", quest_line_info),
        ("GetQuestLineQuests", line_quests),
        ("IsComplete", line_complete),
        (
            "QuestLineIgnoresAccountCompletedFiltering",
            ignores_account_filter,
        ),
        ("RequestQuestLinesForMap", request_map),
    ];
    crate::c_api::register_namespace(state, "C_QuestLine", methods)
}

fn request_map(state: &mut LuaState) -> LuaResult<u32> {
    let map = i32::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    let model = &mut sim.gameplay.quest_lines;
    let has_response = model.offers.iter().any(|offer| offer.map_id == map);
    if has_response && model.loaded_offer_maps.insert(map) {
        sim.events.push(Event {
            name: "QUESTLINE_UPDATE".into(),
            args: vec![EventArg::Boolean(false)],
        });
    }
    Ok(0)
}

fn available_offers(state: &mut LuaState) -> LuaResult<u32> {
    let map = i32::from_stack(state, 1)?;
    let offers: Vec<_> = {
        let sim = borrow_state(state)?;
        let log = &sim.gameplay.quest_lines;
        log.offers
            .iter()
            .filter(|offer| {
                offer.map_id == map && !offer.force_visible && offer.presentation.displayable
            })
            .filter(|_| log.loaded_offer_maps.contains(&map))
            .map(|offer| project_offer(log, offer))
            .collect()
    };
    let table = create_table(state);
    state.push(table);
    for (index, offer) in (1..).zip(&offers) {
        let row = push_offer(state, offer);
        if let Val::Table(t) = table {
            table_set_num(state, t, index as f64, row);
        }
    }
    Ok(1)
}

fn forced_quest_ids(state: &mut LuaState) -> LuaResult<u32> {
    let map = i32::from_stack(state, 1)?;
    let ids: Vec<_> = {
        let sim = borrow_state(state)?;
        let model = &sim.gameplay.quest_lines;
        model
            .offers
            .iter()
            .filter(|offer| offer.map_id == map && offer.force_visible)
            .filter(|_| model.loaded_offer_maps.contains(&map))
            .map(|offer| offer.quest_id)
            .collect()
    };
    let table = ids_table(state, ids);
    state.push(table);
    Ok(1)
}

fn quest_line_info(state: &mut LuaState) -> LuaResult<u32> {
    let quest_id = i32::from_stack(state, 1)?;
    let map = Option::<i32>::from_stack(state, 2)?;
    let displayable = Option::<bool>::from_stack(state, 3)?.unwrap_or(false);
    let row = {
        let sim = borrow_state(state)?;
        let log = &sim.gameplay.quest_lines;
        log.offers
            .iter()
            .find(|offer| {
                offer.quest_id == quest_id
                    && map.is_none_or(|map| map == offer.map_id)
                    && (!displayable || offer.presentation.displayable)
            })
            .map(|offer| project_offer(log, offer))
    };
    let value = row
        .as_ref()
        .map_or(Val::Nil, |offer| push_offer(state, offer));
    state.push(value);
    Ok(1)
}

struct QuestLineProjection {
    offer: QuestLineOffer,
    line_name: String,
    in_progress: bool,
}

fn project_offer(log: &QuestLines, offer: &QuestLineOffer) -> QuestLineProjection {
    QuestLineProjection {
        line_name: log
            .lines
            .get(&offer.quest_line_id)
            .map(|line| line.name.clone())
            .unwrap_or_default(),
        in_progress: log.active_quests.contains(&offer.quest_id),
        offer: offer.clone(),
    }
}

fn push_offer(state: &mut LuaState, info: &QuestLineProjection) -> Val {
    // QuestLineInfoDocumentation.lua: QuestLineFloorLocation.Same.
    const SAME_FLOOR: i32 = 2;
    let offer = &info.offer;
    let row = create_table(state);
    for (key, value) in [
        ("questLineName", &info.line_name),
        ("questName", &offer.quest_name),
    ] {
        let value = create_string(state, value);
        table_set_static(state, row, key, value);
    }
    for (key, value) in [
        ("questLineID", f64::from(offer.quest_line_id)),
        ("questID", f64::from(offer.quest_id)),
        ("startMapID", f64::from(offer.map_id)),
        ("x", offer.x),
        ("y", offer.y),
        (
            "floorLocation",
            f64::from(offer.presentation.floor_location.unwrap_or(SAME_FLOOR)),
        ),
    ] {
        table_set_static(state, row, key, Val::Num(value));
    }
    push_offer_flags(state, row, info);
    row
}

fn push_offer_flags(state: &mut LuaState, row: Val, info: &QuestLineProjection) {
    let flags = &info.offer.presentation;
    for (key, value) in [
        ("isHidden", flags.hidden),
        ("isLegendary", flags.legendary),
        ("isLocalStory", flags.local_story),
        ("isDaily", flags.daily),
        ("isCampaign", flags.campaign),
        ("isImportant", flags.important),
        ("isCombatAllyQuest", flags.combat_ally),
        ("isMeta", flags.meta),
        ("isAccountCompleted", info.offer.account_completed),
        ("inProgress", info.in_progress),
        ("isQuestStart", true),
    ] {
        table_set_static(state, row, key, Val::Bool(value));
    }
}

fn line_quests(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let ids = borrow_state(state)?
        .gameplay
        .quest_lines
        .lines
        .get(&id)
        .map(|line| line.quest_ids.clone())
        .unwrap_or_default();
    let table = ids_table(state, ids);
    state.push(table);
    Ok(1)
}

fn line_complete(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let complete = borrow_state(state)?
        .gameplay
        .quest_lines
        .lines
        .get(&id)
        .is_some_and(|line| line.complete);
    state.push(Val::Bool(complete));
    Ok(1)
}

fn ignores_account_filter(state: &mut LuaState) -> LuaResult<u32> {
    let map = i32::from_stack(state, 1)?;
    let line = i32::from_stack(state, 2)?;
    let ignored = {
        let sim = borrow_state(state)?;
        let model = &sim.gameplay.quest_lines;
        model.lines.contains_key(&line)
            && model.offers.iter().any(|offer| {
                offer.map_id == map && offer.quest_line_id == line && offer.ignore_account_filter
            })
    };
    state.push(Val::Bool(ignored));
    Ok(1)
}
