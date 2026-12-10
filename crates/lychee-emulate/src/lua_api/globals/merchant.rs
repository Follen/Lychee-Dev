// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/merchant_filter.rs, GPL-3.0-only).
use super::*;
use crate::SimState;
use std::collections::{BTreeMap, BTreeSet};
const FILTER_CLASS: i32 = 2;
#[derive(Default)]
pub struct MerchantFilter {
    pub filter: i32,
    pub traits: BTreeMap<u32, OfferRestrictions>,
}
pub struct OfferRestrictions {
    pub bind_on_equip: bool,
    pub restrict_to_specs: bool,
    pub specs: BTreeSet<u32>,
}
pub(crate) fn visible_merchant_item(sim: &SimState, index: usize) -> Option<&serde_json::Value> {
    let state = &sim.gameplay.merchant;
    let class = crate::c_api::specialization::player_class_id(sim);
    let specs = sim.data_provider.specializations();
    sim.gameplay
        .merchant_items
        .iter()
        .filter(|row| {
            let Some(data) = row
                .get("itemID")
                .and_then(|id| id.as_u64())
                .and_then(|id| state.traits.get(&(id as u32)))
            else {
                return true;
            };
            match state.filter {
                7 => data.bind_on_equip,
                2..=6 if data.restrict_to_specs => {
                    let DataLookup::Found { value, .. } = &specs else {
                        return false;
                    };
                    let mut same_class = value.iter().filter(|s| s.class_id == class);
                    if state.filter == 2 {
                        same_class.any(|s| data.specs.contains(&s.id))
                    } else {
                        same_class
                            .nth((state.filter - 3) as usize)
                            .is_some_and(|s| data.specs.contains(&s.id))
                    }
                }
                _ => true,
            }
        })
        .nth(index)
}
fn get_merchant_filter(state: &mut LuaState) -> LuaResult<u32> {
    let filter = borrow_state(state)?.gameplay.merchant.filter;
    state.push(Val::Num(f64::from(filter)));
    Ok(1)
}

fn set_merchant_filter(state: &mut LuaState) -> LuaResult<u32> {
    let filter = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    borrow_state_mut(state)?.gameplay.merchant.filter = filter;
    Ok(0)
}

fn reset_set_merchant_filter(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.merchant.filter = FILTER_CLASS;
    Ok(0)
}

fn get_merchant_item_id(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let Some(index) = index
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
    else {
        return Ok(0);
    };
    let item_id = {
        let sim = borrow_state(state)?;
        let Some(item_id) = visible_merchant_item(&sim, index)
            .and_then(|row| row.get("itemID"))
            .and_then(|id| id.as_u64())
        else {
            return Ok(0);
        };
        item_id
    };
    state.push(Val::Num(item_id as f64));
    Ok(1)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetRepairAllCost", |s| {
        let h = sim(s)?;
        let i = &h.gameplay.inventory;
        let cost = i
            .repair_costs
            .values()
            .copied()
            .fold(0u64, u64::saturating_add);
        let allowed = i.merchant_open && i.merchant_repairs;
        drop(h);
        (cost, allowed).into_stack(s)
    })?;
    lua.register_function("IsInventoryItemLocked", |s| {
        let slot = u32::from_stack(s, 1)?;
        let locked = sim(s)?
            .gameplay
            .inventory
            .equipped_locked_slots
            .contains(&slot);
        locked.into_stack(s)
    })?;
    lua.register_function("GetCurrencyListSize", |s| {
        let n = sim(s)?.gameplay.inventory.currency_list.len() as u32;
        n.into_stack(s)
    })?;
    for (name, f) in [
        ("GetMerchantFilter", get_merchant_filter as RustFn),
        ("SetMerchantFilter", set_merchant_filter),
        ("ResetSetMerchantFilter", reset_set_merchant_filter),
        ("GetMerchantItemID", get_merchant_item_id),
    ] {
        lua.register_function(name, f)?;
    }
    Ok(())
}
