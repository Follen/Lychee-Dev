// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_tooltip_comparison, GPL-3.0-only).
use crate::{
    DataLookup, ItemTooltipQuery,
    bridge::{IntoStack, stack_val},
    lua_api::{encoding::json_to_lua_value, frame, methods::*, sim},
    widget::WidgetType,
};
use lychee_lua_vm::{
    LuaResult, Val, runtime_error,
    table_security::{TableAccess, check_table_access, unwrap_secret},
    vm::state::LuaState,
};
use std::collections::BTreeMap;

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_TooltipComparison",
        &[
            ("CompareItem", compare_item),
            ("GetItemComparisonInfo", comparison_info),
            ("GetItemComparisonDelta", comparison_delta),
        ],
    )
}
#[derive(Debug)]
struct Item {
    id: u32,
    bag_slot: Option<(i32, usize)>,
    level: Option<i32>,
}

impl Item {
    fn read(s: &mut LuaState, index: i32) -> LuaResult<Self> {
        let obj = unwrap_secret(s, stack_val(s, index))?;
        let Val::Table(t) = obj else {
            return Err(runtime_error("expected a comparison item table"));
        };
        check_table_access(s, t, None, TableAccess::Index)?;
        let guid = table_get_static(s, obj, "guid");
        let guid = unwrap_secret(s, guid)?;
        let bag_item = val_to_string(s, guid).as_deref().and_then(parse_guid);
        let (id, bag_slot) = if let Some((bag, slot, id)) = bag_item {
            (id, Some((bag, slot)))
        } else {
            let link = table_get_static(s, obj, "hyperlink");
            let link = unwrap_secret(s, link)?;
            let id = val_to_string(s, link)
                .as_deref()
                .and_then(parse_link)
                .ok_or_else(|| runtime_error("expected item GUID or item hyperlink"))?;
            (id, None)
        };
        let level = table_get_static(s, obj, "overrideItemLevel");
        let level = unwrap_secret(s, level)?;
        let level = level
            .as_number()
            .or_else(|| val_to_string(s, level)?.parse().ok())
            .filter(|n| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(n))
            .map(|n| n as i32);
        Ok(Self {
            id,
            bag_slot,
            level,
        })
    }
    fn is_present(&self, sim: &crate::SimState) -> bool {
        self.bag_slot.is_none_or(|(bag, slot)| {
            sim.bags
                .get(&bag)
                .and_then(|b| b.get(slot))
                .copied()
                .flatten()
                .is_some_and(|row| row.0 == self.id)
        })
    }
}
fn parse_guid(guid: &str) -> Option<(i32, usize, u32)> {
    let mut parts = guid.strip_prefix("Item-")?.rsplitn(3, '-');
    let id = parts.next()?.parse::<u32>().ok()?;
    let slot = parts.next()?.parse::<usize>().ok()?;
    let bag = parts.next()?.parse::<i32>().ok()?;
    if id == 0 || guid != format!("Item-{bag}-{slot}-{id}") {
        return None;
    }
    Some((bag, slot.checked_sub(1)?, id))
}
fn parse_link(text: &str) -> Option<u32> {
    let payload = text
        .strip_prefix("item:")
        .or_else(|| text.split_once("|Hitem:").map(|(_, s)| s))?;
    payload
        .split([':', '|'])
        .next()?
        .parse::<u32>()
        .ok()
        .filter(|id| *id != 0)
}
fn compare_item(s: &mut LuaState) -> LuaResult<u32> {
    Item::read(s, 1)?;
    for index in [2, 3] {
        if index == 3 && stack_val(s, index).is_nil() {
            continue;
        }
        let id = frame_id_from_stack(s, index)?;
        let good = sim(s)?.widgets.get(id).is_some_and(|f| {
            if index == 2 {
                f.widget_type == WidgetType::GameTooltip
            } else {
                !matches!(
                    f.widget_type,
                    WidgetType::Texture
                        | WidgetType::FontString
                        | WidgetType::Line
                        | WidgetType::WorldFrame
                )
            }
        });
        if !good {
            return Err(runtime_error("unexpected comparison frame type"));
        }
    }
    let args = [stack_val(s, 1), stack_val(s, 2), stack_val(s, 3)];
    frame::event(s, "TOOLTIP_SHOW_ITEM_COMPARISON", &args)?;
    Ok(0)
}
fn supported_slots(inventory_type: u8) -> &'static [u32] {
    match inventory_type {
        1 => &[1],       // head
        2 => &[2],       // neck
        3 => &[3],       // shoulders
        4 => &[4],       // shirt
        5 | 20 => &[5],  // chest/robe
        6 => &[6],       // waist
        7 => &[7],       // legs
        8 => &[8],       // feet
        9 => &[9],       // wrist
        10 => &[10],     // hands
        11 => &[11, 12], // rings
        12 => &[13, 14], // trinkets
        16 => &[15],     // back
        19 => &[19],     // tabard
        _ => &[],
    }
}

fn comparison_info(s: &mut LuaState) -> LuaResult<u32> {
    let item = Item::read(s, 1)?;
    let sim = sim(s)?;
    if !item.is_present(&sim) {
        return Ok(0);
    }
    let DataLookup::Found { value, .. } = sim.data_provider.instant_item(item.id) else {
        return Ok(0);
    };
    let Some(equipped) = sim.equipment.get("player") else {
        return Ok(0);
    };
    let mut links = supported_slots(value.inventory_type)
        .iter()
        .filter_map(|slot| {
            let id = *equipped.get(slot)?;
            let DataLookup::Found { value, .. } = sim.data_provider.instant_item(id) else {
                return None;
            };
            if !supported_slots(value.inventory_type).contains(slot) {
                return None;
            }
            let DataLookup::Found { value, .. } =
                sim.data_provider.item_tooltip(ItemTooltipQuery::Item(id))
            else {
                return None;
            };
            value.link.map(|link| serde_json::json!({"hyperlink":link}))
        });
    let Some(first) = links.next() else {
        return Ok(0);
    };
    let (main, other) = match links.next() {
        Some(second) => (second, vec![first]),
        None => (first, vec![]),
    };
    drop(sim);
    json_to_lua_value(
        s,
        serde_json::json!({"method":0,"item":main,"additionalItems":other}),
    )
    .into_stack(s)
}
fn comparison_delta(s: &mut LuaState) -> LuaResult<u32> {
    let candidate = Item::read(s, 1)?;
    let equipped = Item::read(s, 2)?;
    let pair = (!stack_val(s, 3).is_nil())
        .then(|| Item::read(s, 3))
        .transpose()?;
    let pair_sign = if unwrap_secret(s, stack_val(s, 4))?.is_truthy() {
        1
    } else {
        -1
    };
    let sim = sim(s)?;
    let mut totals = BTreeMap::<&str, i64>::new();
    for (item, sign) in [
        (Some(candidate), 1),
        (Some(equipped), -1),
        (pair, pair_sign),
    ] {
        let Some(item) = item else { continue };
        if !item.is_present(&sim) {
            return Ok(0);
        }
        let Some(stats) = sim
            .gameplay
            .inventory
            .comparison_stats
            .get(&(item.id, item.level))
        else {
            return Ok(0);
        };
        for (stat, amount) in stats {
            *totals.entry(stat.as_str()).or_default() += sign * i64::from(*amount);
        }
    }
    let lines: Vec<_> = totals
        .into_iter()
        .filter(|(_, value)| *value != 0)
        .map(|(stat, value)| format!("{value:+} {stat}"))
        .collect();
    drop(sim);
    json_to_lua_value(s, serde_json::json!(lines)).into_stack(s)
}
