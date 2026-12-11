// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).

use crate::c_api::source_family;
mod comparison;
use crate::{
    DataLookup, ItemTooltipQuery,
    bridge::IntoStack,
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if source_family(s)?.is_mainline_family() {
        comparison::install(s)?;
        c_ns!(s, "C_TooltipInfo", {
            "GetItemByID" => lua_call!(|s, id: u32| publish(s, ItemTooltipQuery::Item(id))),
            "GetToyByItemID" => lua_call!(|s, id: u32| publish(s, ItemTooltipQuery::Toy(id))),
            "GetHeirloomByItemID" => lua_call!(|s, id: u32| publish(s, ItemTooltipQuery::Heirloom(id))),
            "GetBagItem" => bag_item,
            "GetInventoryItem" => inventory_item,
            "GetTradeSkillItem" => lua_call!(|s, recipe: u32, reagent: Option<u32>| {
                publish(s, ItemTooltipQuery::TradeSkill { recipe, reagent })
            }),
            "GetUnit" => unit_tooltip,
            "GetSpellByID" => spell_by_id,
            "GetHyperlink" => hyperlink_tooltip,
        })?;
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
fn bag_item(s: &mut LuaState) -> LuaResult<u32> {
    lua_args!(s; bag: i32, slot: u32);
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
    lua_args!(s; unit: String, slot: u32);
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
fn unit_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let unit = crate::lua_api::methods::val_to_string(s, crate::bridge::stack_val(s, 1))
        .unwrap_or_default();
    let info = sim(s)?.world.units.get(&unit).cloned();
    let Some(u) = info else { return Ok(0) };
    let tooltip = serde_json::json!({
        "type": 2,
        "guid": u.guid,
        "lines": [
            { "type": 0, "leftText": u.name },
            { "type": 0, "leftText": format!("Level {} {}", u.level, u.class_file) },
        ],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}
fn spell_by_id(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let id = u32::from_stack(s, 1)?;
    let name = match sim(s)?.data_provider.spell_name(id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => return Ok(0),
    };
    let tooltip = serde_json::json!({
        "type": 1,
        "id": id,
        "lines": [{ "type": 0, "leftText": name }],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}
fn hyperlink_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let link = crate::lua_api::methods::val_to_string(s, crate::bridge::stack_val(s, 1))
        .unwrap_or_default();
    if let Some((_, rest)) = link.split_once("item:")
        && let Some(id) = rest
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|d| d.parse::<u32>().ok())
    {
        return publish(s, ItemTooltipQuery::Item(id));
    }
    if let Some((_, rest)) = link.split_once("spell:")
        && let Some(id) = rest
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|d| d.parse::<u32>().ok())
    {
        let name = match sim(s)?.data_provider.spell_name(id) {
            DataLookup::Found { value, .. } => value.to_string(),
            _ => return Ok(0),
        };
        let tooltip = serde_json::json!({
            "type": 1,
            "id": id,
            "hyperlink": link,
            "lines": [{ "type": 0, "leftText": name }],
        });
        return json_to_lua_value(s, tooltip).into_stack(s);
    }
    Ok(0)
}
