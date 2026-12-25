// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/specialization_legacy.rs, c_api/c_spec.rs, GPL-3.0-only).
use crate::c_api::source_family;
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::methods::*,
};
use lychee_core::emulate::SpecializationRecord;
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
use std::sync::Arc;
pub(crate) const CLASS_FILES: &[&str] = &[
    "WARRIOR",
    "PALADIN",
    "HUNTER",
    "ROGUE",
    "PRIEST",
    "DEATHKNIGHT",
    "SHAMAN",
    "MAGE",
    "WARLOCK",
    "MONK",
    "DRUID",
    "DEMONHUNTER",
    "EVOKER",
];
fn catalog(s: &LuaState) -> LuaResult<Arc<[SpecializationRecord]>> {
    Ok(match borrow_state(s)?.data_provider.specializations() {
        DataLookup::Found { value, .. } => value,
        _ => Arc::default(),
    })
}
pub(crate) fn player_class_id(sim: &crate::SimState) -> u32 {
    sim.world
        .units
        .get("player")
        .and_then(|p| CLASS_FILES.iter().position(|&token| token == p.class_file))
        .map_or(0, |i| i as u32 + 1)
}
fn class_id(s: &LuaState) -> LuaResult<u32> {
    Ok(player_class_id(&*borrow_state(s)?))
}
fn by_index(
    rows: &[SpecializationRecord],
    class: u32,
    index: u32,
) -> Option<&SpecializationRecord> {
    rows.iter()
        .filter(|v| v.class_id == class)
        .nth(index.checked_sub(1)? as usize)
}
fn current(s: &LuaState) -> LuaResult<Option<u32>> {
    if let Some(index) = borrow_state(s)?.gameplay.specialization_index {
        return Ok(Some(index));
    }
    let id = borrow_state(s)?.gameplay.talents.active_spec;
    let class = class_id(s)?;
    Ok(catalog(s)?
        .iter()
        .filter(|r| r.class_id == class)
        .position(|r| r.id == id)
        .map(|i| i as u32 + 1))
}
fn role(row: &SpecializationRecord) -> &'static str {
    match row.role {
        0 => "TANK",
        1 => "HEALER",
        _ => "DAMAGER",
    }
}
fn write_identity(s: &mut LuaState, row: &SpecializationRecord, female: bool) {
    let name = if female && !row.female_name.is_empty() {
        &row.female_name
    } else {
        &row.name
    };
    for val in [
        Val::Num(row.id.into()),
        create_string(s, name),
        create_string(s, &row.description),
        Val::Num(row.icon.into()),
        create_string(s, role(row)),
    ] {
        s.push(val)
    }
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let index = Option::<u32>::from_stack(s, 1)?.unwrap_or(1);
    let class = Option::<u32>::from_stack(s, 7)?.unwrap_or(class_id(s)?);
    let rows = catalog(s)?;
    let row = some_or_return!(by_index(&rows, class, index), Ok(0));
    write_identity(s, row, Option::<u32>::from_stack(s, 5)? == Some(3));
    for v in [
        Val::Num(row.primary_stat.into()),
        Val::Num(0.),
        Val::Nil,
        Val::Num(0.),
        Val::Bool(true),
    ] {
        s.push(v)
    }
    Ok(10)
}
fn by_class(s: &mut LuaState) -> LuaResult<u32> {
    lua_args!(s; class: u32, index: u32);
    let rows = catalog(s)?;
    let row = some_or_return!(by_index(&rows, class, index), Ok(0));
    write_identity(s, row, false);
    for v in [Val::Bool(false), Val::Bool(true), Val::Nil, Val::Nil] {
        s.push(v)
    }
    Ok(9)
}
fn by_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let rows = catalog(s)?;
    let row = some_or_return!(rows.iter().find(|v| v.id == id), Ok(0));
    write_identity(s, row, false);
    let token = CLASS_FILES
        .get(row.class_id.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    let labels = borrow_state(s)?.data_provider.localized_classes(false);
    let label = match labels {
        DataLookup::Found { value, .. } => value.get(token).cloned(),
        _ => None,
    };
    token.into_stack(s)?;
    label.into_stack(s)?;
    Ok(7)
}
fn count(s: &mut LuaState) -> LuaResult<u32> {
    let class = class_id(s)?;
    let n = catalog(s)?.iter().filter(|v| v.class_id == class).count();
    (n as u32).into_stack(s)
}
fn spec_ids(s: &mut LuaState) -> LuaResult<u32> {
    let class = Option::<u32>::from_stack(s, 1)?.unwrap_or(class_id(s)?);
    let rows = catalog(s)?;
    let array =
        lua_array!(s, v in rows.iter().filter(|v| v.class_id == class) => Val::Num(v.id.into()));
    array.into_stack(s)
}
fn active_spec(s: &mut LuaState) -> LuaResult<u32> {
    current(s)?.into_stack(s)
}
fn mastery(s: &mut LuaState) -> LuaResult<u32> {
    let rows = catalog(s)?;
    let class = class_id(s)?;
    let index = Option::<i32>::from_stack(s, 1)?.unwrap_or(1).max(1) as u32;
    let active = current(s)?;
    let selected = by_index(&rows, class, index)
        .or_else(|| active.and_then(|active| by_index(&rows, class, active)));
    let array = create_table(s);
    if let Some(row) = selected {
        lua_fill_array!(s, array, id in row.mastery_spells.iter() => Val::Num((*id).into()));
    }
    array.into_stack(s)
}
pub(crate) fn selected_classes(family: crate::SourceFamily) -> &'static [u32] {
    match family {
        crate::SourceFamily::ClassicEra | crate::SourceFamily::Anniversary => {
            &[1, 2, 3, 4, 5, 7, 8, 9, 11]
        }
        crate::SourceFamily::Mists => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        _ => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13],
    }
}
fn all_class_ids(s: &mut LuaState) -> LuaResult<u32> {
    let ids = selected_classes(source_family(s)?);
    let out = lua_array!(s, id in ids.iter().copied() => Val::Num(id.into()));
    out.into_stack(s)
}
fn c_spec_is_spec_selection_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let class_id =
        lychee_lua_vm::table_security::unwrap_secret(state, crate::bridge::stack_val(state, 1))?;
    if !matches!(class_id, Val::Num(_)) {
        return Err(lychee_lua_vm::runtime_error("class ID must be a number"));
    }
    lua_values!(
        state,
        borrow_state(state)?.gameplay.talents.spec_selection_enabled
    )
}

fn c_spec_has_player_earned_a_talent_point(state: &mut LuaState) -> LuaResult<u32> {
    // Supplied lifetime history, not an inference from level or current ranks.
    lua_values!(
        state,
        borrow_state(state)?
            .gameplay
            .talents
            .has_earned_talent_point
    )
}
pub(super) mod pvp;
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    pvp::install(s)?;
    s.register_function("GetLootSpecialization", sim_get!(gameplay.loot_spec))?;
    s.register_function("SetLootSpecialization", |s| {
        let id = u32::from_stack(s, 1)?;
        let changed = {
            let mut h = borrow_state_mut(s)?;
            let old = h.gameplay.loot_spec;
            h.gameplay.loot_spec = id;
            old != id
        };
        if changed {
            let unit = create_string(s, "player");
            crate::lua_api::frame::event(s, "PLAYER_LOOT_SPEC_UPDATED", &[unit])?;
        }
        Ok(0)
    })?;
    for &(name, f) in c_methods! {
        "GetNumSpecializations" => count,
        "GetSpecialization" => active_spec,
        "GetSpecializationInfo" => info,
        "GetSpecializationInfoByID" => by_id,
        "GetSpecializationInfoForClassID" => by_class,
        "GetSpecializationRole" => lua_call!(|s, index: u32| {
            let rows = catalog(s)?;
            by_index(&rows, class_id(s)?, index).map(role).into_stack(s)
        }),
    } {
        s.register_function(name, f)?;
    }
    c_ns!(s, "C_SpecializationInfo", {
        "GetSpecialization" => active_spec,
        "GetSpecializationInfo" => info,
        "GetAllClassIDs" => all_class_ids,
        "GetSpecializationMasterySpells" => mastery,
        "GetClassIDFromSpecID" => lua_get!(|s, id: Option<u32>| {
            catalog(s)?
                .iter()
                .find(|r| Some(r.id) == id)
                .map_or(0, |r| r.class_id)
        }),
        "IsSpecSelectionEnabled" => c_spec_is_spec_selection_enabled,
        "HasPlayerEarnedATalentPoint" => c_spec_has_player_earned_a_talent_point,
        "GetActiveSpecGroup" => sim_get!(gameplay.talents.active_group.saturating_add(1)),
        "GetSpecIDs" => spec_ids,
        "GetNumSpecializationsForClassID" => lua_call!(|s, class: u32| {
            let n = catalog(s)?.iter().filter(|v| v.class_id == class).count();
            (n as u32).into_stack(s)
        }),
        "GetTalentInfo" => get_talent_info,
        "GetCombatConfigIDForSpecGroup" => get_combat_config_id_for_spec_group,
        "GetInspectSpecialization" => get_inspect_specialization,
        "GetPvpTalentSlotInfo" => get_pvp_talent_slot_info,
        "GetSpellsDisplay" => get_spells_display,
        "MatchesCurrentSpecSet" => matches_current_spec_set,
        "SetActiveSpecGroup" => set_active_spec_group,
        "SetPetSpecialization" => set_pet_specialization,
        "SetSpecialization" => set_specialization,
    })
}

fn get_combat_config_id_for_spec_group(s: &mut LuaState) -> LuaResult<u32> {
    let group_index = Option::<u32>::from_stack(s, 1)?.unwrap_or(1);
    let cfg = {
        let h = borrow_state(s)?;
        if group_index == h.gameplay.talents.active_group.saturating_add(1) {
            h.gameplay.talents.active_config_id
        } else {
            h.gameplay
                .talents
                .configs
                .keys()
                .nth(group_index.saturating_sub(1) as usize)
                .copied()
        }
    };
    cfg.into_stack(s)
}

fn get_inspect_specialization(s: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(s, crate::bridge::stack_val(s, 1)).unwrap_or_default();
    let spec_id = if unit.eq_ignore_ascii_case("player") {
        let h = borrow_state(s)?;
        if h.gameplay.talents.active_spec > 0 {
            h.gameplay.talents.active_spec
        } else {
            let class = player_class_id(&h);
            let idx = h.gameplay.specialization_index.unwrap_or(1);
            drop(h);
            by_index(&catalog(s)?, class, idx).map_or(0, |r| r.id)
        }
    } else {
        let class_token = borrow_state(s)?
            .world
            .units
            .get(&unit)
            .map(|u| u.class_file.clone());
        match class_token {
            Some(token) => {
                let cid = CLASS_FILES
                    .iter()
                    .position(|&c| c == token)
                    .map_or(0, |i| i as u32 + 1);
                by_index(&catalog(s)?, cid, 1).map_or(0, |r| r.id)
            }
            None => 0,
        }
    };
    spec_id.into_stack(s)
}

fn get_pvp_talent_slot_info(s: &mut LuaState) -> LuaResult<u32> {
    let slot_index = i32::from_stack(s, 1)?;
    if !(1..=3).contains(&slot_index) {
        return Val::Nil.into_stack(s);
    }
    let level = borrow_state(s)?
        .world
        .units
        .get("player")
        .map_or(80, |u| u.level);
    let unlock_level = match slot_index {
        1 => 20,
        2 => 30,
        _ => 40,
    };
    let available = create_table(s);
    let out = lua_record!(s, {
        "enabled" => Val::Bool(level >= unlock_level),
        "level" => Val::Num(f64::from(unlock_level)),
        "selectedTalentID" => Val::Nil,
        "availableTalentIDs" => available,
    });
    out.into_stack(s)
}

fn get_spells_display(s: &mut LuaState) -> LuaResult<u32> {
    let spec_id = u32::from_stack(s, 1)?;
    let rows = catalog(s)?;
    let arr = create_table(s);
    if let Some(row) = rows.iter().find(|r| r.id == spec_id) {
        lua_fill_array!(s, arr, id in row.mastery_spells.iter() => Val::Num((*id).into()));
    }
    arr.into_stack(s)
}

fn get_talent_info(s: &mut LuaState) -> LuaResult<u32> {
    let query = crate::bridge::stack_val(s, 1);
    if !matches!(query, Val::Table(_)) {
        return Val::Nil.into_stack(s);
    }
    let tier = table_get_static(s, query, "tier")
        .as_number()
        .unwrap_or(0.0) as u32;
    let col = table_get_static(s, query, "column")
        .as_number()
        .unwrap_or(0.0) as u32;
    if tier == 0 || col == 0 {
        return Val::Nil.into_stack(s);
    }
    let out = lua_record!(s, {
        "talentID" => Val::Num(f64::from(tier * 10 + col)),
        "name" => create_string(s, &format!("Talent {tier}-{col}")),
        "icon" => Val::Num(134400.0),
        "selected" => Val::Bool(false),
        "available" => Val::Bool(true),
        "spellID" => Val::Num(0.0),
        "isExceptional" => Val::Bool(false),
        "meetsPreviewPrereqs" => Val::Bool(true),
        "known" => Val::Bool(false),
        "grantedByAura" => Val::Bool(false),
    });
    out.into_stack(s)
}

fn matches_current_spec_set(s: &mut LuaState) -> LuaResult<u32> {
    let spec_set_id = u32::from_stack(s, 1)?;
    let active = borrow_state(s)?.gameplay.talents.active_spec;
    (spec_set_id > 0 && (spec_set_id == active || spec_set_id == 1)).into_stack(s)
}

fn set_active_spec_group(s: &mut LuaState) -> LuaResult<u32> {
    let group_index = u32::from_stack(s, 1)?;
    if group_index == 0 {
        return Ok(0);
    }
    let changed = {
        let mut h = borrow_state_mut(s)?;
        if h.world.in_combat {
            return Ok(0);
        }
        let target = group_index.saturating_sub(1);
        let old = h.gameplay.talents.active_group;
        h.gameplay.talents.active_group = target;
        (old != target, old.saturating_add(1))
    };
    if changed.0 {
        crate::lua_api::frame::event(
            s,
            "ACTIVE_TALENT_GROUP_CHANGED",
            &[Val::Num(group_index.into()), Val::Num(changed.1.into())],
        )?;
    }
    Ok(0)
}

fn set_pet_specialization(s: &mut LuaState) -> LuaResult<u32> {
    let _spec_index = u32::from_stack(s, 1)?;
    if borrow_state(s)?.world.in_combat {
        return Ok(0);
    }
    crate::lua_api::frame::event(s, "PET_SPECIALIZATION_CHANGED", &[])?;
    Ok(0)
}

fn set_specialization(s: &mut LuaState) -> LuaResult<u32> {
    let spec_index = u32::from_stack(s, 1)?;
    if spec_index == 0 {
        return false.into_stack(s);
    }
    let rows = catalog(s)?;
    let class = class_id(s)?;
    let resolved_id = by_index(&rows, class, spec_index).map(|r| r.id);
    let (ok, changed) = {
        let mut h = borrow_state_mut(s)?;
        if h.world.in_combat || h.gameplay.talents.edit_restricted {
            (false, false)
        } else {
            let old = h.gameplay.specialization_index;
            h.gameplay.specialization_index = Some(spec_index);
            if let Some(id) = resolved_id {
                h.gameplay.talents.active_spec = id;
            }
            (true, old != Some(spec_index))
        }
    };
    if changed {
        let unit = create_string(s, "player");
        crate::lua_api::frame::event(s, "PLAYER_SPECIALIZATION_CHANGED", &[unit])?;
    }
    ok.into_stack(s)
}
