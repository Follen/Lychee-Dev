// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_death_recap.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val},
    c_api::set_table_array,
    lua_api::methods::{
        borrow_state, call_function_state, create_string, create_table, table_get, table_set,
        val_to_string,
    },
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_DeathRecap",
        &[
            ("GetRecapEvents", get_recap_events),
            ("HasRecapEvents", has_recap_events),
            ("GetRecapLink", get_recap_link),
            ("GetRecapMaxHealth", get_recap_max_health),
            ("GetKillingBlows", c_death_recap_get_killing_blows),
            (
                "GetMostRecentDeathRecap",
                c_death_recap_get_most_recent_death_recap,
            ),
        ],
    )
}
#[derive(Debug, Clone)]
pub struct KillingBlowInfo {
    /// Spell or ability ID responsible for the killing blow.
    pub spell_id: u32,
    /// Display name of the spell/ability (may be empty if unknown).
    pub ability_name: String,
    /// Name of the caster that delivered the blow.
    pub caster_name: String,
    /// Raw damage or healing amount for the killing hit.
    pub amount: i64,
    /// True when the hit was an overkill (damage > remaining health).
    pub is_overkill: bool,
}

/// One host-supplied death recap event.
#[derive(Debug, Clone)]
pub struct DeathRecapEventInfo {
    pub current_hp: u64,
    pub amount: Option<i64>,
    pub timestamp: Option<f64>,
    pub source_guid: Option<String>,
}

/// One death event on the `SimState.death_recaps` list. Each entry
/// represents a single death and carries zero or more killing blows.
/// Drives `C_DeathRecap.GetKillingBlows` (blows for the most recent
/// entry) and `C_DeathRecap.GetMostRecentDeathRecap`.
#[derive(Debug, Clone)]
pub struct DeathRecapEntry {
    /// Internal recap id — mirrors the `recapID` concept used by
    /// `C_DeathRecap.GetRecapEvents`; 1-based.
    pub recap_id: u32,
    /// Whether the host marks this recap eligible for the default lookup.
    pub default_eligible: bool,
    /// Host-supplied events in recap order.
    pub events: Vec<DeathRecapEventInfo>,
    /// Host snapshot of maximum health at death, not current player health.
    pub max_health: u64,
    /// Zone / encounter name where the player died (informational).
    pub zone_name: String,
    /// Killing blows list (ordered from most damaging to least).
    pub killing_blows: Vec<KillingBlowInfo>,
}
fn read_recap_id(state: &LuaState) -> LuaResult<Option<i32>> {
    let value = stack_val(state, 1);
    if value == Val::Nil {
        return Ok(None);
    }
    let number = match value {
        Val::Num(number) => number,
        Val::Str(_) => val_to_string(state, value)
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0.0),
        _ => 0.0,
    };
    if !number.is_finite() || number < i32::MIN as f64 || number > i32::MAX as f64 {
        return Err(lychee_lua_vm::runtime_error(format!(
            "integer overflow attempting to store {number}"
        )));
    }
    Ok(Some(number as i32))
}

fn read_strict_recap_id(state: &LuaState, usage: &str) -> LuaResult<Option<i32>> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    if value == Val::Nil {
        return Ok(None);
    }
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => val_to_string(state, value).and_then(|text| text.trim().parse().ok()),
        _ => None,
    }
    .ok_or_else(|| lychee_lua_vm::runtime_error(usage))?;
    if !number.is_finite() || number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        return Err(lychee_lua_vm::runtime_error(format!(
            "integer overflow attempting to store {number}"
        )));
    }
    Ok(Some(number as i32))
}

fn find_recap(recaps: &[DeathRecapEntry], id: Option<i32>) -> Option<&DeathRecapEntry> {
    let mut retained = recaps.iter().rev().take(60);
    match id {
        Some(id) => retained.find(|entry| i64::from(entry.recap_id) == i64::from(id)),
        None => retained.find(|entry| entry.default_eligible),
    }
}

fn has_recap_events(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_strict_recap_id(
        state,
        "Usage: local hasEvents = C_DeathRecap.HasRecapEvents([recapID])",
    )?;
    let found = find_recap(&borrow_state(state)?.gameplay.death_recaps, id).is_some();
    state.push(Val::Bool(found));
    Ok(1)
}

fn get_recap_link(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_strict_recap_id(
        state,
        "Usage: local link = C_DeathRecap.GetRecapLink([recapID])",
    )?;
    let recap_id =
        find_recap(&borrow_state(state)?.gameplay.death_recaps, id).map(|entry| entry.recap_id);
    let globals = Val::Table(state.global);
    let result = match recap_id {
        Some(recap_id) => {
            let template = table_get(state, globals, "DEATH_RECAP_LINK");
            let strings = table_get(state, globals, "string");
            let format = table_get(state, strings, "format");
            call_function_state(state, format, &[template, Val::Num(f64::from(recap_id))])?
        }
        None => table_get(state, globals, "DEATH_RECAP_TEXT"),
    };
    state.push(result);
    Ok(1)
}

fn get_recap_events(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_recap_id(state)?;
    let events = {
        let sim = borrow_state(state)?;
        find_recap(&sim.gameplay.death_recaps, id)
            .map(|entry| entry.events.iter().take(10).cloned().collect::<Vec<_>>())
    };
    let Some(events) = events else {
        return Ok(0);
    };
    let array = create_table(state);
    for (index, event) in events.iter().enumerate() {
        let item = recap_event_table(state, event);
        set_table_array(state, array, index as i64 + 1, item);
    }
    state.push(array);
    Ok(1)
}

fn recap_event_table(state: &mut LuaState, event: &DeathRecapEventInfo) -> Val {
    let item = create_table(state);
    table_set(state, item, "currentHP", Val::Num(event.current_hp as f64));
    if let Some(amount) = event.amount {
        table_set(state, item, "amount", Val::Num(amount as f64));
        // INFERRED (R88h141): the thin host damage record supplies no spell.
        // The original consumer gives a swing its localized action label.
        let action = create_string(state, "SWING_DAMAGE");
        table_set(state, item, "event", action);
    }
    if let Some(timestamp) = event.timestamp {
        table_set(state, item, "timestamp", Val::Num(timestamp));
    }
    if let Some(source_guid) = &event.source_guid {
        let value = create_string(state, source_guid);
        table_set(state, item, "sourceGUID", value);
    }
    item
}

fn get_recap_max_health(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?;
    let maximum = {
        let sim = borrow_state(state)?;
        let entry = match id {
            Some(id) => sim
                .gameplay
                .death_recaps
                .iter()
                .find(|entry| entry.recap_id == id),
            None => sim.gameplay.death_recaps.last(),
        };
        // INFERRED: omitted recap selects the newest; missing recap returns zero.
        entry.map_or(0, |entry| entry.max_health)
    };
    state.push(Val::Num(maximum as f64));
    Ok(1)
}

fn c_death_recap_get_killing_blows(state: &mut LuaState) -> LuaResult<u32> {
    let blows: Vec<KillingBlowInfo> = borrow_state(state)?
        .gameplay
        .death_recaps
        .last()
        .map(|e| e.killing_blows.clone())
        .unwrap_or_default();
    let array = create_table(state);
    for (i, blow) in blows.iter().enumerate() {
        let entry = push_killing_blow_table(state, blow);
        set_table_array(state, array, i as i64 + 1, entry);
    }
    state.push(array);
    Ok(1)
}

fn c_death_recap_get_most_recent_death_recap(state: &mut LuaState) -> LuaResult<u32> {
    let entry: Option<DeathRecapEntry> = borrow_state(state)?.gameplay.death_recaps.last().cloned();
    match entry {
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
        Some(recap) => {
            let t = create_table(state);
            table_set(state, t, "recapID", Val::Num(recap.recap_id as f64));
            let zone = create_string(state, &recap.zone_name);
            table_set(state, t, "zoneName", zone);
            let blows_array = create_table(state);
            for (i, blow) in recap.killing_blows.iter().enumerate() {
                let blow_t = push_killing_blow_table(state, blow);
                set_table_array(state, blows_array, i as i64 + 1, blow_t);
            }
            table_set(state, t, "killingBlows", blows_array);
            state.push(t);
            Ok(1)
        }
    }
}

fn push_killing_blow_table(state: &mut LuaState, blow: &KillingBlowInfo) -> Val {
    let t = create_table(state);
    table_set(state, t, "spellID", Val::Num(blow.spell_id as f64));
    let ability_name = create_string(state, &blow.ability_name);
    table_set(state, t, "abilityName", ability_name);
    let caster_name = create_string(state, &blow.caster_name);
    table_set(state, t, "casterName", caster_name);
    table_set(state, t, "amount", Val::Num(blow.amount as f64));
    table_set(state, t, "isOverkill", Val::Bool(blow.is_overkill));
    t
}
