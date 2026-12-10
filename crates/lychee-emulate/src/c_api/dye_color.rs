// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_dye_color.rs, GPL-3.0-only).
use crate::{
    bridge::stack_val,
    lua_api::{
        methods::{create_table, table_get_static},
        sim,
    },
};
use lychee_lua_vm::{
    LuaResult, Val,
    table_security::{TableAccess, check_table_access},
    vm::state::LuaState,
};

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_DyeColor",
        &[
            ("GetDyeColorsForItem", |s| {
                let id = super::item::item_id(s);
                push_colors(s, id)
            }),
            ("GetDyeColorsForItemLocation", |s| {
                let location = stack_val(s, 1);
                let Val::Table(reference) = location else {
                    return push_colors(s, None);
                };
                check_table_access(s, reference, None, TableAccess::Index)?;
                let eq = table_get_static(s, location, "equipmentSlotIndex").as_number();
                let bag = table_get_static(s, location, "bagID").as_number();
                let slot = table_get_static(s, location, "slotIndex").as_number();
                let state = sim(s)?;
                let id = if let Some(eq) = eq {
                    state
                        .equipment
                        .get("player")
                        .and_then(|items| items.get(&(eq as u32)))
                        .copied()
                } else {
                    bag.zip(slot).and_then(|(bag, slot)| {
                        state
                            .bags
                            .get(&(bag as i32))?
                            .get((slot as usize).checked_sub(1)?)?
                            .as_ref()
                            .map(|item| item.0)
                    })
                };
                drop(state);
                push_colors(s, id)
            }),
        ],
    )
}
fn push_colors(s: &mut LuaState, id: Option<u32>) -> LuaResult<u32> {
    let colors = id
        .and_then(|id| {
            sim(s)
                .ok()?
                .gameplay
                .housing
                .item_dye_colors
                .get(&id)
                .cloned()
        })
        .unwrap_or_default();
    let out = create_table(s);
    for (i, color) in colors.into_iter().enumerate() {
        super::set_table_array(s, out, i as i64 + 1, Val::Num(color.into()));
    }
    s.push(out);
    Ok(1)
}
