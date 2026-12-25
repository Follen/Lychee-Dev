// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::c_api::source_family;
pub(crate) mod action_bar;
mod action_bar_pages;
mod extended;
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{create_string, table_set, val_to_string};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
#[derive(Default)]
pub struct PendingTarget {
    pub spell_id: u32,
    pub enchanting: bool,
    pub upgrade_track: bool,
    pub replaces_bonus: bool,
    pub item_condition: bool,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    action_bar_pages::install(state)?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_Spell", {
            "TargetSpellIsEnchanting" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.enchanting)),
            "TargetSpellJumpsUpgradeTrack" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.upgrade_track)),
            "TargetSpellReplacesBonusTree" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.replaces_bonus)),
        })?;
    }
    action_bar::install(state)?;
    if source_family(state)?.is_mainline_family() {
        c_ns!(state, "C_Traits", {
            "GetSystemIDByTreeID" => |s| {
                let id = u32::from_stack(s, 1)?;
                let DataLookup::Found { value, .. } = sim(s)?.data_provider.trait_tree_system(id)
                else {
                    return Ok(0);
                };
                value.into_stack(s)
            },
        })?;
    }
    c_ns!(state, "C_SpecializationInfo", {
        "GetSpecialization" => sim_get!(gameplay.specialization_index.map_or(Val::Nil, |v| Val::Num(v.into()))),
        "CanPlayerUseTalentSpecUI" => |s| {
            let reason = sim(s)?.gameplay.spec_ui_disabled_reason.clone();
            (reason.is_none(), reason).into_stack(s)
        },
        "CanPlayerUseTalentUI" => |s| {
            let reason = sim(s)?.gameplay.talent_ui_disabled_reason.clone();
            (reason.is_none(), reason).into_stack(s)
        },
        "IsInitialized" => sim_get!(gameplay.specialization_index.is_some()),
    })?;
    let family = source_family(state)?;
    c_ns!(state, "C_SpellBook", {
        "IsSpellKnown" => is_spell_known,
        "IsSpellInSpellBook" => |s| {
            spellbook_contains(s, Option::<bool>::from_stack(s, 3)?.unwrap_or(false))
        },
        "IsSpellKnownOrInSpellBook" => |s| spellbook_contains(s, true),
        "GetNumSpellBookSkillLines" => |s| {
            let count = u32::from(!sim(s)?.gameplay.known_spells.is_empty());
            count.into_stack(s)
        },
        "GetSpellBookSkillLineInfo" => get_spellbook_skill_line_info,
        "GetSpellBookItemInfo" => get_spellbook_item_info,
        "GetSpellBookItemType" => get_spellbook_item_type,
        "GetSpellBookItemDescription" => |s| "".into_stack(s),
        "FindSpellBookSlotForSpell" => find_spellbook_slot_for_spell,
        "FindSpellOverrideByID" => get_override_spell,
        "IsSpellBookItemPassive" => |s| false.into_stack(s),
        "IsSpellBookItemLowRank" => |s| false.into_stack(s),
    })?;
    c_ns!(state, "C_Spell", {
        "GetSpellLevelLearned" => get_spell_level_learned,
        "GetSpellTexture" => get_spell_texture,
        "GetSpellName" => get_spell_name,
        "GetSpellInfo" => get_spell_info,
        "DoesSpellExist" => sim_get!(|h, id: u32| {
            matches!(h.data_provider.spell_name(id), DataLookup::Found { .. })
        }),
        "RequestLoadSpellData" => request_load_spell_data,
        "GetSpellCooldown" => get_spell_cooldown,
        "GetSpellCooldownDuration" => get_spell_cooldown_duration,
        "GetSpellChargeDuration" => get_spell_charge_duration,
        "GetSpellCharges" => get_spell_charges,
        "GetSpellDescription" => |s| "".into_stack(s),
        "GetSpellLink" => get_spell_link,
        "GetSpellPowerCost" => |s| crate::lua_api::methods::create_table(s).into_stack(s),
        "GetSpellSubtext" => |_| Ok(0),
        "GetSpellDisplayCount" => |s| "".into_stack(s),
        "GetSpellCastCount" => |s| 0_u32.into_stack(s),
        "GetSpellIDForSpellIdentifier" => get_spell_id_for_identifier,
        "GetOverrideSpell" => get_override_spell,
        "GetBaseSpell" => get_base_spell,
        "IsSpellUsable" => is_spell_usable,
        "IsSpellPassive" => |s| false.into_stack(s),
        "IsSpellInRange" => |_| Ok(0),
        "IsSpellImportant" => |s| false.into_stack(s),
        "IsSpellHarmful" => |s| false.into_stack(s),
        "IsSpellDataCached" => is_spell_data_cached,
        "IsCurrentSpell" => |s| false.into_stack(s),
        "SpellHasRange" => |s| false.into_stack(s),
        "PickupSpell" => pickup_spell,
        "EnableSpellRangeCheck" => |_| Ok(0),
        "IsPressHoldReleaseSpell" => |s| false.into_stack(s),
    })?;
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        c_ns!(state, "C_SpellActivationOverlay", { "IsSpellOverlayed" => is_spell_overlayed })?;
    }
    extended::install(state)?;
    Ok(())
}
fn is_spell_known(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let bank = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let host = sim(state)?;
    let known = match bank {
        0 => host.gameplay.known_spells.contains_key(&id),
        1 => host.gameplay.pet_known_spells.contains(&id),
        _ => false,
    };
    drop(host);
    known.into_stack(state)
}
fn spellbook_contains(state: &mut LuaState, include_overrides: bool) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let bank = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let host = sim(state)?;
    let g = &host.gameplay;
    let contains = |id: &u32| {
        g.spellbook_entries
            .get(&bank)
            .is_some_and(|set| set.contains(id))
            || match bank {
                0 => g.known_spells.contains_key(id),
                1 => g.pet_known_spells.contains(id),
                _ => false,
            }
    };
    let known = contains(&id)
        || (include_overrides
            && g.spellbook_overrides
                .iter()
                .any(|(&(source, base), mapped)| {
                    source == bank && mapped == &id && contains(&base)
                }));
    drop(host);
    known.into_stack(state)
}

fn get_spell_level_learned(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Num(f64::from(
        *s.gameplay
            .known_spells
            .get(&u32::from_stack(state, 1)?)
            .unwrap_or(&0),
    ));
    drop(s);
    result.into_stack(state)
}

fn is_spell_overlayed(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Bool(s.spell_overlays.contains(&u32::from_stack(state, 1)?));
    drop(s);
    result.into_stack(state)
}

fn get_spell_texture(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let id = u32::from_stack(state, 1)?;
    let found = data.spell_icon(id);
    if let DataLookup::Found { value, .. } = found {
        drop(s);
        return (value, value).into_stack(state);
    }
    Ok(0)
}

fn get_spell_name(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let id = f64::from_stack(state, 1)? as u32;
    let v = match data.spell_name(id) {
        DataLookup::Found { value, .. } => Some(value.to_string()),
        _ => None,
    };
    drop(s);
    v.into_stack(state)
}

fn spell_id_arg(state: &LuaState, idx: i32) -> Option<u32> {
    let raw = stack_val(state, idx);
    match raw {
        Val::Num(n) if n.is_finite() && n > 0.0 && n <= f64::from(u32::MAX) => Some(n as u32),
        Val::Str(_) => val_to_string(state, raw)
            .and_then(|text| text.trim().parse::<u32>().ok())
            .filter(|&id| id > 0),
        _ => None,
    }
}

fn get_spell_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let s = sim(state)?;
    let data = &*s.data_provider;
    let name = match data.spell_name(id) {
        DataLookup::Found { value, .. } => Some(value.to_string()),
        _ => None,
    };
    let icon = match data.spell_icon(id) {
        DataLookup::Found { value, .. } => Some(value),
        _ => None,
    };
    drop(s);
    if name.is_none() && icon.is_none() {
        return Ok(0);
    }
    let name = name.unwrap_or_else(|| format!("Spell {id}"));
    let icon_id = icon.unwrap_or(136243);
    let info = lua_obj!(state, {
        "iconID" => icon_id,
        "originalIconID" => icon_id,
        "castTime" => 0,
        "minRange" => 0,
        "maxRange" => 0,
        "spellID" => id,
    });
    let name_val = create_string(state, &name);
    table_set(state, info, "name", name_val);
    info.into_stack(state)
}

fn get_spell_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let (exists, cd) = {
        let s = sim(state)?;
        let cd = s.gameplay.spell_cooldowns.get(&id).copied();
        let exists = cd.is_some()
            || s.gameplay.known_spells.contains_key(&id)
            || matches!(s.data_provider.spell_name(id), DataLookup::Found { .. });
        (exists, cd)
    };
    if !exists {
        return Ok(0);
    }
    let (start_time, duration) = cd.unwrap_or((0.0, 0.0));
    lua_obj!(state, {
        "startTime" => start_time,
        "duration" => duration,
        "isEnabled" => true,
        "modRate" => 1.0,
        "isOnGCD" => false,
        "activeCategory" => 0,
    })
    .into_stack(state)
}

fn get_spell_cooldown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = spell_id_arg(state, 1);
    let (secret, start, duration) = {
        let s = sim(state)?;
        let (st, dur) = id
            .and_then(|id| s.gameplay.spell_cooldowns.get(&id).copied())
            .unwrap_or((0.0, 0.0));
        (s.gameplay.secrecy.cooldowns, st, dur)
    };
    crate::c_api::duration::push_cooldown(state, start, duration, 1.0, secret)
}

fn get_spell_charges(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let charge = sim(state)?.gameplay.spell_charges.get(&id).cloned();
    let Some(c) = charge else {
        return Ok(0);
    };
    lua_obj!(state, {
        "currentCharges" => c.current_charges,
        "maxCharges" => c.max_charges,
        "cooldownStartTime" => c.cooldown_start_time,
        "cooldownDuration" => c.cooldown_duration,
        "chargeModRate" => c.charge_mod_rate,
    })
    .into_stack(state)
}

fn get_spell_charge_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = spell_id_arg(state, 1);
    let (secret, start, duration, mod_rate) = {
        let s = sim(state)?;
        let (st, dur, mr) = id
            .and_then(|id| s.gameplay.spell_charges.get(&id))
            .map(|c| {
                (
                    c.cooldown_start_time,
                    c.cooldown_duration,
                    c.charge_mod_rate,
                )
            })
            .unwrap_or((0.0, 0.0, 1.0));
        (s.gameplay.secrecy.cooldowns, st, dur, mr)
    };
    crate::c_api::duration::push_cooldown(state, start, duration, mod_rate, secret)
}

fn get_spell_link(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let name = match sim(state)?.data_provider.spell_name(id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => return Ok(0),
    };
    format!("|cff71d5ff|Hspell:{id}:0|h[{name}]|h|r").into_stack(state)
}

fn get_spell_id_for_identifier(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let exists = matches!(
        sim(state)?.data_provider.spell_name(id),
        DataLookup::Found { .. }
    );
    if exists { id.into_stack(state) } else { Ok(0) }
}

fn get_override_spell(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let mapped = sim(state)?
        .gameplay
        .spellbook_overrides
        .get(&(0, id))
        .copied()
        .unwrap_or(id);
    mapped.into_stack(state)
}

fn get_base_spell(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let base = sim(state)?
        .gameplay
        .spellbook_overrides
        .iter()
        .find_map(|(&(bank, base), &mapped)| (bank == 0 && mapped == id).then_some(base))
        .unwrap_or(id);
    base.into_stack(state)
}

fn is_spell_usable(state: &mut LuaState) -> LuaResult<u32> {
    let usable = spell_id_arg(state, 1).is_some_and(|id| {
        sim(state)
            .ok()
            .is_some_and(|s| s.gameplay.known_spells.contains_key(&id))
    });
    (usable, false).into_stack(state)
}

fn is_spell_data_cached(state: &mut LuaState) -> LuaResult<u32> {
    let cached = spell_id_arg(state, 1).is_some_and(|id| {
        sim(state)
            .ok()
            .is_some_and(|s| matches!(s.data_provider.spell_name(id), DataLookup::Found { .. }))
    });
    cached.into_stack(state)
}

fn pickup_spell(state: &mut LuaState) -> LuaResult<u32> {
    if let Some(spell_id) = spell_id_arg(state, 1) {
        crate::lua_api::globals::cursor::place(
            state,
            Some(crate::lua_api::globals::cursor::Cursor::Spell {
                spell_id,
                book_slot: 0,
            }),
        )?;
    }
    Ok(0)
}

fn get_spellbook_skill_line_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let count = sim(state)?.gameplay.known_spells.len() as u32;
    if index != 1 || count == 0 {
        return Ok(0);
    }
    let info = lua_obj!(state, {
        "iconID" => 136243_u32,
        "itemIndexOffset" => 0_u32,
        "numSpellBookItems" => count,
        "isGuild" => false,
        "shouldHide" => false,
    });
    let name = create_string(state, "General");
    table_set(state, info, "name", name);
    info.into_stack(state)
}

fn spellbook_slot_spell(state: &LuaState, slot: u32, bank: u32) -> LuaResult<Option<u32>> {
    let idx = some_or_return!(slot.checked_sub(1), Ok(None)) as usize;
    let s = sim(state)?;
    let id = match bank {
        0 => s.gameplay.known_spells.keys().nth(idx).copied(),
        1 => s.gameplay.pet_known_spells.iter().nth(idx).copied(),
        _ => None,
    };
    Ok(id)
}

fn get_spellbook_item_info(state: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let bank = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let Some(spell_id) = spellbook_slot_spell(state, slot, bank)? else {
        return Ok(0);
    };
    let s = sim(state)?;
    let name = match s.data_provider.spell_name(spell_id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Spell {spell_id}"),
    };
    let icon = match s.data_provider.spell_icon(spell_id) {
        DataLookup::Found { value, .. } => value,
        _ => 136243,
    };
    drop(s);
    let info = lua_obj!(state, {
        "itemType" => 1_u32,
        "actionID" => spell_id,
        "spellID" => spell_id,
        "iconID" => icon,
        "isPassive" => false,
        "isOffSpec" => false,
    });
    let name_val = create_string(state, &name);
    table_set(state, info, "name", name_val);
    info.into_stack(state)
}

fn get_spellbook_item_type(state: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let bank = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let Some(spell_id) = spellbook_slot_spell(state, slot, bank)? else {
        return Ok(0);
    };
    (1_u32, spell_id, spell_id).into_stack(state)
}

fn find_spellbook_slot_for_spell(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let pos = sim(state)?
        .gameplay
        .known_spells
        .keys()
        .position(|&id| id == spell_id)
        .map(|i| (i + 1) as u32);
    match pos {
        Some(slot) => (slot, 0_u32).into_stack(state),
        None => Ok(0),
    }
}

fn request_load_spell_data(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    use crate::event::{Event, EventArg};
    let id = u32::from_stack(state, 1)?;
    let found = matches!(data.spell_name(id), DataLookup::Found { .. });
    drop(s);
    sim_mut(state)?.events.push(Event {
        name: "SPELL_DATA_LOAD_RESULT".into(),
        args: vec![EventArg::Number(id.into()), EventArg::Boolean(found)],
    });
    Ok(0)
}
