// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/specialization_legacy.rs, c_api/c_spec.rs, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::methods::*,
};
use lychee_core::emulate::SpecializationRecord;
use lychee_lua_vm::{LuaApiMut, LuaResult, RustFn, Val, vm::state::LuaState};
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
    let Some(row) = by_index(&rows, class, index) else {
        return Ok(0);
    };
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
    let class = u32::from_stack(s, 1)?;
    let index = u32::from_stack(s, 2)?;
    let rows = catalog(s)?;
    let Some(row) = by_index(&rows, class, index) else {
        return Ok(0);
    };
    write_identity(s, row, false);
    for v in [Val::Bool(false), Val::Bool(true), Val::Nil, Val::Nil] {
        s.push(v)
    }
    Ok(9)
}
fn by_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let rows = catalog(s)?;
    let Some(row) = rows.iter().find(|v| v.id == id) else {
        return Ok(0);
    };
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
fn num_for_class(s: &mut LuaState) -> LuaResult<u32> {
    let class = u32::from_stack(s, 1)?;
    let n = catalog(s)?.iter().filter(|v| v.class_id == class).count();
    (n as u32).into_stack(s)
}
fn spec_ids(s: &mut LuaState) -> LuaResult<u32> {
    let class = Option::<u32>::from_stack(s, 1)?.unwrap_or(class_id(s)?);
    let rows = catalog(s)?;
    let array = create_table(s);
    for (i, v) in rows.iter().filter(|v| v.class_id == class).enumerate() {
        super::set_table_array(s, array, i as i64 + 1, Val::Num(v.id.into()))
    }
    array.into_stack(s)
}
fn spec_role(s: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(s, 1)?;
    let rows = catalog(s)?;
    by_index(&rows, class_id(s)?, index).map(role).into_stack(s)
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
        for (i, id) in row.mastery_spells.iter().enumerate() {
            super::set_table_array(s, array, i as i64 + 1, Val::Num((*id).into()));
        }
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
    let ids = selected_classes(borrow_state(s)?.profile.source_family);
    let out = create_table(s);
    for (index, id) in ids.iter().copied().enumerate() {
        super::set_table_array(s, out, index as i64 + 1, Val::Num(id.into()));
    }
    out.into_stack(s)
}
fn class_for_spec(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?;
    let class_id = catalog(s)?
        .iter()
        .find(|r| Some(r.id) == id)
        .map_or(0, |r| r.class_id);
    class_id.into_stack(s)
}
fn c_spec_is_spec_selection_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let class_id =
        lychee_lua_vm::table_security::unwrap_secret(state, crate::bridge::stack_val(state, 1))?;
    if !matches!(class_id, Val::Num(_)) {
        return Err(lychee_lua_vm::runtime_error("class ID must be a number"));
    }
    let enabled = borrow_state(state)?.gameplay.talents.spec_selection_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn c_spec_has_player_earned_a_talent_point(state: &mut LuaState) -> LuaResult<u32> {
    // Supplied lifetime history, not an inference from level or current ranks.
    let has_earned = borrow_state(state)?
        .gameplay
        .talents
        .has_earned_talent_point;
    state.push(Val::Bool(has_earned));
    Ok(1)
}
pub(super) mod pvp;
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    pvp::install(s)?;
    s.register_function("GetLootSpecialization", |s| {
        let v = borrow_state(s)?.gameplay.loot_spec;
        v.into_stack(s)
    })?;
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
    for (name, f) in [
        ("GetNumSpecializations", count as RustFn),
        ("GetSpecialization", active_spec),
        ("GetSpecializationInfo", info),
        ("GetSpecializationInfoByID", by_id),
        ("GetSpecializationInfoForClassID", by_class),
        ("GetSpecializationRole", spec_role),
    ] {
        s.register_function(name, f)?;
    }
    super::register_namespace(
        s,
        "C_SpecializationInfo",
        &[
            ("GetSpecialization", active_spec),
            ("GetSpecializationInfo", info),
            ("GetAllClassIDs", all_class_ids),
            ("GetSpecializationMasterySpells", mastery),
            ("GetClassIDFromSpecID", class_for_spec),
            ("IsSpecSelectionEnabled", c_spec_is_spec_selection_enabled),
            (
                "HasPlayerEarnedATalentPoint",
                c_spec_has_player_earned_a_talent_point,
            ),
            ("GetActiveSpecGroup", |s| {
                let group = borrow_state(s)?
                    .gameplay
                    .talents
                    .active_group
                    .saturating_add(1);
                group.into_stack(s)
            }),
            ("GetSpecIDs", spec_ids),
            ("GetNumSpecializationsForClassID", num_for_class),
        ],
    )
}
