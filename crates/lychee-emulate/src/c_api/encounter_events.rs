// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/encounter_events.rs, GPL-3.0-only).
use crate::{
    bridge::{IntoStack, stack_val},
    lua_api::{
        encoding::json_to_lua_value,
        methods::{table_get, val_to_string},
        sim, sim_mut,
    },
};
use lychee_lua_vm::Val;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde_json::Value;
use std::collections::BTreeMap;
#[derive(Default)]
pub struct EncounterEvent {
    pub color: Option<[Option<f64>; 4]>,
    pub sounds: BTreeMap<i32, Value>,
}
fn id(s: &LuaState, slot: i32) -> Option<u32> {
    match stack_val(s, slot) {
        Val::Num(n) if n > 0. && n <= u32::MAX as f64 => Some(n as u32),
        v @ Val::Str(_) => val_to_string(s, v)?.parse().ok().filter(|n| *n > 0),
        _ => None,
    }
}
fn trigger(s: &LuaState) -> Option<i32> {
    match stack_val(s, 2) {
        Val::Num(n) if (0.0..=i32::MAX as f64).contains(&n) => Some(n as i32),
        v @ Val::Str(_) => val_to_string(s, v)?.parse().ok().filter(|n| *n >= 0),
        _ => None,
    }
}
fn color_json(c: [Option<f64>; 4]) -> Value {
    Value::Object(
        ["r", "g", "b", "a"]
            .into_iter()
            .zip(c)
            .filter_map(|(k, v)| Some((k.to_owned(), v?.into())))
            .collect(),
    )
}
fn get_color(s: &mut LuaState) -> LuaResult<u32> {
    let color = id(s, 1).and_then(|i| sim(s).ok()?.gameplay.encounter_events.get(&i)?.color);
    if let Some(color) = color {
        let value = json_to_lua_value(s, color_json(color));
        value.into_stack(s)
    } else {
        Ok(0)
    }
}
fn set_color(s: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = id(s, 1) else { return Ok(0) };
    let input = stack_val(s, 2);
    let color = matches!(input, Val::Table(_)).then(|| {
        ["r", "g", "b", "a"].map(|k| match table_get(s, input, k) {
            Val::Num(n) => Some(n),
            _ => None,
        })
    });
    if let Some(row) = sim_mut(s)?.gameplay.encounter_events.get_mut(&id) {
        row.color = color
    }
    Ok(0)
}
fn sound(s: &LuaState) -> Option<Value> {
    sim(s)
        .ok()?
        .gameplay
        .encounter_events
        .get(&id(s, 1)?)?
        .sounds
        .get(&trigger(s)?)
        .cloned()
}
fn set_sound(s: &mut LuaState) -> LuaResult<u32> {
    let Some((i, t)) = id(s, 1).zip(trigger(s)) else {
        return Ok(0);
    };
    let input = stack_val(s, 3);
    let sound = matches!(input, Val::Table(_)).then(|| {
        let map = ["file", "channel", "volume"]
            .into_iter()
            .filter_map(|k| {
                let v = table_get(s, input, k);
                let v = match v {
                    Val::Str(_) => val_to_string(s, v)?.into(),
                    Val::Num(n) => n.into(),
                    _ => return None,
                };
                Some((k.into(), v))
            })
            .collect();
        Value::Object(map)
    });
    if let Some(row) = sim_mut(s)?.gameplay.encounter_events.get_mut(&i) {
        if let Some(v) = sound {
            row.sounds.insert(t, v);
        } else {
            row.sounds.remove(&t);
        }
    }
    Ok(0)
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = id(s, 1) else { return Ok(0) };
    let host = sim(s)?;
    let Some(row) = host.gameplay.encounter_events.get(&id) else {
        return Ok(0);
    };
    let mut v = serde_json::json!({"encounterEventID":id});
    if let Some(c) = row.color {
        v["color"] = color_json(c);
    }
    if let Some(sound) = row.sounds.get(&0) {
        v["sound"] = sound.clone();
    }
    drop(host);
    json_to_lua_value(s, v).into_stack(s)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_EncounterEvents",
        &[
            ("GetEventList", |s| {
                let ids = sim(s)?
                    .gameplay
                    .encounter_events
                    .keys()
                    .copied()
                    .collect::<Vec<_>>();
                json_to_lua_value(s, ids.into()).into_stack(s)
            }),
            ("GetEventInfo", info),
            ("HasEventInfo", |s| {
                let found = id(s, 1).is_some_and(|i| {
                    sim(s).is_ok_and(|host| host.gameplay.encounter_events.contains_key(&i))
                });
                found.into_stack(s)
            }),
            ("GetEventColor", get_color),
            ("SetEventColor", set_color),
            ("GetEventSound", |s| match sound(s) {
                Some(v) => json_to_lua_value(s, v).into_stack(s),
                None => Ok(0),
            }),
            ("SetEventSound", set_sound),
            ("PlayEventSound", |s| {
                if sound(s).is_none() {
                    return Ok(0);
                }
                let mut h = sim_mut(s)?;
                h.gameplay.encounter_sound_handle =
                    h.gameplay.encounter_sound_handle.saturating_add(1);
                let handle = h.gameplay.encounter_sound_handle;
                drop(h);
                handle.into_stack(s)
            }),
        ],
    )
}
