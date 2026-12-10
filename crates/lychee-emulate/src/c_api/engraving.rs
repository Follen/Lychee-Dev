// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_engraving.rs, c_api/engraving_inputs.rs, GPL-3.0-only).
use super::set_table_array;
use crate::{SourceFamily, bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::collections::HashMap;

/// Pinned EngravingInfoDocumentation.lua:329-340 (Mists).
#[derive(Clone, Debug, PartialEq)]
pub struct EngravingData {
    pub skill_line_ability_id: i32,
    pub item_enchantment_id: i32,
    pub name: String,
    pub icon_texture: i32,
    pub equipment_slot: i32,
    pub level: i32,
    pub learned_ability_spell_ids: Vec<i32>,
}

/// Simulator-supplied query inputs, local to one environment.
#[derive(Default)]
pub struct EngravingInputs {
    pub enabled: Option<bool>,
    /// Mists engraving mode; native client default is false.
    pub mode_enabled: bool,
    pub current_rune: Option<Option<EngravingData>>,
    pub inventory_eligibility: HashMap<(i32, i32), bool>,
    pub inventory_runes: HashMap<(i32, i32), Option<EngravingData>>,
    pub current_cast_eligibility: HashMap<(i32, i32), bool>,
    /// Request count only; no inferred native catalog refresh policy.
    pub refresh_requests: usize,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let family = borrow_state(state)?.profile.source_family;
    if !matches!(
        family,
        SourceFamily::Mists | SourceFamily::ClassicEra | SourceFamily::Anniversary
    ) {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_Engraving",
        &[("IsEngravingEnabled", is_engraving_enabled)],
    )?;
    if family != SourceFamily::Mists {
        return Ok(());
    }
    {
        let mut s = borrow_state_mut(state)?;
        s.gameplay.engraving.enabled.get_or_insert(false);
        s.gameplay.engraving.current_rune.get_or_insert(None);
    }
    super::register_namespace(
        state,
        "C_Engraving",
        &[
            ("GetEngravingModeEnabled", get_mode_enabled),
            ("SetEngravingModeEnabled", set_mode_enabled),
            ("GetCurrentRuneCast", get_current_rune),
            ("IsInventorySlotEngravable", is_slot_engravable),
            ("GetRuneForInventorySlot", get_slot_rune),
            (
                "IsInventorySlotEngravableByCurrentRuneCast",
                is_slot_engravable_by_current_cast,
            ),
            ("RefreshRunesList", record_refresh_request),
        ],
    )
}
fn require_supplied<T>(input: Option<T>, query: &str) -> LuaResult<T> {
    input.ok_or_else(|| runtime_error(format!("C_Engraving.{query}: unsupplied input")))
}

fn is_engraving_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let input = borrow_state(state)?.gameplay.engraving.enabled;
    let enabled = if matches!(
        borrow_state(state)?.profile.source_family,
        SourceFamily::ClassicEra | SourceFamily::Anniversary
    ) {
        // Era/Anniversary default: user-decided, not native evidence.
        input.unwrap_or(false)
    } else {
        require_supplied(input, "IsEngravingEnabled")?
    };
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn get_mode_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?.gameplay.engraving.mode_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn set_mode_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    borrow_state_mut(state)?.gameplay.engraving.mode_enabled = enabled;
    crate::lua_api::frame::event(state, "ENGRAVING_MODE_CHANGED", &[Val::Bool(enabled)])?;
    Ok(0)
}

fn get_current_rune(state: &mut LuaState) -> LuaResult<u32> {
    let input = borrow_state(state)?.gameplay.engraving.current_rune.clone();
    let rune = require_supplied(input, "GetCurrentRuneCast")?;
    push_optional_rune(state, rune.as_ref())
}

fn read_inventory_slot(state: &LuaState) -> LuaResult<(i32, i32)> {
    Ok((i32::from_stack(state, 1)?, i32::from_stack(state, 2)?))
}

fn is_slot_engravable(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_inventory_slot(state)?;
    let input = borrow_state(state)?
        .gameplay
        .engraving
        .inventory_eligibility
        .get(&slot)
        .copied();
    let eligible = require_supplied(input, "IsInventorySlotEngravable")?;
    state.push(Val::Bool(eligible));
    Ok(1)
}

fn is_slot_engravable_by_current_cast(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_inventory_slot(state)?;
    let input = borrow_state(state)?
        .gameplay
        .engraving
        .current_cast_eligibility
        .get(&slot)
        .copied();
    let eligible = require_supplied(input, "IsInventorySlotEngravableByCurrentRuneCast")?;
    state.push(Val::Bool(eligible));
    Ok(1)
}

fn get_slot_rune(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_inventory_slot(state)?;
    let input = borrow_state(state)?
        .gameplay
        .engraving
        .inventory_runes
        .get(&slot)
        .cloned();
    let rune = require_supplied(input, "GetRuneForInventorySlot")?;
    push_optional_rune(state, rune.as_ref())
}

fn push_optional_rune(state: &mut LuaState, rune: Option<&EngravingData>) -> LuaResult<u32> {
    let value = rune.map_or(Val::Nil, |rune| encode_rune(state, rune));
    state.push(value);
    Ok(1)
}

/// Full pinned EngravingData declaration: EngravingInfoDocumentation.lua:329-340.
fn encode_rune(state: &mut LuaState, rune: &EngravingData) -> Val {
    let row = create_table(state);
    for (name, value) in [
        ("skillLineAbilityID", rune.skill_line_ability_id),
        ("itemEnchantmentID", rune.item_enchantment_id),
        ("iconTexture", rune.icon_texture),
        ("equipmentSlot", rune.equipment_slot),
        ("level", rune.level),
    ] {
        table_set(state, row, name, Val::Num(value as f64));
    }
    let name = create_string(state, &rune.name);
    table_set(state, row, "name", name);
    let spells = create_table(state);
    for (index, spell) in rune.learned_ability_spell_ids.iter().enumerate() {
        set_table_array(state, spells, index as i64 + 1, Val::Num(*spell as f64));
    }
    table_set(state, row, "learnedAbilitySpellIDs", spells);
    row
}

fn record_refresh_request(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.engraving.refresh_requests += 1;
    Ok(0)
}
