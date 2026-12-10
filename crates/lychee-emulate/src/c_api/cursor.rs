// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_cursor.rs, GPL-3.0-only).
use crate::lua_api::{
    globals::cursor::{Cursor, ItemOrigin},
    methods::{borrow_state, create_table_with_fields},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(s, "C_Cursor", &[("GetCursorItem", get_cursor_item)])
}
fn get_cursor_item(state: &mut LuaState) -> LuaResult<u32> {
    let origin = match &borrow_state(state)?.gameplay.cursor {
        Some(Cursor::Item { origin, .. }) => Some(origin.clone()),
        _ => None,
    };
    let location = match origin {
        Some(ItemOrigin::Bag { bag, slot }) => create_table_with_fields(
            state,
            &[
                ("bagID", Val::Num(bag.into())),
                ("slotIndex", Val::Num(slot.into())),
            ],
        ),
        Some(ItemOrigin::Equipped { slot }) => {
            create_table_with_fields(state, &[("equipmentSlotIndex", Val::Num(slot.into()))])
        }
        _ => {
            state.push(Val::Nil);
            return Ok(1);
        }
    };
    attach_item_location_mixin(state, location);
    state.push(location);
    Ok(1)
}

/// Copy `ItemLocationMixin`'s methods (`IsBagAndSlot`, `IsEquipmentSlot`,
/// `GetBagAndSlot`, `GetEquipmentSlot`, `IsEqualTo`, etc.) onto the location
/// table so the addon can call `loc:IsEquipmentSlot()` directly. Mirrors
/// what the Lua `Mixin(t, ItemLocationMixin)` helper does. Silently skips
/// when the mixin global hasn't been loaded yet — the data fields still
/// satisfy direct field reads.
fn attach_item_location_mixin(state: &mut LuaState, location: Val) {
    let Val::Table(target_ref) = location else {
        return;
    };
    let Val::Table(mixin_ref) = state.get_global_val("ItemLocationMixin") else {
        return;
    };
    let entries = match state.gc.tables.get(mixin_ref) {
        Some(table) => table.hash_entries(),
        None => return,
    };
    for (key, value) in entries {
        if let Some(target) = state.gc.tables.get_mut(target_ref) {
            let _ = target.raw_set(key, value, &state.gc.string_arena);
        }
    }
    state.gc.barrier_back(target_ref);
}
