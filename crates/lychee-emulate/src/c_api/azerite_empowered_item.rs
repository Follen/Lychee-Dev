// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_azerite_empowered_item.rs, GPL-3.0-only).
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct AzeriteEmpoweredItemState {
    pub respec_cost: i64,
    pub heart_equipped: bool,
    pub spec_available: BTreeMap<(i32, i32), bool>,
    pub empowered_items: BTreeSet<i32>,
}

c_ns_fns! { install, "C_AzeriteEmpoweredItem";
    "IsAzeriteEmpoweredItemByID" => sim_get!(|h, id: i32| {
        h.gameplay.azerite_empowered.empowered_items.contains(&id)
    }),
    "GetAzeriteEmpoweredItemRespecCost" => sim_get!(|h| h.gameplay.azerite_empowered.respec_cost as f64),
    "IsHeartOfAzerothEquipped" => sim_get!(|h| h.gameplay.azerite_empowered.heart_equipped),
    "IsPowerAvailableForSpec" => sim_get!(|h, power_id: i32, spec_id: i32| {
        h.gameplay
            .azerite_empowered
            .spec_available
            .get(&(power_id, spec_id))
            .copied()
            .unwrap_or(true)
    }),
}
