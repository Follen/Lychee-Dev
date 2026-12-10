// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (world_loot_object, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val, table_set_rust_fn_static};
use crate::lua_api::methods::{borrow_state, borrow_state_mut, create_table_with_fields};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
#[derive(Clone, Default, Debug, PartialEq)]
pub struct WorldLootObject {
    pub unit_token: String,
    pub inventory_type: i32,
    pub at_max_quality: bool,
    pub is_upgrade: bool,
    pub distance_squared: f64,
    pub in_range: bool,
}

#[derive(Default)]
pub struct WorldLootObjects {
    pub objects: BTreeMap<String, WorldLootObject>,
    pub clicks: Vec<(String, bool)>,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    table_set_rust_fn_static(state, state.global, "WorldLootObjectExists", object_exists)?;
    super::register_namespace(
        state,
        "C_WorldLootObject",
        &[
            ("DoesSlotMatchInventoryType", slot_matches),
            ("GetWorldLootObjectDistanceSquared", distance),
            ("GetWorldLootObjectInfo", info),
            ("GetWorldLootObjectInfoByGUID", info_guid),
            ("IsWorldLootObject", is_object),
            ("IsWorldLootObjectByGUID", is_object_guid),
            ("IsWorldLootObjectInRange", in_range),
            ("OnWorldLootObjectClick", click),
        ],
    )
}
fn by_unit<'a>(store: &'a WorldLootObjects, unit: &str) -> Option<&'a WorldLootObject> {
    store.objects.values().find(|obj| obj.unit_token == unit)
}
fn slot_matches(state: &mut LuaState) -> LuaResult<u32> {
    let slot = i32::from_stack(state, 1)?;
    let inventory = i32::from_stack(state, 2)?;
    let matches = matches!((slot, inventory), (212 | 213, 31) | (216 | 217, 32));
    state.push(Val::Bool(matches));
    Ok(1)
}
fn distance(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let value = by_unit(&borrow_state(state)?.gameplay.world_loot_objects, &unit)
        .map(|o| o.distance_squared);
    state.push(value.map_or(Val::Nil, Val::Num));
    Ok(1)
}
fn push_info(state: &mut LuaState, obj: Option<WorldLootObject>) -> LuaResult<u32> {
    if let Some(obj) = obj {
        let table = create_table_with_fields(
            state,
            &[
                ("inventoryType", Val::Num(obj.inventory_type as f64)),
                ("atMaxQuality", Val::Bool(obj.at_max_quality)),
                ("isUpgrade", Val::Bool(obj.is_upgrade)),
            ],
        );
        state.push(table);
        Ok(1)
    } else {
        Ok(0)
    }
}
fn info(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let obj = by_unit(&borrow_state(state)?.gameplay.world_loot_objects, &unit).cloned();
    push_info(state, obj)
}
fn info_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let obj = borrow_state(state)?
        .gameplay
        .world_loot_objects
        .objects
        .get(&guid)
        .cloned();
    push_info(state, obj)
}
fn object_exists(state: &mut LuaState) -> LuaResult<u32> {
    if matches!(stack_val(state, 1), Val::Nil) {
        state.push(Val::Bool(false));
        return Ok(1);
    }
    is_object(state)
}

fn is_object(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let found = by_unit(&borrow_state(state)?.gameplay.world_loot_objects, &unit).is_some();
    state.push(Val::Bool(found));
    Ok(1)
}
fn is_object_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let found = borrow_state(state)?
        .gameplay
        .world_loot_objects
        .objects
        .contains_key(&guid);
    state.push(Val::Bool(found));
    Ok(1)
}
fn in_range(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let found = by_unit(&borrow_state(state)?.gameplay.world_loot_objects, &unit)
        .is_some_and(|o| o.in_range);
    state.push(Val::Bool(found));
    Ok(1)
}
fn click(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let Val::Bool(left) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "OnWorldLootObjectClick requires a boolean isLeftClick",
        ));
    };
    borrow_state_mut(state)?
        .gameplay
        .world_loot_objects
        .clicks
        .push((unit, left));
    Ok(0)
}
