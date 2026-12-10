use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Legacy {
    pub points: u32,
    pub name: String,
    pub renown: u32,
    pub max_level: u32,
    pub texture_kit: String,
    pub levels: BTreeMap<u32, Level>,
}
#[derive(Default)]
pub struct Level {
    pub locked: bool,
    pub milestone: bool,
    pub capstone: bool,
    pub rewards: Vec<Reward>,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reward {
    #[serde(rename = "itemID")]
    pub item_id: Option<u32>,
    pub icon: Option<u32>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub reward_type: Option<u32>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        s,
        "C_LegacySystem",
        &[
            ("GetCurrentLegacyPoints", |s| {
                let n = sim(s)?.gameplay.legacy.points;
                n.into_stack(s)
            }),
            ("GetLegacyRewardTrackData", |s| {
                let h = sim(s)?;
                let l = &h.gameplay.legacy;
                let value = serde_json::json!({"name":l.name,"renownLevel":l.renown,"maxLevel":l.max_level,"textureKit":l.texture_kit});
                drop(h);
                json_to_lua_value(s, value).into_stack(s)
            }),
            ("GetLegacyRewardTrackLevels", |s| {
                let rows:Vec<_>=sim(s)?.gameplay.legacy.levels.iter().map(|(i,r)|serde_json::json!({"level":i,"locked":r.locked,"isMilestone":r.milestone,"isCapstone":r.capstone})).collect();
                json_to_lua_value(s, rows.into()).into_stack(s)
            }),
            ("GetLegacyRewardTrackRewardsForLevel", |s| {
                let id = u32::from_stack(s, 1)?;
                let h = sim(s)?;
                let rows = serde_json::json!(
                    h.gameplay
                        .legacy
                        .levels
                        .get(&id)
                        .map(|r| r.rewards.as_slice())
                        .unwrap_or_default()
                );
                drop(h);
                json_to_lua_value(s, rows).into_stack(s)
            }),
        ],
    )
}
