// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
pub(crate) mod action_bar;
mod action_bar_pages;
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack};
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
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_Spell",
            &[
                ("TargetSpellIsEnchanting", |s| {
                    let v = sim(s)?
                        .gameplay
                        .pending_spell
                        .as_ref()
                        .is_some_and(|v| v.enchanting);
                    v.into_stack(s)
                }),
                ("TargetSpellJumpsUpgradeTrack", |s| {
                    let v = sim(s)?
                        .gameplay
                        .pending_spell
                        .as_ref()
                        .is_some_and(|v| v.upgrade_track);
                    v.into_stack(s)
                }),
                ("TargetSpellReplacesBonusTree", |s| {
                    let v = sim(s)?
                        .gameplay
                        .pending_spell
                        .as_ref()
                        .is_some_and(|v| v.replaces_bonus);
                    v.into_stack(s)
                }),
            ],
        )?;
    }
    action_bar::install(state)?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_Traits",
            &[("GetSystemIDByTreeID", |s| {
                let id = u32::from_stack(s, 1)?;
                let DataLookup::Found { value, .. } = sim(s)?.data_provider.trait_tree_system(id)
                else {
                    return Ok(0);
                };
                value.into_stack(s)
            })],
        )?;
    }
    super::register_namespace(
        state,
        "C_SpecializationInfo",
        &[
            ("GetSpecialization", get_specialization),
            ("CanPlayerUseTalentSpecUI", |s| {
                let reason = sim(s)?.gameplay.spec_ui_disabled_reason.clone();
                (reason.is_none(), reason).into_stack(s)
            }),
            ("CanPlayerUseTalentUI", |s| {
                let reason = sim(s)?.gameplay.talent_ui_disabled_reason.clone();
                (reason.is_none(), reason).into_stack(s)
            }),
            ("IsInitialized", |s| {
                let ready = sim(s)?.gameplay.specialization_index.is_some();
                ready.into_stack(s)
            }),
        ],
    )?;
    let family = sim(state)?.profile.source_family;
    super::register_namespace(
        state,
        "C_SpellBook",
        &[
            ("IsSpellKnown", is_spell_known),
            ("IsSpellInSpellBook", |s| {
                spellbook_contains(s, Option::<bool>::from_stack(s, 3)?.unwrap_or(false))
            }),
            ("IsSpellKnownOrInSpellBook", |s| spellbook_contains(s, true)),
        ],
    )?;
    super::register_namespace(
        state,
        "C_Spell",
        &[
            ("GetSpellLevelLearned", get_spell_level_learned),
            ("GetSpellTexture", get_spell_texture),
            ("GetSpellName", get_spell_name),
            ("DoesSpellExist", |s| {
                let id = u32::from_stack(s, 1)?;
                let exists = matches!(
                    sim(s)?.data_provider.spell_name(id),
                    DataLookup::Found { .. }
                );
                exists.into_stack(s)
            }),
            ("RequestLoadSpellData", request_load_spell_data),
        ],
    )?;
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        super::register_namespace(
            state,
            "C_SpellActivationOverlay",
            &[("IsSpellOverlayed", is_spell_overlayed)],
        )?;
    }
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

fn get_specialization(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = s
        .gameplay
        .specialization_index
        .map_or(Val::Nil, |v| Val::Num(v.into()));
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
