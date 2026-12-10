// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_loot_journal.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{
    create_string, create_table, create_table_with_fields, table_set_num,
};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct ItemSetCatalog {
    pub sets: Vec<ItemSet>,
}

#[derive(Clone, Debug, Default)]
pub struct ItemSet {
    pub set_id: u32,
    pub name: String,
    pub item_level: u32,
    pub class_id: Option<u32>,
    pub spec_id: Option<u32>,
    pub items: Vec<ItemSetItem>,
}

#[derive(Clone, Debug)]
pub struct ItemSetItem {
    pub item_id: u32,
    pub icon: u32,
    pub slot: u32,
    pub inv_type: u32,
}

fn get_item_sets(state: &mut LuaState) -> LuaResult<u32> {
    let class_id = Option::<u32>::from_stack(state, 1)?;
    let spec_id = Option::<u32>::from_stack(state, 2)?;
    let catalog = sim(state)?.gameplay.item_set_catalog.clone();
    let rows = catalog
        .sets
        .iter()
        .filter(|set| matches_filter(set, class_id, spec_id))
        .map(|set| item_set_table(state, set))
        .collect::<Vec<_>>();
    push_sequence(state, rows)
}

fn matches_filter(set: &ItemSet, class_id: Option<u32>, spec_id: Option<u32>) -> bool {
    // Both original ClassMenu variants use zero for an unspecified filter.
    class_id.is_none_or(|value| value == 0 || set.class_id == Some(value))
        && spec_id.is_none_or(|value| value == 0 || set.spec_id == Some(value))
}

fn get_item_set_items(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = u32::from_stack(state, 1)?;
    let catalog = sim(state)?.gameplay.item_set_catalog.clone();
    let items = catalog
        .sets
        .iter()
        .find(|set| set.set_id == set_id)
        .map_or_else(Vec::new, |set| {
            set.items
                .iter()
                .map(|item| item_table(state, item))
                .collect()
        });
    push_sequence(state, items)
}

fn item_set_table(state: &mut LuaState, set: &ItemSet) -> Val {
    let name = create_string(state, &set.name);
    create_table_with_fields(
        state,
        &[
            ("setID", number(set.set_id)),
            ("name", name),
            ("itemLevel", number(set.item_level)),
        ],
    )
}

fn item_table(state: &mut LuaState, item: &ItemSetItem) -> Val {
    create_table_with_fields(
        state,
        &[
            ("itemID", number(item.item_id)),
            ("icon", number(item.icon)),
            ("invType", number(item.inv_type)),
        ],
    )
}

fn push_sequence(state: &mut LuaState, rows: Vec<Val>) -> LuaResult<u32> {
    let sequence = create_table(state);
    let Val::Table(table) = sequence else {
        unreachable!("create_table must return a table");
    };
    for (index, row) in rows.into_iter().enumerate() {
        table_set_num(state, table, (index + 1) as f64, row);
    }
    state.push(sequence);
    Ok(1)
}

fn number(value: u32) -> Val {
    Val::Num(f64::from(value))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_LootJournal",
        &[
            ("GetItemSets", get_item_sets),
            ("GetItemSetItems", get_item_set_items),
        ],
    )
}
