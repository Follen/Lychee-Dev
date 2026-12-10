use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::BTreeMap;

#[derive(Default, Clone, Copy)]
pub struct PlacementBudget {
    pub spent: Option<i32>,
    pub maximum: Option<i32>,
}
#[derive(Default)]
pub struct Housing {
    pub neighborhood_manager: bool,
    pub room_player_is_in: Option<i32>,
    pub exterior_door_hovered: bool,
    pub base_room: Option<i32>,
    pub base_room_floors: BTreeMap<i32, i32>,
    pub blueprint_export_availability: i32,
    pub blueprint_feature_availability: i32,
    pub blueprint_import_availability: i32,
    pub exterior_decor_hidden: bool,
    pub inspect_mode: super::housing_inspect_mode::InspectModeState,
    pub last_deleted_blueprint_id: Option<String>,
    pub last_exported_blueprint_id: Option<String>,
    pub last_exported_room_blueprint_id: Option<String>,
    pub last_imported_blueprint_code: Option<String>,
    pub last_imported_room_blueprint_code: Option<String>,
    pub last_renamed_blueprint: Option<(String, String)>,
    pub last_requested_blueprint_contents_id: Option<String>,
    pub location: super::housing_neighborhood::LocationState,
    pub precision: super::housing_expert_mode::PrecisionState,
    pub requested_blueprint_collection: bool,
    pub requested_blueprint_context_contents: bool,

    pub inside_owned_house: bool,
    pub inside_owned_plot: bool,
    pub indoor_budget: PlacementBudget,
    pub outdoor_budget: PlacementBudget,
    pub room_budget: PlacementBudget,
    pub occupied_floors: Option<(i32, i32)>,
    pub item_dye_colors: BTreeMap<u32, Vec<i32>>,
    pub catalog: super::housing_catalog::HousingCatalogState,
    pub editor_mode: i32,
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
    if sim(s)?.profile.source_family == crate::SourceFamily::Mainline {
        super::housing_catalog::install(s)?;
        super::dye_color::install(s)?;
        super::register_namespace(
            s,
            "C_HousingLayout",
            &[
                ("GetRoomPlacementBudget", |s| {
                    let v = sim(s)?.gameplay.housing.room_budget.maximum;
                    v.into_stack(s)
                }),
                ("GetSpentPlacementBudget", |s| {
                    let v = sim(s)?.gameplay.housing.room_budget.spent;
                    v.into_stack(s)
                }),
                ("GetHighestOccupiedFloorIndex", |s| {
                    let v = sim(s)?.gameplay.housing.occupied_floors.map(|(_, hi)| hi);
                    v.into_stack(s)
                }),
                ("GetLowestOccupiedFloorIndex", |s| {
                    let v = sim(s)?.gameplay.housing.occupied_floors.map(|(lo, _)| lo);
                    v.into_stack(s)
                }),
            ],
        )?;
        super::register_namespace(
            s,
            "C_HousingDecor",
            &[
                ("GetMaxPlacementBudget", |s| {
                    let v = placement_budget(&sim(s)?.gameplay.housing).maximum;
                    v.into_stack(s)
                }),
                ("GetSpentPlacementBudget", |s| {
                    let v = placement_budget(&sim(s)?.gameplay.housing).spent;
                    v.into_stack(s)
                }),
            ],
        )?;
    }
    super::register_namespace(
        s,
        "C_HouseEditor",
        &[
            ("GetActiveHouseEditorMode", |s| {
                let mode = sim(s)?.gameplay.housing.editor_mode;
                mode.into_stack(s)
            }),
            ("IsHouseEditorActive", |s| {
                let active = sim(s)?.gameplay.housing.editor_mode != 0;
                active.into_stack(s)
            }),
        ],
    )?;
    super::register_namespace(
        s,
        "C_Housing",
        &[
            ("IsInsideOwnedHouse", |s| {
                let v = sim(s)?.gameplay.housing.inside_owned_house;
                v.into_stack(s)
            }),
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

fn placement_budget(h: &Housing) -> PlacementBudget {
    if h.inside_owned_house {
        h.indoor_budget
    } else if h.inside_owned_plot {
        h.outdoor_budget
    } else {
        PlacementBudget::default()
    }
}
