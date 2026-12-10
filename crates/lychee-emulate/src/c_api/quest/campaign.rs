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
c_ns_fns! { install, "C_CampaignInfo";
    "GetChapterIDs" => get_chapter_ids,
    "GetCampaignID" => sim_get!(|h, quest: i32| {
        f64::from(
            h.gameplay
                .campaigns
                .campaign_ids
                .get(&quest)
                .copied()
                .unwrap_or(0),
        )
    }),
    "GetCampaignInfo" => get_campaign_info,
    "GetState" => sim_get!(|h, campaign_id: i32| {
        f64::from(
            h.gameplay
                .campaigns
                .states
                .get(&campaign_id)
                .copied()
                .unwrap_or(0),
        )
    }),
    "GetCampaignChapterInfo" => get_chapter_info,
    "GetCurrentChapterID" => get_current_chapter_id,
    "GetFailureReason" => get_failure_reason,
}
fn get_chapter_ids(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let chapters = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_chapter_ids
        .get(&id)
        .cloned();
    let chapters = some_or_return!(chapters, lua_values!(state, Val::Nil));
    lua_values!(state, json_to_lua_value(state, serde_json::json!(chapters)))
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
    lua_values!(
        state,
        row.map_or(Val::Nil, |row| {
            json_to_lua_value(state, serde_json::json!(row))
        })
    )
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
    let info = some_or_return!(info, lua_values!(state, Val::Nil));
    let result = create_table(state);
    let name = create_string(state, &info.name);
    let description = create_string(state, &info.description);
    lua_fields!(state, result, {
        "name" => name,
        "description" => description,
        "rewardQuestID" => Val::Num(f64::from(info.reward_quest_id)),
    });
    lua_values!(state, result)
}

fn get_current_chapter_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let chapter = borrow_state(state)?
        .gameplay
        .campaigns
        .current_campaign_chapters
        .get(&id)
        .copied();
    lua_values!(
        state,
        chapter.map_or(Val::Nil, |id| Val::Num(f64::from(id)))
    )
}

fn get_failure_reason(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let reason = borrow_state(state)?
        .gameplay
        .campaigns
        .campaign_failures
        .get(&id)
        .cloned();
    let reason = some_or_return!(reason, lua_values!(state, Val::Nil));
    let result = lua_obj!(state, {
        "text" => create_string(state, &reason.text),
    });
    if let Some(id) = reason.quest_id {
        table_set(state, result, "questID", Val::Num(f64::from(id)));
    }
    if let Some(id) = reason.map_id {
        table_set(state, result, "mapID", Val::Num(f64::from(id)));
    }
    lua_values!(state, result)
}
