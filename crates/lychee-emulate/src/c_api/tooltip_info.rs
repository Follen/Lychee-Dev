// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).

use crate::c_api::source_family;
mod comparison;
mod extended;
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
            "GetUnitAura" => |s| unit_aura_tooltip(s, None),
            "GetUnitBuff" => |s| unit_aura_tooltip(s, Some(true)),
            "GetUnitDebuff" => |s| unit_aura_tooltip(s, Some(false)),
            "GetUnitBuffByAuraInstanceID" => |s| unit_aura_by_id_tooltip(s, Some(true)),
            "GetUnitDebuffByAuraInstanceID" => |s| unit_aura_by_id_tooltip(s, Some(false)),
            "GetAction" => action_tooltip,
            "GetCurrencyByID" => currency_tooltip,
            "GetEquipmentSet" => equipment_set_tooltip,
            "GetSpellByID" => spell_by_id,
            "GetHyperlink" => hyperlink_tooltip,
        })?;
        extended::install(s)?;
    }
    if matches!(
        sim(s)?.profile.channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Beta
            | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(s, "C_TooltipInfo", {
            "GetMawBuff" => maw_buff_tooltip,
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

fn aura_to_tooltip(s: &mut LuaState, aura: &crate::AuraRecord) -> LuaResult<u32> {
    let (secret_all, secret_id, secret_name) = {
        let h = sim(s)?;
        if h.profile.caps.secret_values_12_0 {
            let all = crate::c_api::unit_auras::aura_is_secret(&h, aura.spell_id);
            let id = all || aura.secret_fields.iter().any(|f| f == "spellId");
            let name = all || aura.secret_fields.iter().any(|f| f == "name");
            (all, id, name)
        } else {
            (false, false, false)
        }
    };
    if !secret_all && !secret_id && !secret_name {
        let tooltip = serde_json::json!({
            "type": 7,
            "id": aura.spell_id,
            "lines": [
                { "type": 0, "leftText": aura.name },
            ],
        });
        return json_to_lua_value(s, tooltip).into_stack(s);
    }
    let name_val = crate::lua_api::methods::create_string(s, &aura.name);
    let name_val = if secret_name {
        lychee_lua_vm::table_security::wrap_secret(s, name_val)?
    } else {
        name_val
    };
    let line = lua_obj!(s, {
        "type" => 0_u32,
        "leftText" => name_val,
    });
    let lines = lua_array!(s, v in [line] => v);
    let id_val = Val::Num(f64::from(aura.spell_id));
    let id_val = if secret_id {
        lychee_lua_vm::table_security::wrap_secret(s, id_val)?
    } else {
        id_val
    };
    lua_obj!(s, {
        "type" => 7_u32,
        "id" => id_val,
        "lines" => lines,
    })
    .into_stack(s)
}

fn unit_aura_tooltip(s: &mut LuaState, force_helpful: Option<bool>) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let unit = crate::lua_api::methods::val_to_string(s, crate::bridge::stack_val(s, 1))
        .unwrap_or_default();
    let idx = usize::try_from(i32::from_stack(s, 2)?.saturating_sub(1)).unwrap_or(usize::MAX);
    let filter = Option::<String>::from_stack(s, 3)?.unwrap_or_default();
    let helpful = force_helpful.unwrap_or_else(|| !filter.split('|').any(|v| v == "HARMFUL"));
    let aura = sim(s)?
        .world
        .auras
        .get(&unit)
        .and_then(|list| list.iter().filter(|a| a.is_helpful == helpful).nth(idx))
        .cloned();
    match aura {
        Some(a) => aura_to_tooltip(s, &a),
        None => Ok(0),
    }
}

fn unit_aura_by_id_tooltip(s: &mut LuaState, force_helpful: Option<bool>) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let unit = crate::lua_api::methods::val_to_string(s, crate::bridge::stack_val(s, 1))
        .unwrap_or_default();
    let aid = f64::from_stack(s, 2)? as u64;
    let aura = sim(s)?
        .world
        .auras
        .get(&unit)
        .and_then(|list| {
            list.iter().find(|a| {
                a.aura_instance_id == aid && force_helpful.is_none_or(|h| a.is_helpful == h)
            })
        })
        .cloned();
    match aura {
        Some(a) => aura_to_tooltip(s, &a),
        None => Ok(0),
    }
}

fn action_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    use crate::c_api::spell::action_bar::Action;
    let slot = u32::from_stack(s, 1)?;
    let action = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot)
        .map(|entry| entry.action.clone());
    match action {
        Some(Action::Item(id)) => publish(s, ItemTooltipQuery::Item(id)),
        Some(Action::Spell(id)) => {
            let name = match sim(s)?.data_provider.spell_name(id) {
                DataLookup::Found { value, .. } => value.to_string(),
                _ => format!("Spell #{id}"),
            };
            let tooltip = serde_json::json!({
                "type": 1,
                "id": id,
                "lines": [{ "type": 0, "leftText": name }],
            });
            json_to_lua_value(s, tooltip).into_stack(s)
        }
        _ => Ok(0),
    }
}

fn currency_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let id = u32::from_stack(s, 1)?;
    let info = sim(s)?.gameplay.currency_info.get(&id).cloned();
    let Some(info) = info else { return Ok(0) };
    let name = info
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Currency");
    let tooltip = serde_json::json!({
        "type": 5,
        "id": id,
        "lines": [{ "type": 0, "leftText": name }],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}

fn equipment_set_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let id = i32::from_stack(s, 1)?;
    let set = sim(s)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|v| v.id == id)
        .cloned();
    let Some(set) = set else { return Ok(0) };
    let tooltip = serde_json::json!({
        "type": 11,
        "id": set.id,
        "lines": [{ "type": 0, "leftText": set.name }],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}

fn maw_buff_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let idx = usize::try_from(i32::from_stack(s, 1)?.saturating_sub(1)).unwrap_or(usize::MAX);
    let spell_id = sim(s)?.gameplay.maw_buffs.get(idx).copied();
    let Some(spell_id) = spell_id else {
        return Ok(0);
    };
    let name = match sim(s)?.data_provider.spell_name(spell_id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Anima Power #{spell_id}"),
    };
    let tooltip = serde_json::json!({
        "type": 1,
        "id": spell_id,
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
