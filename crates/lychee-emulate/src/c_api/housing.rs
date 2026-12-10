use crate::lua_api::sim;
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
        c_ns!(s, "C_HousingLayout", {
            "GetRoomPlacementBudget" => sim_get!(|h| h.gameplay.housing.room_budget.maximum),
            "GetSpentPlacementBudget" => sim_get!(|h| h.gameplay.housing.room_budget.spent),
            "GetHighestOccupiedFloorIndex" => sim_get!(|h| {
                h.gameplay.housing.occupied_floors.map(|(_, hi)| hi)
            }),
            "GetLowestOccupiedFloorIndex" => sim_get!(|h| {
                h.gameplay.housing.occupied_floors.map(|(lo, _)| lo)
            }),
        })?;
        c_ns!(s, "C_HousingDecor", {
            "GetMaxPlacementBudget" => sim_get!(|h| placement_budget(&h.gameplay.housing).maximum),
            "GetSpentPlacementBudget" => sim_get!(|h| placement_budget(&h.gameplay.housing).spent),
        })?;
    }
    c_ns!(s, "C_HouseEditor", {
        "GetActiveHouseEditorMode" => sim_get!(|h| h.gameplay.housing.editor_mode),
        "IsHouseEditorActive" => sim_get!(|h| h.gameplay.housing.editor_mode != 0),
    })?;
    c_ns!(s, "C_Housing", {
        "IsInsideOwnedHouse" => sim_get!(|h| h.gameplay.housing.inside_owned_house),
        "IsInsideHouseOrPlot" => sim_get!(|h| h.gameplay.housing.inside || h.gameplay.housing.on_plot),
        "IsInsideHouse" => sim_get!(|h| h.gameplay.housing.inside),
        "IsHousingServiceEnabled" => sim_get!(|h| h.gameplay.housing.enabled),
        "HasHousingExpansionAccess" => sim_get!(|h| h.gameplay.housing.access),
        "GetTrackedHouseGuid" => sim_get!(|h| h.gameplay.housing.tracked_house.clone()),
        "GetMaxHouseLevel" => sim_get!(|h| h.gameplay.housing.max_level),
        "GetHouseLevelFavorForLevel" => sim_get!(|h, level: u32| {
            h.gameplay
                .housing
                .thresholds
                .get(&level)
                .copied()
                .unwrap_or_default()
        }),
        "GetCurrentHouseLevelFavor" => sim_get!(|h, id: Option<String>| {
            id.and_then(|id| h.gameplay.housing.favor.get(&id).copied())
                .unwrap_or_default()
        }),
    })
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
