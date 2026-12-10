// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_cooldown_viewer.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val},
    c_api::set_table_array,
    lua_api::methods::{borrow_state, borrow_state_mut, create_table, table_set},
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_CooldownViewer",
        &[
            ("GetCooldownViewerCategorySet", get_category_set),
            ("GetCooldownViewerCooldownInfo", get_cooldown_info),
            ("GetValidAlertTypes", get_valid_alert_types),
            ("GetGroupBuffItems", get_group_buff_items),
            ("IsCooldownViewerAvailable", query_availability),
            ("GetLayoutData", query_layout_data),
            ("SetLayoutData", store_layout_data),
        ],
    )
}
/// One `CooldownViewerCooldown` (CooldownViewerDocumentation.lua).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CooldownViewerCooldown {
    pub cooldown_id: i32,
    pub spell_id: Option<i32>,
    pub spell_category_id: Option<i32>,
    pub override_spell_id: Option<i32>,
    pub override_tooltip_spell_id: Option<i32>,
    /// 1-based inventory slot (`luaIndex`).
    pub equip_slot: Option<i32>,
    /// 1-based buff slot (`luaIndex`).
    pub buff_slot: Option<i32>,
    pub linked_spell_ids: Vec<i32>,
    pub self_aura: bool,
    pub has_aura: bool,
    pub charges: bool,
    pub is_known: bool,
    pub is_invisible: bool,
    /// `Enum.CooldownSetSpellFlags` bitmask.
    pub flags: i32,
    /// `Enum.CooldownViewerCategory` value.
    pub category: i32,
    /// INFERRED host-declared alert capabilities, not derived from flags/categories.
    pub valid_alert_types: Vec<u8>,
}

fn get_group_buff_items(state: &mut LuaState) -> LuaResult<u32> {
    let entries = borrow_state(state)?
        .gameplay
        .cooldown_viewer_group_buffs
        .clone();
    let array = create_table(state);
    for (index, entry) in entries.iter().enumerate() {
        let row = create_table(state);
        for (key, value) in [
            ("spellID", Some(entry.spell_id)),
            ("flags", Some(entry.flags)),
        ] {
            if let Some(value) = value {
                table_set(state, row, key, Val::Num(f64::from(value)));
            }
        }
        table_set(state, row, "iconID", Val::Num(f64::from(entry.icon_id)));
        let name = crate::lua_api::methods::create_string(state, &entry.name);
        table_set(state, row, "name", name);
        table_set(state, row, "isKnown", Val::Bool(entry.is_known));
        set_table_array(state, array, index as i64 + 1, row);
    }
    state.push(array);
    Ok(1)
}

/// Supplied `GroupBuffItem`; Retail omits `displaySpellID` from its records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupBuffItem {
    pub spell_id: i32,
    pub name: String,
    pub icon_id: u32,
    pub flags: i32,
    pub is_known: bool,
}

/// Explicit host availability, not a class/spec eligibility inference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CooldownViewerAvailability {
    pub is_available: bool,
    pub failure_reason: String,
}

impl Default for CooldownViewerAvailability {
    fn default() -> Self {
        Self {
            is_available: false,
            failure_reason: "Availability not supplied".to_owned(),
        }
    }
}

fn query_availability(state: &mut LuaState) -> LuaResult<u32> {
    let availability = borrow_state(state)?
        .gameplay
        .cooldown_viewer_availability
        .clone();
    state.push(Val::Bool(availability.is_available));
    let reason = crate::lua_api::methods::create_string(state, &availability.failure_reason);
    state.push(reason);
    Ok(2)
}

fn get_valid_alert_types(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Num(id) = value else {
        return Err(runtime_error("cooldownID must be a number"));
    };
    if !id.is_finite() || id.fract() != 0.0 || id < i32::MIN as f64 || id > i32::MAX as f64 {
        return Err(runtime_error("cooldownID must be an i32 integer"));
    }
    let alerts = borrow_state(state)?
        .gameplay
        .cooldown_viewer_cooldowns
        .get(&(id as i32))
        .map(|entry| entry.valid_alert_types.clone())
        .unwrap_or_default();
    let table = create_table(state);
    state.push(table);
    for (index, alert) in alerts.iter().enumerate() {
        set_table_array(state, table, index as i64 + 1, Val::Num(f64::from(*alert)));
    }
    Ok(1)
}

fn required_number(state: &LuaState, index: i32, name: &str) -> LuaResult<i32> {
    match stack_val(state, index) {
        Val::Num(value) if value.is_finite() => Ok(value as i32),
        _ => Err(runtime_error(format!("{name} must be a number"))),
    }
}

fn get_category_set(state: &mut LuaState) -> LuaResult<u32> {
    let category = required_number(state, 1, "category")?;
    let allow_unlearned = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
    // INFERRED: set order is ascending cooldownID; real order is DB2 set order.
    let ids: Vec<i32> = borrow_state(state)?
        .gameplay
        .cooldown_viewer_cooldowns
        .values()
        .filter(|cd| cd.category == category && (cd.is_known || allow_unlearned))
        .map(|cd| cd.cooldown_id)
        .collect();
    let table = create_table(state);
    for (index, id) in ids.into_iter().enumerate() {
        set_table_array(state, table, index as i64 + 1, Val::Num(f64::from(id)));
    }
    state.push(table);
    Ok(1)
}

fn get_cooldown_info(state: &mut LuaState) -> LuaResult<u32> {
    let cooldown_id = required_number(state, 1, "cooldownID")?;
    let Some(cooldown) = borrow_state(state)?
        .gameplay
        .cooldown_viewer_cooldowns
        .get(&cooldown_id)
        .cloned()
    else {
        return Ok(0);
    };
    let table = publish_cooldown(state, &cooldown);
    state.push(table);
    Ok(1)
}

fn publish_cooldown(state: &mut LuaState, cooldown: &CooldownViewerCooldown) -> Val {
    let table = create_table(state);
    state.push(table);
    let linked = create_table(state);
    for (index, id) in cooldown.linked_spell_ids.iter().enumerate() {
        set_table_array(state, linked, index as i64 + 1, Val::Num(f64::from(*id)));
    }
    table_set(state, table, "linkedSpellIDs", linked);
    for (name, value) in [
        ("cooldownID", Some(cooldown.cooldown_id)),
        ("spellID", cooldown.spell_id),
        ("spellCategoryID", cooldown.spell_category_id),
        ("overrideSpellID", cooldown.override_spell_id),
        ("overrideTooltipSpellID", cooldown.override_tooltip_spell_id),
        ("equipSlot", cooldown.equip_slot),
        ("buffSlot", cooldown.buff_slot),
        ("flags", Some(cooldown.flags)),
        ("category", Some(cooldown.category)),
    ] {
        if let Some(value) = value {
            table_set(state, table, name, Val::Num(f64::from(value)));
        }
    }
    for (name, value) in [
        ("selfAura", cooldown.self_aura),
        ("hasAura", cooldown.has_aura),
        ("charges", cooldown.charges),
        ("isKnown", cooldown.is_known),
        ("isInvisible", cooldown.is_invisible),
    ] {
        table_set(state, table, name, Val::Bool(value));
    }
    state.pop();
    table
}

fn query_layout_data(state: &mut LuaState) -> LuaResult<u32> {
    let data = borrow_state(state)?
        .gameplay
        .cooldown_viewer_layout_data
        .clone();
    let value = crate::lua_api::methods::create_string(state, &data);
    state.push(value);
    Ok(1)
}

fn store_layout_data(state: &mut LuaState) -> LuaResult<u32> {
    let data = String::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .cooldown_viewer_layout_data = data;
    Ok(0)
}
