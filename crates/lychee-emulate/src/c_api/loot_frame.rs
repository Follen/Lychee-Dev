// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_loot.rs, GPL-3.0-only).
use crate::lua_api::{frame::event, sim, sim_mut};
use lychee_lua_vm::Val;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
fn auto_loot(s: &mut LuaState) -> LuaResult<u32> {
    let slots = sim(s)?
        .gameplay
        .pending_loot
        .as_ref()
        .map(Vec::len)
        .unwrap_or_default();
    for slot in 0..slots {
        let bag_id = {
            let mut host = sim_mut(s)?;
            let Some(item) = host
                .gameplay
                .pending_loot
                .as_ref()
                .and_then(|loot| loot.get(slot))
                .copied()
                .flatten()
            else {
                continue;
            };
            let Some((bag, index, empty)) = host
                .bags
                .iter_mut()
                .filter(|(id, _)| (0..=4).contains(*id))
                .find_map(|(id, slots)| {
                    slots
                        .iter_mut()
                        .enumerate()
                        .find(|(_, place)| place.is_none())
                        .map(|(index, place)| (*id, index, place))
                })
            else {
                break;
            };
            *empty = Some(item);
            host.gameplay
                .new_bag_items
                .insert((bag, index as i32 + 1), item.0);
            host.gameplay.pending_loot.as_mut().unwrap()[slot] = None;
            bag
        };
        event(s, "LOOT_SLOT_CLEARED", &[Val::Num((slot + 1) as f64)])?;
        event(s, "BAG_UPDATE", &[Val::Num(bag_id.into())])?;
    }
    let closed = sim(s)?
        .gameplay
        .pending_loot
        .as_ref()
        .is_some_and(|loot| loot.iter().all(Option::is_none));
    if closed {
        sim_mut(s)?.gameplay.pending_loot = None;
        event(s, "LOOT_CLOSED", &[])?;
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_LootFrame", &[("TryAutoLoot", auto_loot)])
}
