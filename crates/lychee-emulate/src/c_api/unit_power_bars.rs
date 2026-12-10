// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (unit_power_bars, GPL-3.0-only).
//! Alternate-power bar catalog and assignments supplied by the simulated server.
use crate::bridge::{FromStack, table_set_rust_fn_static};
use crate::lua_api::methods::{borrow_state, create_string, create_table, table_set_static};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, RustFn, Val};
use std::collections::BTreeMap;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PowerBars {
    pub bars: BTreeMap<u32, PowerBar>,
    pub units: BTreeMap<String, u32>,
    pub timers: BTreeMap<String, BTreeMap<u32, (f64, f64, u32)>>,
    pub timer_bars: BTreeMap<String, BTreeMap<u32, u32>>,
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PowerBar {
    pub bar_type: u32,
    pub min_power: f64,
    pub start_inset: f64,
    pub end_inset: f64,
    pub smooth: bool,
    pub hide_from_others: bool,
    pub show_on_raid: bool,
    pub opaque_spark: bool,
    pub opaque_flash: bool,
    pub anchor_top: bool,
    pub force_percentage: bool,
    pub spark_under_frame: bool,
    pub flash_at_min_power: bool,
    pub fractional_counter: bool,
    pub animate_numbers: bool,
    pub attach_tooltip_to_bar: bool,
    pub name: Option<String>,
    pub tooltip: Option<String>,
    pub cost: Option<String>,
    pub textures: BTreeMap<u32, BarTexture>,
}

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BarTexture {
    pub file_id: u32,
    pub color: [f64; 4],
}

const QUERIES: &[(&str, RustFn)] = &[
    ("UnitPowerBarTimerInfo", |s| {
        use crate::bridge::IntoStack;
        let unit = String::from_stack(s, 1)?;
        let index = u32::from_stack(s, 2)?;
        let h = borrow_state(s)?;
        let bars = &h.gameplay.unit_power_bars;
        let row = bars
            .timers
            .get(&unit)
            .and_then(|m| m.get(&index))
            .filter(|r| r.1 > h.clock.seconds())
            .and_then(|r| Some((r.0, r.1, *bars.timer_bars.get(&unit)?.get(&index)?, r.2)));
        drop(h);
        match row {
            Some(t) => t.into_stack(s),
            None => Ok(0),
        }
    }),
    ("GetUnitPowerBarInfo", info_for_unit),
    ("GetUnitPowerBarInfoByID", info_by_id),
    ("GetUnitPowerBarStrings", strings_for_unit),
    ("GetUnitPowerBarStringsByID", strings_by_id),
    ("GetUnitPowerBarTextureInfo", texture_for_unit),
    ("GetUnitPowerBarTextureInfoByID", texture_by_id),
];

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    for &(name, handler) in QUERIES {
        table_set_rust_fn_static(state, state.global, name, handler)?;
    }
    Ok(())
}

pub(crate) fn assigned_id(
    state: &LuaState,
    unit: &str,
    timer: Option<u32>,
) -> LuaResult<Option<u32>> {
    let sim = borrow_state(state)?;
    let catalog = &sim.gameplay.unit_power_bars;
    let id = match timer {
        Some(index) => catalog
            .timer_bars
            .get(unit)
            .and_then(|rows| rows.get(&index)),
        None => catalog.units.get(unit),
    };
    Ok(id.copied())
}

fn unit_id(state: &LuaState, timer: Option<u32>) -> LuaResult<Option<u32>> {
    let unit = String::from_stack(state, 1)?;
    assigned_id(state, &unit.to_ascii_lowercase(), timer)
}

fn read_bar(state: &LuaState, id: Option<u32>) -> LuaResult<Option<PowerBar>> {
    let sim = borrow_state(state)?;
    Ok(id
        .and_then(|id| sim.gameplay.unit_power_bars.bars.get(&id))
        .cloned())
}

fn info_for_unit(state: &mut LuaState) -> LuaResult<u32> {
    let id = unit_id(state, None)?;
    push_info(state, id)
}

fn info_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    push_info(state, Some(id))
}

fn push_info(state: &mut LuaState, id: Option<u32>) -> LuaResult<u32> {
    let Some(bar) = read_bar(state, id)? else {
        return Ok(0);
    };
    let table = create_table(state);
    for (key, value) in numeric_fields(id.unwrap_or_default(), &bar) {
        table_set_static(state, table, key, Val::Num(value));
    }
    for (key, value) in boolean_fields(&bar) {
        table_set_static(state, table, key, Val::Bool(value));
    }
    state.push(table);
    Ok(1)
}

fn numeric_fields(id: u32, bar: &PowerBar) -> [(&'static str, f64); 5] {
    [
        ("ID", f64::from(id)),
        ("barType", f64::from(bar.bar_type)),
        ("minPower", bar.min_power),
        ("startInset", bar.start_inset),
        ("endInset", bar.end_inset),
    ]
}

fn boolean_fields(bar: &PowerBar) -> [(&'static str, bool); 12] {
    [
        ("smooth", bar.smooth),
        ("hideFromOthers", bar.hide_from_others),
        ("showOnRaid", bar.show_on_raid),
        ("opaqueSpark", bar.opaque_spark),
        ("opaqueFlash", bar.opaque_flash),
        ("anchorTop", bar.anchor_top),
        ("forcePercentage", bar.force_percentage),
        ("sparkUnderFrame", bar.spark_under_frame),
        ("flashAtMinPower", bar.flash_at_min_power),
        ("fractionalCounter", bar.fractional_counter),
        ("animateNumbers", bar.animate_numbers),
        ("attachTooltipToBar", bar.attach_tooltip_to_bar),
    ]
}

fn strings_for_unit(state: &mut LuaState) -> LuaResult<u32> {
    let id = unit_id(state, None)?;
    push_strings(state, id)
}

fn strings_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    push_strings(state, Some(id))
}

fn push_strings(state: &mut LuaState, id: Option<u32>) -> LuaResult<u32> {
    let values =
        read_bar(state, id)?.map_or([None, None, None], |bar| [bar.name, bar.tooltip, bar.cost]);
    for value in values {
        let value = value.map_or(Val::Nil, |text| create_string(state, &text));
        state.push(value);
    }
    Ok(3)
}

fn texture_for_unit(state: &mut LuaState) -> LuaResult<u32> {
    let timer = Option::<u32>::from_stack(state, 3)?;
    let id = unit_id(state, timer)?;
    push_texture(state, id)
}

fn texture_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    push_texture(state, Some(id))
}

fn push_texture(state: &mut LuaState, id: Option<u32>) -> LuaResult<u32> {
    let index = u32::from_stack(state, 2)?;
    let texture = read_bar(state, id)?.and_then(|row| row.textures.get(&index).copied());
    let Some(texture) = texture else {
        // Missing rows have no image. Do not synthesize a file ID or tint.
        return Ok(0);
    };
    state.push(Val::Num(f64::from(texture.file_id)));
    for value in texture.color {
        state.push(Val::Num(value));
    }
    Ok(5)
}
