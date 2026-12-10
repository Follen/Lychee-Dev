// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_collection/appearance_sources.rs, GPL-3.0-only).
use super::AppearanceSourceInfo;
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn source_icon(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_source_id(state)?;
    let record = {
        let sim = borrow_state(state)?;
        super::read_source_info(&sim, id)
    };
    let Some(record) = record else {
        return Ok(0);
    };
    state.push(Val::Num(record.icon as f64));
    Ok(1)
}

pub(super) fn source_item_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_source_id(state)?;
    let record = {
        let sim = borrow_state(state)?;
        super::read_source_info(&sim, id)
    };
    let item = record.and_then(|row| parse_item_id(&row.item_link));
    let Some(item) = item else {
        return Ok(0);
    };
    state.push(Val::Num(f64::from(item)));
    Ok(1)
}

pub(super) fn clear_new_appearance(state: &mut LuaState) -> LuaResult<u32> {
    let visual_id = read_source_id(state)?;
    let matching_sources = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .transmog
            .new_sources
            .iter()
            .copied()
            .filter(|id| {
                super::read_source_info(&sim, *id)
                    .is_some_and(|row| row.item_appearance_id == visual_id)
            })
            .collect::<Vec<_>>()
    };
    let mut sim = crate::lua_api::methods::borrow_state_mut(state)?;
    for source in matching_sources {
        sim.gameplay.transmog.new_sources.remove(&source);
    }
    Ok(0)
}

pub(super) fn is_new_appearance(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => val_to_string(state, value).and_then(|s| s.trim().parse::<f64>().ok()),
        _ => None,
    }
    .filter(|n| n.is_finite() && *n >= f64::from(i32::MIN) && *n <= f64::from(i32::MAX))
    .ok_or_else(|| lychee_lua_vm::runtime_error("IsNewAppearance requires a numeric visualID"))?;
    let visual_id = number as i32;
    let sim = borrow_state(state)?;
    let is_new = sim.gameplay.transmog.new_sources.iter().any(|id| {
        super::read_source_info(&sim, *id)
            .is_some_and(|source| source.item_appearance_id == i64::from(visual_id))
    });
    drop(sim);
    state.push(Val::Bool(is_new));
    Ok(1)
}

pub(crate) fn read_source_id(state: &LuaState) -> LuaResult<i64> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    read_numeric_source_id(value)
}

fn read_numeric_source_id(value: Val) -> LuaResult<i64> {
    let Val::Num(number) = value else {
        return Err(lychee_lua_vm::runtime_error(
            "itemModifiedAppearanceID requires a number",
        ));
    };
    // Reject non-integral/out-of-range keys rather than truncating into another record.
    if !number.is_finite()
        || number.fract() != 0.0
        || number < i64::MIN as f64
        || number >= -(i64::MIN as f64)
    {
        return Err(lychee_lua_vm::runtime_error(
            "itemModifiedAppearanceID requires an integer representable as i64",
        ));
    }
    Ok(number as i64)
}

fn read_appearance_source_id(state: &LuaState) -> LuaResult<i64> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    if borrow_state(state)?.profile.source_family != crate::SourceFamily::Mainline
        || !matches!(value, Val::Str(_))
    {
        return read_numeric_source_id(value);
    }
    // R88h242: Retail receives a numeric string, checks its signed 32-bit
    // range, then truncates toward zero. Leave the shared numeric reader alone.
    val_to_string(state, value)
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|number| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(number))
        .map(|number| i64::from(number as i32))
        .ok_or_else(|| {
            lychee_lua_vm::runtime_error("itemModifiedAppearanceID requires a numeric source ID")
        })
}

pub(super) fn get_appearance_source_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_appearance_source_id(state)?;
    let record = {
        let sim = borrow_state(state)?;
        super::read_source_info(&sim, id)
    };
    let Some(record) = record else { return Ok(0) };
    let table = build_source_table(state, &record);
    state.push(table);
    Ok(1)
}

pub(crate) fn build_source_table(state: &mut LuaState, record: &AppearanceSourceInfo) -> Val {
    let table = create_table(state);
    for (key, value) in [
        ("category", record.category as f64),
        ("itemAppearanceID", record.item_appearance_id as f64),
        ("icon", record.icon as f64),
        ("itemSubclass", record.item_subclass as f64),
    ] {
        table_set(state, table, key, Val::Num(value));
    }
    for (key, value) in [
        ("canHaveIllusion", record.can_have_illusion),
        ("isCollected", record.is_collected),
        (
            "ignoreModelAttachmentChecksForIllusion",
            record.ignore_model_attachment_checks_for_illusion,
        ),
    ] {
        table_set(state, table, key, Val::Bool(value));
    }
    for (key, value) in [
        ("itemLink", record.item_link.as_str()),
        ("transmoglink", record.transmoglink.as_str()),
    ] {
        let value = create_string(state, value);
        table_set(state, table, key, value);
    }
    if let Some(source_type) = record.source_type {
        table_set(state, table, "sourceType", Val::Num(source_type as f64));
    }
    table
}
fn parse_item_id(link: &str) -> Option<u32> {
    let payload = link
        .strip_prefix("item:")
        .or_else(|| link.split_once("|Hitem:").map(|(_, payload)| payload))?;
    payload.split([':', '|']).next()?.parse().ok()
}
