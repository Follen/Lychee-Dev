// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).

mod comparison;
use crate::{
    DataLookup, ItemTooltipQuery,
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if sim(s)?.profile.source_family.is_mainline_family() {
        comparison::install(s)?;
        super::register_namespace(
            s,
            "C_TooltipInfo",
            &[
                ("GetItemByID", |s| {
                    let id = u32::from_stack(s, 1)?;
                    publish(s, ItemTooltipQuery::Item(id))
                }),
                ("GetToyByItemID", |s| {
                    let id = u32::from_stack(s, 1)?;
                    publish(s, ItemTooltipQuery::Toy(id))
                }),
                ("GetHeirloomByItemID", |s| {
                    let id = u32::from_stack(s, 1)?;
                    publish(s, ItemTooltipQuery::Heirloom(id))
                }),
                ("GetBagItem", bag_item),
                ("GetInventoryItem", inventory_item),
                ("GetTradeSkillItem", trade_skill),
            ],
        )?;
    }
    Ok(())
}
fn publish(state: &mut LuaState, query: ItemTooltipQuery) -> LuaResult<u32> {
    let lookup = sim(state)?.data_provider.item_tooltip(query);
    let DataLookup::Found { value, .. } = lookup else {
        return Ok(0);
    };
    let mut tooltip = serde_json::json!({"type":0,"lines":value.lines.into_iter().map(|(left,right)| {
        let mut line=serde_json::json!({"type":0,"leftText":left});
        if let Some(right)=right{line["rightText"]=right.into();}line
    }).collect::<Vec<_>>()});
    if let ItemTooltipQuery::Item(id) = query {
        tooltip["id"] = id.into();
    }
    if let Some(link) = value.link {
        tooltip["hyperlink"] = link.into();
    }
    json_to_lua_value(state, tooltip).into_stack(state)
}
fn trade_skill(s: &mut LuaState) -> LuaResult<u32> {
    let recipe = u32::from_stack(s, 1)?;
    let reagent = Option::<u32>::from_stack(s, 2)?;
    publish(s, ItemTooltipQuery::TradeSkill { recipe, reagent })
}
fn bag_item(s: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(s, 1)?;
    let slot = u32::from_stack(s, 2)?;
    let id = sim(s)?
        .bags
        .get(&bag)
        .and_then(|b| b.get(slot.checked_sub(1)? as usize))
        .and_then(|r| r.map(|v| v.0));
    match id {
        Some(id) => publish(s, ItemTooltipQuery::Item(id)),
        None => Val::Nil.into_stack(s),
    }
}
fn inventory_item(s: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(s, 1)?;
    let slot = u32::from_stack(s, 2)?;
    let id = sim(s)?
        .equipment
        .get(&unit)
        .and_then(|items| items.get(&slot))
        .copied();
    match id {
        Some(id) => publish(s, ItemTooltipQuery::Item(id)),
        None => Val::Nil.into_stack(s),
    }
}
