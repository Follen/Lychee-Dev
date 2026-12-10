// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_spec.rs, lua_api/globals/real/pvp_talent_info.rs, GPL-3.0-only).
use super::*;
const GET_PVP_TALENT_INFO_USAGE: &str =
    "Usage: local talentInfo = C_SpecializationInfo.GetPvpTalentInfo(talentID)";
const GET_PVP_TALENT_SLOT_UNLOCK_LEVEL_USAGE: &str =
    "Usage: local requiredLevel = C_SpecializationInfo.GetPvpTalentSlotUnlockLevel(talentIndex)";
const GET_PVP_TALENT_UNLOCK_LEVEL_USAGE: &str =
    "Usage: local requiredLevel = C_SpecializationInfo.GetPvpTalentUnlockLevel(talentID)";
const IS_PVP_TALENT_LOCKED_USAGE: &str =
    "Usage: local locked = C_SpecializationInfo.IsPvpTalentLocked(talentID)";
const SET_PVP_TALENT_LOCKED_USAGE: &str =
    "Usage: C_SpecializationInfo.SetPvpTalentLocked(talentID, locked)";
const PVP_TALENT_INFO_BY_ID: &str = "GetPvpTalentInfoByID";
const PVP_TALENT_INFO_BY_ID_USAGE: &str =
    "Usage: GetPvpTalentInfoByID(talentID [, specGroupIndex, isInspect, inspectUnit])";
const PVP_TALENT_INFO_BY_ID_RETURN_COUNT: u32 = 11;
#[derive(Debug, Default, Clone)]
pub struct PvpTalentInfoRecord {
    pub talent_id: i32,
    pub name: String,
    /// VERIFIED (R88eu): the legacy global returns an icon value or nil.
    pub icon: Option<u32>,
    pub selected: bool,
    pub available: bool,
    pub spell_id: u32,
    /// VERIFIED (R88eu): the legacy global returns an unlocked flag or nil.
    pub unlocked: Option<bool>,
    /// INFERRED R88eu: the legacy global returns tier; absent host input defaults to zero.
    pub tier: i32,
    /// INFERRED R88eu: the legacy global returns column; absent host input defaults to zero.
    pub column: i32,
    pub known: bool,
    pub granted_by_aura: bool,
    pub dependencies_unmet: bool,
    pub dependencies_unmet_reason: Option<String>,
}
#[derive(Debug, Default, Clone)]
pub struct PvpTalentState {
    pub can_use: bool,
    pub failure_reason: String,
    pub has_unspent_slot: bool,
    pub has_new_talent: bool,
    /// Simulator-session lock set; native lifetime and persistence are unknown.
    pub locked_talent_ids: std::collections::HashSet<i32>,
    /// Host-supplied selected talent IDs in slot order.
    pub selected_talent_ids: Vec<i32>,
    /// Host-supplied slot unlock levels, keyed by talent slot.
    pub slot_unlock_levels: std::collections::HashMap<i32, i32>,
    /// Forever host-supplied PvP talent unlock levels, keyed by talent ID.
    pub talent_unlock_levels: std::collections::HashMap<i32, i32>,
    /// Host-supplied inspected talent IDs, keyed by unit token and slot.
    pub inspect_selected_talent_ids: std::collections::HashMap<(String, i32), i32>,
    /// Host-supplied `GetPvpTalentInfo` records; no records are seeded.
    pub info_by_id: std::collections::HashMap<i32, PvpTalentInfoRecord>,
}
fn get_all_selected_pvp_talent_ids(state: &mut LuaState) -> LuaResult<u32> {
    let selected = borrow_state(state)?
        .gameplay
        .pvp_talents
        .selected_talent_ids
        .clone();
    let result = create_table(state);
    for (index, talent_id) in selected.iter().enumerate() {
        crate::c_api::set_table_array(
            state,
            result,
            index as i64 + 1,
            Val::Num(f64::from(*talent_id)),
        );
    }
    state.push(result);
    Ok(1)
}

fn get_inspect_selected_pvp_talent(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let unit = String::from_stack(state, 1)?;
    let slot = i32::from_stack(state, 2)?;
    let selected = borrow_state(state)?
        .gameplay
        .pvp_talents
        .inspect_selected_talent_ids
        .get(&(unit, slot))
        .copied();
    state.push(selected.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn get_pvp_talent_slot_unlock_level(state: &mut LuaState) -> LuaResult<u32> {
    let talent_index = read_untainted_signed32_argument(
        state,
        1,
        "C_SpecializationInfo.GetPvpTalentSlotUnlockLevel",
        GET_PVP_TALENT_SLOT_UNLOCK_LEVEL_USAGE,
    )?;
    let level = borrow_state(state)?
        .gameplay
        .pvp_talents
        .slot_unlock_levels
        .get(&talent_index)
        .copied();
    state.push(level.map_or(Val::Nil, |level| Val::Num(f64::from(level))));
    Ok(1)
}

fn get_pvp_talent_unlock_level(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = read_untainted_signed32_argument(
        state,
        1,
        "C_SpecializationInfo.GetPvpTalentUnlockLevel",
        GET_PVP_TALENT_UNLOCK_LEVEL_USAGE,
    )?;
    let required_level = borrow_state(state)?
        .gameplay
        .pvp_talents
        .talent_unlock_levels
        .get(&talent_id)
        .copied();
    let result = required_level.map_or(Val::Nil, |level| Val::Num(f64::from(level)));
    state.push(result);
    Ok(1)
}

fn is_pvp_talent_locked(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = read_untainted_signed32_argument(
        state,
        1,
        "C_SpecializationInfo.IsPvpTalentLocked",
        IS_PVP_TALENT_LOCKED_USAGE,
    )?;
    let locked = borrow_state(state)?
        .gameplay
        .pvp_talents
        .locked_talent_ids
        .contains(&talent_id);
    state.push(Val::Bool(locked));
    Ok(1)
}

fn set_pvp_talent_locked(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = read_untainted_signed32_argument(
        state,
        1,
        "C_SpecializationInfo.SetPvpTalentLocked",
        SET_PVP_TALENT_LOCKED_USAGE,
    )?;
    let locked = read_untainted_truthy_argument(
        state,
        2,
        "C_SpecializationInfo.SetPvpTalentLocked",
        SET_PVP_TALENT_LOCKED_USAGE,
    )?;
    {
        let mut sim = borrow_state_mut(state)?;
        if locked {
            sim.gameplay.pvp_talents.locked_talent_ids.insert(talent_id);
        } else {
            sim.gameplay
                .pvp_talents
                .locked_talent_ids
                .remove(&talent_id);
        }
    }
    // INFERRED event; R88eq eq2 leaves event semantics UNKNOWN.
    dispatch_pvp_talent_update(state)
}

fn get_pvp_talent_info(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = read_untainted_signed32_argument(
        state,
        1,
        "C_SpecializationInfo.GetPvpTalentInfo",
        GET_PVP_TALENT_INFO_USAGE,
    )?;
    let record = borrow_state(state)?
        .gameplay
        .pvp_talents
        .info_by_id
        .get(&talent_id)
        .cloned();
    let Some(record) = record else {
        return Ok(0);
    };
    push_pvp_talent_info(state, &record);
    Ok(1)
}

fn push_pvp_talent_info(state: &mut LuaState, record: &PvpTalentInfoRecord) {
    let result = create_table(state);
    state.push(result);
    for (key, value) in pvp_talent_info_fields(state, record) {
        table_set(state, result, key, value);
    }
}

fn pvp_talent_info_fields(
    state: &mut LuaState,
    record: &PvpTalentInfoRecord,
) -> [(&'static str, Val); 11] {
    let name = Val::Str(state.gc.intern_string(record.name.as_bytes()));
    let reason = record
        .dependencies_unmet_reason
        .as_ref()
        .map_or(Val::Nil, |text| {
            Val::Str(state.gc.intern_string(text.as_bytes()))
        });
    let icon = record
        .icon
        .map_or(Val::Nil, |icon| Val::Num(f64::from(icon)));
    [
        ("talentID", Val::Num(f64::from(record.talent_id))),
        ("name", name),
        ("icon", icon),
        ("selected", Val::Bool(record.selected)),
        ("available", Val::Bool(record.available)),
        ("spellID", Val::Num(f64::from(record.spell_id))),
        ("unlocked", record.unlocked.map_or(Val::Nil, Val::Bool)),
        ("known", Val::Bool(record.known)),
        ("grantedByAura", Val::Bool(record.granted_by_aura)),
        ("dependenciesUnmet", Val::Bool(record.dependencies_unmet)),
        ("dependenciesUnmetReason", reason),
    ]
}

fn dispatch_pvp_talent_update(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED event; R88eq eq2 leaves event semantics UNKNOWN.
    crate::lua_api::frame::event(state, "PLAYER_PVP_TALENT_UPDATE", &[])?;
    Ok(0)
}

fn can_use_pvp_talent_ui(state: &mut LuaState) -> LuaResult<u32> {
    let (can_use, failure_reason) = {
        let sim = borrow_state(state)?;
        (
            sim.gameplay.pvp_talents.can_use,
            sim.gameplay.pvp_talents.failure_reason.clone(),
        )
    };
    let reason = state.gc.intern_string(failure_reason.as_bytes());
    state.push(Val::Bool(can_use));
    state.push(Val::Str(reason));
    Ok(2)
}

fn pvp_talent_alert_status(state: &mut LuaState) -> LuaResult<u32> {
    let (unspent, new_talent) = {
        let sim = borrow_state(state)?;
        (
            sim.gameplay.pvp_talents.has_unspent_slot,
            sim.gameplay.pvp_talents.has_new_talent,
        )
    };
    state.push(Val::Bool(unspent));
    state.push(Val::Bool(new_talent));
    Ok(2)
}
pub fn publish_pvp_talent_info_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = i32::from_stack(state, 1)
        .map_err(|_| bad_argument(1, PVP_TALENT_INFO_BY_ID, PVP_TALENT_INFO_BY_ID_USAGE))?;
    if talent_id == 0 {
        return Ok(0);
    }
    let record = borrow_state(state)?
        .gameplay
        .pvp_talents
        .info_by_id
        .get(&talent_id)
        .cloned();
    let Some(record) = record else {
        return Ok(0);
    };

    push_pvp_talent_info_by_id_result(state, &record);
    Ok(PVP_TALENT_INFO_BY_ID_RETURN_COUNT)
}

fn push_pvp_talent_info_by_id_result(state: &mut LuaState, record: &PvpTalentInfoRecord) {
    let name = Val::Str(state.gc.intern_string(record.name.as_bytes()));
    for value in [
        Val::Num(f64::from(record.talent_id)),
        name,
        record
            .icon
            .map_or(Val::Nil, |icon| Val::Num(f64::from(icon))),
        Val::Bool(record.selected),
        Val::Bool(record.available),
        Val::Num(f64::from(record.spell_id)),
        record.unlocked.map_or(Val::Nil, Val::Bool),
        Val::Num(f64::from(record.tier)),
        Val::Num(f64::from(record.column)),
        Val::Bool(record.known),
        Val::Bool(record.granted_by_aura),
    ] {
        state.push(value);
    }
}
pub(crate) fn read_untainted_value(
    state: &LuaState,
    index: i32,
    function: &str,
    usage: &str,
) -> LuaResult<(Val, bool)> {
    let original = crate::bridge::stack_val(state, index);
    if matches!(original, Val::Nil) {
        return Err(bad_argument(index, function, usage));
    }
    let marked = lychee_lua_vm::table_security::is_secret_value(state, original);
    let value = lychee_lua_vm::table_security::unwrap_secret(state, original).map_err(|_| {
        let denied = format!(
            "{usage}. Secret values are only allowed during untainted execution for this argument."
        );
        bad_argument(index, function, &denied)
    })?;
    Ok((value, marked))
}

pub(crate) fn read_untainted_signed32_argument(
    state: &LuaState,
    index: i32,
    function: &str,
    usage: &str,
) -> LuaResult<i32> {
    let (value, marked) = read_untainted_value(state, index, function, usage)?;
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(reference) if !marked => state
            .gc
            .string_arena
            .get(reference)
            .and_then(|string| std::str::from_utf8(string.data()).ok()?.trim().parse().ok()),
        _ => None,
    };
    let in_range = |number: &f64| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(number);
    let range_error = || {
        let range = format!(
            "outside of expected range {} to {} - {usage}",
            i32::MIN,
            i32::MAX
        );
        bad_argument(index, function, &range)
    };
    number
        .filter(in_range)
        .map(|number| number.trunc() as i32)
        .ok_or_else(range_error)
}

pub(crate) fn read_untainted_truthy_argument(
    state: &LuaState,
    index: i32,
    function: &str,
    usage: &str,
) -> LuaResult<bool> {
    let (value, _) = read_untainted_value(state, index, function, usage)?;
    if matches!(value, Val::Nil) {
        return Err(bad_argument(index, function, usage));
    }
    Ok(!matches!(value, Val::Bool(false)))
}

pub(crate) fn bad_argument(index: i32, function: &str, reason: &str) -> lychee_lua_vm::LuaError {
    lychee_lua_vm::runtime_error(format!("bad argument #{index} to '{function}' ({reason})"))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    state.register_function(PVP_TALENT_INFO_BY_ID, publish_pvp_talent_info_by_id)?;
    crate::c_api::register_namespace(
        state,
        "C_SpecializationInfo",
        &[
            (
                "GetAllSelectedPvpTalentIDs",
                get_all_selected_pvp_talent_ids,
            ),
            (
                "GetInspectSelectedPvpTalent",
                get_inspect_selected_pvp_talent,
            ),
            (
                "GetPvpTalentSlotUnlockLevel",
                get_pvp_talent_slot_unlock_level,
            ),
            ("GetPvpTalentUnlockLevel", get_pvp_talent_unlock_level),
            ("IsPvpTalentLocked", is_pvp_talent_locked),
            ("SetPvpTalentLocked", set_pvp_talent_locked),
            ("GetPvpTalentAlertStatus", pvp_talent_alert_status),
            ("CanPlayerUsePVPTalentUI", can_use_pvp_talent_ui),
            ("GetPvpTalentInfo", get_pvp_talent_info),
        ],
    )
}
