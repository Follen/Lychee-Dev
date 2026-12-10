use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Housing {
    pub enabled: bool,
    pub inside: bool,
    pub on_plot: bool,
    pub access: bool,
    pub tracked_house: Option<String>,
    pub favor: BTreeMap<String, (u32, u32, u32)>,
    pub thresholds: BTreeMap<u32, u32>,
    pub max_level: u32,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        s,
        "C_Housing",
        &[
            ("IsInsideHouseOrPlot", |s| {
                let h = sim(s)?;
                let v = h.gameplay.housing.inside || h.gameplay.housing.on_plot;
                drop(h);
                v.into_stack(s)
            }),
            ("IsInsideHouse", |s| {
                let v = sim(s)?.gameplay.housing.inside;
                v.into_stack(s)
            }),
            ("IsHousingServiceEnabled", |s| {
                let enabled = sim(s)?.gameplay.housing.enabled;
                enabled.into_stack(s)
            }),
            ("HasHousingExpansionAccess", |s| {
                let enabled = sim(s)?.gameplay.housing.access;
                enabled.into_stack(s)
            }),
            ("GetTrackedHouseGuid", |s| {
                let id = sim(s)?.gameplay.housing.tracked_house.clone();
                id.into_stack(s)
            }),
            ("GetMaxHouseLevel", |s| {
                let level = sim(s)?.gameplay.housing.max_level;
                level.into_stack(s)
            }),
            ("GetHouseLevelFavorForLevel", |s| {
                let level = u32::from_stack(s, 1)?;
                let n = sim(s)?
                    .gameplay
                    .housing
                    .thresholds
                    .get(&level)
                    .copied()
                    .unwrap_or_default();
                n.into_stack(s)
            }),
            ("GetCurrentHouseLevelFavor", |s| {
                let id = Option::<String>::from_stack(s, 1)?;
                let h = sim(s)?;
                let value = id
                    .and_then(|id| h.gameplay.housing.favor.get(&id).copied())
                    .unwrap_or_default();
                drop(h);
                value.into_stack(s)
            }),
        ],
    )
}
