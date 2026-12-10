// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_loss_of_control, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    c_api::gameplay::ActiveLossOfControlData,
    lua_api::{
        methods::{create_string, create_table, table_set},
        sim,
    },
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_LossOfControl",
        &[
            ("GetActiveLossOfControlData", query_player_data),
            ("GetActiveLossOfControlDataCount", query_player_count),
            ("GetActiveLossOfControlDataByUnit", query_unit_data),
            ("GetActiveLossOfControlDataCountByUnit", query_unit_count),
        ],
    )?;
    crate::c_api::register_namespace(
        state,
        "C_IncomingSummon",
        &[
            ("HasIncomingSummon", |s| {
                let v = status(s)?;
                s.push(Val::Bool(v != 0));
                Ok(1)
            }),
            ("IncomingSummonStatus", |s| {
                let v = status(s)?;
                s.push(Val::Num(f64::from(v)));
                Ok(1)
            }),
        ],
    )
}
fn status(s: &LuaState) -> LuaResult<u8> {
    let unit = String::from_stack(s, 1)?;
    Ok(sim(s)?
        .gameplay
        .summon_status
        .get(&unit)
        .copied()
        .unwrap_or_default())
}
pub(crate) fn query_player_data(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    push_entry(state, "player", index)
}

pub(crate) fn query_unit_data(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    let index = i32::from_stack(state, 2)?;
    push_entry(state, &unit, index)
}

pub(crate) fn query_player_count(state: &mut LuaState) -> LuaResult<u32> {
    push_count(state, "player")
}

pub(crate) fn query_unit_count(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    push_count(state, &unit)
}

fn push_count(state: &mut LuaState, unit: &str) -> LuaResult<u32> {
    let count = sim(state)?
        .gameplay
        .active_loss_of_control
        .get(unit)
        .map_or(0, Vec::len);
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn read_entry(
    state: &LuaState,
    unit: &str,
    index: i32,
) -> LuaResult<Option<ActiveLossOfControlData>> {
    if index <= 0 {
        return Ok(None);
    }
    Ok(sim(state)?
        .gameplay
        .active_loss_of_control
        .get(unit)
        .and_then(|entries| entries.get(index as usize - 1))
        .cloned())
}

fn push_entry(state: &mut LuaState, unit: &str, index: i32) -> LuaResult<u32> {
    let Some(entry) = read_entry(state, unit, index)? else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let data = create_table(state);
    for (key, text) in [
        ("locType", &entry.loc_type),
        ("displayText", &entry.display_text),
    ] {
        let value = create_string(state, text);
        table_set(state, data, key, value);
    }
    for (key, value) in numeric_fields(&entry) {
        table_set(state, data, key, value.map_or(Val::Nil, Val::Num));
    }
    state.push(data);
    Ok(1)
}

fn numeric_fields(entry: &ActiveLossOfControlData) -> [(&'static str, Option<f64>); 9] {
    [
        ("spellID", Some(entry.spell_id)),
        ("iconTexture", Some(entry.icon_texture)),
        ("startTime", entry.start_time),
        ("timeRemaining", entry.time_remaining),
        ("duration", entry.duration),
        ("lockoutSchool", Some(entry.lockout_school)),
        ("priority", Some(entry.priority)),
        ("displayType", Some(entry.display_type)),
        ("auraInstanceID", entry.aura_instance_id),
    ]
}
