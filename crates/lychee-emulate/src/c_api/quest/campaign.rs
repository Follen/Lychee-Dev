// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_campaign_info, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
/// Host-supplied chapter metadata (INFERRED from WarCampaignDocumentation.lua).
#[derive(Debug, Clone)]
pub struct CampaignChapterInfo {
    pub name: String,
    pub description: String,
    pub reward_quest_id: i32,
}

/// Host-supplied cause of a stalled campaign.
#[derive(Debug, Clone)]
pub struct CampaignFailureReason {
    pub text: String,
    pub quest_id: Option<i32>,
    pub map_id: Option<i32>,
}

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub name: String,
    pub description: String,
    pub ui_texture_kit: String,
    pub is_war_campaign: bool,
    pub uses_normal_quest_icons: bool,
    pub is_container_campaign: bool,
    pub sort_as_normal_quest: bool,
    pub hide_future_chapters: bool,
}
#[derive(Default)]
pub struct Campaigns {
    pub campaign_chapter_ids: BTreeMap<i32, Vec<i32>>,
    pub campaign_ids: BTreeMap<i32, i32>,
    pub campaign_headers: BTreeMap<i32, Header>,
    pub states: BTreeMap<i32, i32>,
    pub campaign_chapters: BTreeMap<i32, CampaignChapterInfo>,
    pub current_campaign_chapters: BTreeMap<i32, i32>,
    pub campaign_failures: BTreeMap<i32, CampaignFailureReason>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_CampaignInfo",
        &[
            ("GetChapterIDs", get_chapter_ids),
            ("GetCampaignID", get_campaign_id),
            ("GetCampaignInfo", get_campaign_info),
            ("GetState", get_state),
            ("GetCampaignChapterInfo", get_chapter_info),
            ("GetCurrentChapterID", get_current_chapter_id),
            ("GetFailureReason", get_failure_reason),
        ],
    )
}
fn get_chapter_ids(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let chapters = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_chapter_ids
        .get(&id)
        .cloned();
    let Some(chapters) = chapters else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let result = json_to_lua_value(state, serde_json::json!(chapters));
    state.push(result);
    Ok(1)
}

fn get_campaign_id(state: &mut LuaState) -> LuaResult<u32> {
    let quest = i32::from_stack(state, 1)?;
    let id = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_ids
        .get(&quest)
        .copied()
        .unwrap_or(0);
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}

fn get_campaign_info(state: &mut LuaState) -> LuaResult<u32> {
    let campaign_id = i32::from_stack(state, 1)?;
    // Associations alone do not establish a metadata record.
    let row = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_headers
        .get(&campaign_id)
        .cloned();
    let info = row.map_or(Val::Nil, |row| {
        json_to_lua_value(state, serde_json::json!(row))
    });
    state.push(info);
    Ok(1)
}

fn get_state(state: &mut LuaState) -> LuaResult<u32> {
    let campaign_id = i32::from_stack(state, 1)?;
    let status = borrow_state(state)?
        .gameplay
        .campaigns
        .states
        .get(&campaign_id)
        .copied()
        .unwrap_or(0);
    state.push(Val::Num(f64::from(status)));
    Ok(1)
}

// Retail and Forever WarCampaignDocumentation.lua:20, 80, 95, 157–177.
fn get_chapter_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let info = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_chapters
        .get(&id)
        .cloned();
    let Some(info) = info else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let result = create_table(state);
    let name = create_string(state, &info.name);
    let description = create_string(state, &info.description);
    table_set(state, result, "name", name);
    table_set(state, result, "description", description);
    table_set(
        state,
        result,
        "rewardQuestID",
        Val::Num(f64::from(info.reward_quest_id)),
    );
    state.push(result);
    Ok(1)
}

fn get_current_chapter_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let chapter = borrow_state(state)?
        .gameplay
        .campaigns
        .current_campaign_chapters
        .get(&id)
        .copied();
    state.push(chapter.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn get_failure_reason(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let reason = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_failures
        .get(&id)
        .cloned();
    let Some(reason) = reason else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let result = create_table(state);
    let text = create_string(state, &reason.text);
    table_set(state, result, "text", text);
    if let Some(id) = reason.quest_id {
        table_set(state, result, "questID", Val::Num(f64::from(id)));
    }
    if let Some(id) = reason.map_id {
        table_set(state, result, "mapID", Val::Num(f64::from(id)));
    }
    state.push(result);
    Ok(1)
}
