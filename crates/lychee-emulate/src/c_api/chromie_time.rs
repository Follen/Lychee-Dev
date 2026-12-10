// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_chromie_time.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, table_set_static};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct ChromieCampaign {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub map_atlas: String,
    pub preview_atlas: String,
    pub completed: bool,
    pub already_on: bool,
    pub recommended: bool,
    pub sort_priority: f64,
}

fn close_ui(state: &mut LuaState) -> LuaResult<u32> {
    const CHROMIE_TIME: i32 = 45;
    // The original manager can already be handling a hide notification.
    // Consume the interaction without emitting a second hide event (R88h167).
    sim_mut(state)?
        .gameplay
        .active_player_interactions
        .remove(&CHROMIE_TIME);
    Ok(0)
}

fn get_chromie_time_expansion_option(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let campaign = sim(state)?
        .gameplay
        .chromie_campaigns
        .iter()
        .find(|c| c.id == id)
        .cloned();
    lua_values!(
        state,
        campaign
            .as_ref()
            .map_or(Val::Nil, |c| campaign_table(state, c))
    )
}

fn get_chromie_time_expansion_options(state: &mut LuaState) -> LuaResult<u32> {
    let campaigns = sim(state)?.gameplay.chromie_campaigns.clone();
    lua_values!(
        state,
        lua_array!(state, campaign in campaigns.iter() => campaign_table(state, campaign)),
    )
}

fn select_chromie_time_option(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut sim = sim_mut(state)?;
    // INFERRED: accept only a supplied, selectable campaign. No level, quest, or
    // world-state transition is implied by this local catalogue observation.
    if sim.gameplay.chromie_time_eligible
        && sim
            .gameplay
            .chromie_campaigns
            .iter()
            .any(|c| c.id == id && !c.completed && !c.already_on)
    {
        for campaign in &mut sim.gameplay.chromie_campaigns {
            campaign.already_on = campaign.id == id;
        }
    }
    Ok(0)
}

fn campaign_table(state: &mut LuaState, campaign: &ChromieCampaign) -> Val {
    let table = create_table(state);
    for (key, text) in [
        ("name", &campaign.name),
        ("description", &campaign.description),
        ("mapAtlas", &campaign.map_atlas),
        ("previewAtlas", &campaign.preview_atlas),
    ] {
        let value = create_string(state, text);
        table_set_static(state, table, key, value);
    }
    for (key, value) in [
        ("id", Val::Num(f64::from(campaign.id))),
        ("sortPriority", Val::Num(campaign.sort_priority)),
        ("completed", Val::Bool(campaign.completed)),
        ("alreadyOn", Val::Bool(campaign.already_on)),
        ("recommended", Val::Bool(campaign.recommended)),
    ] {
        table_set_static(state, table, key, value);
    }
    table
}

c_ns_fns! { install, "C_ChromieTime";
    "CloseUI" => close_ui,
    "GetChromieTimeExpansionOption" => get_chromie_time_expansion_option,
    "GetChromieTimeExpansionOptions" => get_chromie_time_expansion_options,
    "SelectChromieTimeOption" => select_chromie_time_option,
}
