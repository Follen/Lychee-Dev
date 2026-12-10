// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (task_quest, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
pub struct Tasks {
    pub map_ids: BTreeMap<u32, u32>,
    pub pins: BTreeMap<u32, Vec<serde_json::Value>>,
    pub threats: Vec<u32>,
    pub distances: BTreeMap<u32, (f64, bool)>,
    pub pending_rewards: BTreeSet<u32>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_TaskQuest",
        &[
            ("GetThreatQuests", |s| {
                let ids = sim(s)?.gameplay.tasks.threats.clone();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("GetQuestZoneID", zone),
            ("RequestPreloadRewardData", |s| {
                let id = u32::from_stack(s, 1)?;
                if matches!(
                    sim(s)?.data_provider.quest_exists(id),
                    DataLookup::Found { .. }
                ) {
                    sim_mut(s)?.gameplay.tasks.pending_rewards.remove(&id);
                }
                Ok(0)
            }),
        ],
    )?;
    crate::c_api::register_namespace(
        s,
        "C_QuestLog",
        &[("GetDistanceSqToQuest", |s| {
            let id = u32::from_stack(s, 1)?;
            let distance = sim(s)?.gameplay.tasks.distances.get(&id).copied();
            if let Some(distance) = distance {
                distance.into_stack(s)
            } else {
                Ok(0)
            }
        })],
    )
}
fn zone(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let sim = sim(s)?;
    let zone = sim.gameplay.tasks.map_ids.get(&id).copied().or_else(|| {
        match sim.data_provider.quest_ui_map(id) {
            DataLookup::Found { value, .. } => Some(value),
            _ => None,
        }
    });
    drop(sim);
    if let Some(zone) = zone {
        zone.into_stack(s)
    } else {
        Ok(0)
    }
}
