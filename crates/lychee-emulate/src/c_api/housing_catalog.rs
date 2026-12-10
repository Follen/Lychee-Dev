// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_housing, GPL-3.0-only).
use crate::lua_api::methods::{borrow_state, borrow_state_mut};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;

mod categories;
mod input;
mod pending;
mod queries;
mod snapshot;

#[derive(Default)]
pub struct HousingCatalogState {
    pub entries: BTreeMap<HousingCatalogEntryID, HousingCatalogEntryRecord>,
    pub presentations: BTreeMap<HousingCatalogEntryID, HousingCatalogEntryPresentation>,
    pub variants: BTreeMap<HousingCatalogEntryVariantID, HousingCatalogVariantRecord>,
    pub categories: BTreeMap<i32, HousingCatalogCategoryRecord>,
    pub subcategories: BTreeMap<i32, HousingCatalogSubcategoryRecord>,
    pub pending: Option<HousingCatalogEntryVariantID>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_HousingCatalog",
        &[
            ("GetCatalogCategoryInfo", categories::category_info),
            ("GetCatalogSubcategoryInfo", categories::subcategory_info),
            ("GetCatalogEntryInfo", queries::entry_info),
            ("GetCatalogEntryInfoByItem", queries::entry_info_by_item),
            (
                "GetCatalogEntryInfoByRecordID",
                queries::entry_info_by_record_id,
            ),
            ("GetCatalogEntryVariantInfo", queries::variant_info),
            ("GetAllVariantInfosForEntry", queries::variant_infos),
            (
                "GetDestroyableInstanceCount",
                queries::destroyable_instance_count,
            ),
        ],
    )?;
    super::register_namespace(
        s,
        "C_HousingBasicMode",
        &[
            ("StartPlacingNewDecor", |s| {
                let id = pending::read_variant_id(s)?;
                let mut host = borrow_state_mut(s)?;
                let catalog = &mut host.gameplay.housing.catalog;
                if catalog.variants.get(&id).is_some_and(|r| r.num_stored > 0) {
                    catalog.pending = Some(id);
                }
                Ok(0)
            }),
            ("CancelActiveEditing", |s| {
                borrow_state_mut(s)?.gameplay.housing.catalog.pending = None;
                Ok(0)
            }),
            ("IsPlacingNewDecor", |s| {
                let pending = borrow_state(s)?.gameplay.housing.catalog.pending.is_some();
                s.push(Val::Bool(pending));
                Ok(1)
            }),
        ],
    )
}
/// Base catalog identity; never synthesize a variant identifier for this key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HousingCatalogEntryID {
    pub record_id: i32,
    pub entry_type: i32,
}

/// Full stack identity from HousingCatalogConstantsDocumentation.lua.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HousingCatalogEntryVariantID {
    pub record_id: i32,
    pub entry_type: i32,
    pub variant_identifier: i32,
}

/// Only explicitly supplied base fields needed by this bounded fixture slice.
/// Other entry metadata remains unmodeled; aggregates are explicit, never variant sums.
#[derive(Clone, Debug)]
pub struct HousingCatalogEntryRecord {
    pub item_id: Option<i32>,
    pub name: String,
    pub is_unique_trophy: bool,
    /// Nonnegative explicit total across variants, excluding unredeemed instances.
    /// None marks a simulator data gap, not a native nil/default contract.
    pub total_num_stored: Option<u32>,
    /// Explicit unredeemed storage instances, not included in total_num_stored.
    /// None marks missing host data, not a native nil/default contract.
    pub remaining_redeemable: Option<u32>,
    /// Nonnegative explicit total across houses, plots and variants; not pending placement.
    /// None marks a simulator data gap, not a native nil/default contract.
    pub total_num_placed: Option<u32>,
}

/// HousingCatalogUIDocumentation.lua:537–566 declares these presentation fields.
#[derive(Clone, Debug)]
pub struct HousingCatalogEntryPresentation {
    pub icon_texture: i32,
    pub placement_cost: u32,
    pub first_acquisition_bonus: u32,
    pub source_text: String,
    pub can_customize: bool,
}

/// Stored instances are not a destroyability decision.
#[derive(Clone, Debug)]
pub struct HousingCatalogVariantRecord {
    pub num_stored: i32,
    /// Explicit storage-limit-counting destroyable instances; independent of num_stored.
    pub destroyable_instance_count: i32,
    pub dye_slots: Vec<HousingDecorDyeSlot>,
}

#[derive(Clone, Debug)]
pub struct HousingDecorDyeSlot {
    pub id: i32,
    pub dye_color_category_id: i32,
    pub order_index: i32,
    pub channel: i32,
    pub dye_color_id: Option<i32>,
    pub dye_color_name: Option<String>,
}

/// Category identity is the map key; ownership is an explicit input, not a variant sum.
#[derive(Clone, Debug)]
pub struct HousingCatalogCategoryRecord {
    pub order_index: i32,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub subcategory_ids: Vec<i32>,
    pub any_stored_entries: bool,
    /// Explicit host associations; empty means no known editor-mode association.
    pub editor_mode_contexts: Vec<i32>,
}

/// Subcategory identity is the map key; parent identity does not alias a category record.
#[derive(Clone, Debug)]
pub struct HousingCatalogSubcategoryRecord {
    pub order_index: i32,
    pub parent_category_id: i32,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub any_stored_entries: bool,
    /// Explicit host associations; empty means no known editor-mode association.
    pub editor_mode_contexts: Vec<i32>,
}
