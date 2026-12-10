// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
//! Public private-aura anchor registration, independent of aura content and rendering.

mod input;

use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{
    borrow_state, borrow_state_mut, call_function_state, create_string, create_table, registry_get,
    registry_set, table_set, table_set_num,
};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
use std::collections::BTreeMap;

const ADDED_CALLBACK: &str = "__private_aura_anchor_added_callback";
const REMOVED_CALLBACK: &str = "__private_aura_anchor_removed_callback";

/// Parsed binding data retained for future AnchorPrivateAura application, not rendered here.
#[derive(Clone)]
pub struct AnchorBinding {
    pub point: crate::widget::AnchorPoint,
    pub relative_to: u64,
    pub relative_point: crate::widget::AnchorPoint,
    pub offset_x: f64,
    pub offset_y: f64,
}

#[derive(Clone)]
pub struct IconInfo {
    pub anchor: AnchorBinding,
    pub width: f64,
    pub height: f64,
    pub border_scale: Option<f64>,
}

/// Only Rust-owned metadata and canonical frame IDs; no unrooted Lua values.
#[derive(Clone)]
pub struct AnchorRecord {
    pub unit_token: String,
    pub aura_index: f64,
    pub parent: u64,
    pub show_cooldown_frame: bool,
    pub show_cooldown_edge: bool,
    pub show_countdown_numbers: bool,
    pub show_dispel_icon: bool,
    pub is_container: bool,
    pub icon: Option<IconInfo>,
    pub duration_anchor: Option<AnchorBinding>,
}

pub struct PrivateAuraAnchors {
    next_id: u64,
    pub records: BTreeMap<u64, AnchorRecord>,
    pub unit_auras: BTreeMap<String, Vec<serde_json::Value>>,
}

impl Default for PrivateAuraAnchors {
    fn default() -> Self {
        Self {
            next_id: 1,
            records: BTreeMap::new(),
            unit_auras: Default::default(),
        }
    }
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_UnitAuras",
        &[
            ("AddPrivateAuraAnchor", add),
            ("RemovePrivateAuraAnchor", remove),
        ],
    )?;
    crate::c_api::register_namespace(
        state,
        "C_UnitAurasPrivate",
        &[
            ("SetPrivateAuraAnchorAddedCallback", set_added),
            ("SetPrivateAuraAnchorRemovedCallback", set_removed),
            ("GetPrivateAuraAnchors", list),
            ("SetPrivateWarningTextFrame", super::warning::set_frame),
            ("SetPrivateRaidBossMessageCallback", |s| {
                set_container(s, "private_auras.raid_message", 1)
            }),
            ("SetShowDispelTypeCallback", |s| {
                set_container(s, "private_auras.show_dispel", 1)
            }),
            ("AddPrivateAuraUpdateCallback", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let unit = String::from_stack(s, 1)?;
                let callback = stack_val(s, 2);
                if crate::c_api::timer::function_containers::function_container_data(s, callback)
                    .is_none()
                {
                    return Err(runtime_error(
                        "expected private aura update callback container",
                    ));
                }
                let callbacks = crate::lua_api::methods::registry_table_or_create(
                    s,
                    "private_auras.unit_callbacks",
                );
                let mut unit_callbacks = crate::lua_api::methods::table_get(s, callbacks, &unit);
                if unit_callbacks.is_nil() {
                    unit_callbacks = create_table(s);
                    table_set(s, callbacks, &unit, unit_callbacks);
                }
                if let Val::Table(t) = unit_callbacks {
                    let n = s.gc.tables.get(t).unwrap().len(&s.gc.string_arena);
                    table_set_num(s, t, (n + 1) as f64, callback);
                }
                Ok(0)
            }),
            ("RemovePrivateAuraUpdateCallback", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let unit = String::from_stack(s, 1)?;
                let callback = stack_val(s, 2);
                let callbacks = registry_get(s, "private_auras.unit_callbacks");
                if let Val::Table(t) = crate::lua_api::methods::table_get(s, callbacks, &unit) {
                    let n = s.gc.tables.get(t).unwrap().len(&s.gc.string_arena);
                    let mut next = 1;
                    for index in 1..=n {
                        let entry = crate::lua_api::methods::table_get_num(s, t, index as f64);
                        if entry != callback {
                            table_set_num(s, t, next as f64, entry);
                            next += 1;
                        }
                    }
                    for index in next..=n {
                        table_set_num(s, t, index as f64, Val::Nil);
                    }
                    if next == 1 {
                        table_set(s, callbacks, &unit, Val::Nil);
                    }
                }
                Ok(0)
            }),
            ("GetAllPrivateAuras", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let unit = String::from_stack(s, 1)?;
                let records = borrow_state(s)?
                    .gameplay
                    .private_auras
                    .unit_auras
                    .get(&unit)
                    .cloned()
                    .unwrap_or_default();
                crate::lua_api::encoding::json_to_lua_value(s, records.into()).into_stack(s)
            }),
            ("GetAuraDataByAuraInstanceIDPrivate", |s| {
                if !lychee_lua_vm::api::state_is_secure(s) {
                    return Ok(0);
                }
                let unit = String::from_stack(s, 1)?;
                let id = u32::from_stack(s, 2)?;
                let record = borrow_state(s)?
                    .gameplay
                    .private_auras
                    .unit_auras
                    .get(&unit)
                    .and_then(|rows| {
                        rows.iter()
                            .find(|row| row["auraInstanceID"].as_u64() == Some(id.into()))
                    })
                    .cloned()
                    .unwrap_or_default();
                crate::lua_api::encoding::json_to_lua_value(s, record).into_stack(s)
            }),
        ],
    )
}

fn set_container(s: &mut LuaState, key: &'static str, index: i32) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(s) {
        return Ok(0);
    }
    let callback = stack_val(s, index);
    if !callback.is_nil()
        && crate::c_api::timer::function_containers::function_container_data(s, callback).is_none()
    {
        return Err(runtime_error("expected private aura callback container"));
    }
    registry_set(s, key, callback);
    Ok(0)
}
fn set_callback(state: &mut LuaState, key: &'static str) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state) {
        return Ok(0);
    }
    let value = stack_val(state, 1);
    input::reject_secret(state, value, "callback")?;
    if !matches!(value, Val::Nil | Val::Function(_)) {
        return Err(runtime_error(
            "private aura anchor callback must be a function or nil",
        ));
    }
    registry_set(state, key, value);
    Ok(0)
}

fn set_added(state: &mut LuaState) -> LuaResult<u32> {
    set_callback(state, ADDED_CALLBACK)
}

fn set_removed(state: &mut LuaState) -> LuaResult<u32> {
    set_callback(state, REMOVED_CALLBACK)
}

fn dispatch(state: &mut LuaState, key: &'static str, payload: Val) -> LuaResult<()> {
    state.push(payload);
    let callback = registry_get(state, key);
    let result = if matches!(callback, Val::Function(_)) {
        call_function_state(state, callback, &[payload]).map(|_| ())
    } else {
        Ok(())
    };
    state.pop();
    result
}

fn add(state: &mut LuaState) -> LuaResult<u32> {
    let value = stack_val(state, 1);
    let record = input::read_record(state, value)?;
    let id = {
        let mut sim = borrow_state_mut(state)?;
        let anchors = &mut sim.gameplay.private_auras;
        let id = anchors.next_id;
        // IDs must remain distinct when exposed as Lua numbers.
        if id >= (1_u64 << 53) {
            return Err(runtime_error("private aura anchor IDs exhausted"));
        }
        anchors.next_id += 1;
        anchors.records.insert(id, record.clone());
        id
    };
    let payload = publish_record(state, id, &record)?;
    dispatch(state, ADDED_CALLBACK, payload)?;
    state.push(Val::Num(id as f64));
    Ok(1)
}

fn remove(state: &mut LuaState) -> LuaResult<u32> {
    let value = stack_val(state, 1);
    let id = input::read_number(state, value, "anchorID")?;
    // Unknown numeric IDs are inferred no-ops, never cast fractional IDs into live IDs.
    let removed = if id >= 1.0 && id < (1_u64 << 53) as f64 && id.fract() == 0.0 {
        borrow_state_mut(state)?
            .gameplay
            .private_auras
            .records
            .remove(&(id as u64))
            .is_some()
    } else {
        false
    };
    if removed {
        dispatch(state, REMOVED_CALLBACK, Val::Num(id))?;
    }
    Ok(0)
}

fn list(state: &mut LuaState) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state) {
        return Ok(0);
    }
    let filter = stack_val(state, 1);
    let filter = if filter == Val::Nil {
        None
    } else {
        Some(input::read_string(state, filter, "unitToken")?)
    };
    let records: Vec<_> = borrow_state(state)?
        .gameplay
        .private_auras
        .records
        .iter()
        .filter(|(_, record)| {
            filter
                .as_ref()
                .is_none_or(|unit| unit == &record.unit_token)
        })
        .map(|(id, record)| (*id, record.clone()))
        .collect();
    let result = create_table(state);
    // Root the growing list while allocating DTOs and resolving frame refs.
    state.push(result);
    if let Val::Table(reference) = result {
        for (index, (id, record)) in records.iter().enumerate() {
            let dto = publish_record(state, *id, record)?;
            table_set_num(state, reference, (index + 1) as f64, dto);
        }
    }
    Ok(1)
}

fn publish_record(state: &mut LuaState, id: u64, record: &AnchorRecord) -> LuaResult<Val> {
    let parent = crate::lua_api::frame::reference(state, record.parent);
    let dto = create_table(state);
    state.push(dto);
    let unit = create_string(state, &record.unit_token);
    table_set(state, dto, "anchorID", Val::Num(id as f64));
    table_set(state, dto, "unitToken", unit);
    table_set(state, dto, "auraIndex", Val::Num(record.aura_index));
    table_set(state, dto, "parent", parent);
    for (name, value) in [
        ("showCooldownFrame", record.show_cooldown_frame),
        ("showCooldownEdge", record.show_cooldown_edge),
        ("showCountdownNumbers", record.show_countdown_numbers),
        ("showDispelIcon", record.show_dispel_icon),
        ("isContainer", record.is_container),
    ] {
        table_set(state, dto, name, Val::Bool(value));
    }
    if let Some(icon) = &record.icon {
        table_set(state, dto, "iconWidth", Val::Num(icon.width));
        table_set(state, dto, "iconHeight", Val::Num(icon.height));
        if let Some(scale) = icon.border_scale {
            table_set(state, dto, "borderScale", Val::Num(scale));
        }
    }
    state.pop();
    Ok(dto)
}
