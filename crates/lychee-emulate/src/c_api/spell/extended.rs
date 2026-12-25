use super::{
    get_base_spell, get_spell_charge_duration, get_spell_charges, get_spell_cooldown,
    get_spell_cooldown_duration, get_spell_level_learned, get_spell_link, get_spell_texture,
    is_spell_usable, spell_id_arg, spellbook_slot_spell,
};
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{create_string, create_table, table_set, table_set_num};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (ch, family) = {
        let s = sim(state)?;
        (s.profile.channel, s.profile.source_family)
    };
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );

    // Universal C_Spell additions (all 12 channels)
    c_ns!(state, "C_Spell", {
        "CancelSpellByID" => cancel_spell_by_id,
        "GetSpellLossOfControlCooldownDuration" => get_spell_loc_cooldown_duration,
        "GetSpellMaxCumulativeAuraApplications" => |s| {
            let _id = spell_id_arg(s, 1);
            0_u32.into_stack(s)
        },
        "GetSpellQueueWindow" => get_spell_queue_window,
        "GetSpellSkillLineAbilityRank" => |s| {
            let known = spell_id_arg(s, 1)
                .is_some_and(|id| sim(s).ok().is_some_and(|h| h.gameplay.known_spells.contains_key(&id)));
            u32::from(known).into_stack(s)
        },
        "GetVisibilityInfo" => |s| (false, false, false).into_stack(s),
        "IsAutoAttackSpell" => |s| (spell_id_arg(s, 1) == Some(6603)).into_stack(s),
        "IsAutoRepeatSpell" => |s| {
            let id = spell_id_arg(s, 1);
            (id.is_some() && sim(s)?.gameplay.auto_repeat_spell == id).into_stack(s)
        },
        "IsConsumableSpell" => |s| false.into_stack(s),
        "IsExternalDefensive" => |s| {
            let id = spell_id_arg(s, 1).unwrap_or(0);
            matches!(id, 33206 | 102342 | 116849 | 6940 | 1022 | 47788 | 357170).into_stack(s)
        },
        "IsPriorityAura" => |s| false.into_stack(s),
        "IsRangedAutoAttackSpell" => |s| (spell_id_arg(s, 1) == Some(75)).into_stack(s),
        "IsSelfBuff" => |s| false.into_stack(s),
        "IsSpellCrowdControl" => |s| false.into_stack(s),
        "IsSpellHelpful" => |s| {
            let known = spell_id_arg(s, 1)
                .is_some_and(|id| sim(s).ok().is_some_and(|h| h.gameplay.known_spells.contains_key(&id)));
            known.into_stack(s)
        },
        "TargetSpellIsEnchanting" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.enchanting)),
        "TargetSpellJumpsUpgradeTrack" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.upgrade_track)),
        "TargetSpellReplacesBonusTree" => sim_get!(gameplay.pending_spell.as_ref().is_some_and(|v| v.replaces_bonus)),
    })?;

    if ch != ChannelId::Beta {
        c_ns!(state, "C_Spell", {
            "GetSpellLossOfControlCooldownInfo" => get_spell_loc_cooldown_info,
        })?;
    } else {
        c_ns!(state, "C_Spell", {
            "GetMawPowerBorderAtlasBySpellID" => |s| {
                if spell_id_arg(s, 1).is_some() {
                    "jailerstower-animapowerlist-powerborder-white".into_stack(s)
                } else {
                    Val::Nil.into_stack(s)
                }
            },
            "GetSpellLossOfControlCooldown" => |s| (0.0_f64, 0.0_f64).into_stack(s),
        })?;
    }

    if is_modern {
        c_ns!(state, "C_Spell", {
            "GetAuraStatChanges" => get_aura_stat_changes,
            "GetDeadlyDebuffInfo" => |_| Ok(0),
            "GetItemModifiedAppearancesApplied" => |s| create_table(s).into_stack(s),
            "GetMawPowerLinkBySpellID" => |s| {
                let Some(id) = spell_id_arg(s, 1) else {
                    return Val::Nil.into_stack(s);
                };
                format!("|cff71d5ff|Hmawpower:{id}|h[Anima Power {id}]|h|r").into_stack(s)
            },
            "GetSpellAutoCast" => get_spell_auto_cast,
            "GetSpellTradeSkillLink" => get_spell_link,
            "IsClassTalentSpell" => |s| false.into_stack(s),
            "IsPvPTalentSpell" => |s| false.into_stack(s),
            "IsSpellDisabled" => |s| {
                let disabled = spell_id_arg(s, 1)
                    .is_some_and(|id| sim(s).ok().is_some_and(|h| h.gameplay.disabled_spells.contains(&id)));
                disabled.into_stack(s)
            },
            "SetSpellAutoCastEnabled" => set_spell_auto_cast_enabled,
            "ToggleSpellAutoCast" => toggle_spell_auto_cast,
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_Spell", {
            "CancelAutoRepeatSpell" => |s| {
                let was = {
                    let mut h = sim_mut(s)?;
                    if h.world.in_combat {
                        false
                    } else {
                        h.gameplay.auto_repeat_spell.take().is_some()
                    }
                };
                was.into_stack(s)
            },
            "GetItemCooldown" => get_item_cooldown,
            "GetLastCategoryCooldownSource" => |s| (0_u32, 0_u32).into_stack(s),
            "GetMawPowerRarityInfoBySpellID" => |s| {
                if spell_id_arg(s, 1).is_some() {
                    (1_u32, "jailerstower-animapowerlist-powerborder-white").into_stack(s)
                } else {
                    Ok(0)
                }
            },
            "GetSpellDescriptionForItemLocation" => |s| "".into_stack(s),
            "IsActiveSpell" => |s| {
                let id = spell_id_arg(s, 1);
                let active = id.is_some()
                    && sim(s)?
                        .gameplay
                        .pending_spell
                        .as_ref()
                        .is_some_and(|p| Some(p.spell_id) == id);
                active.into_stack(s)
            },
            "PlaceTargetingSpellAtCursor" => |s| {
                let pending = {
                    let h = sim(s)?;
                    if h.world.in_combat {
                        None
                    } else {
                        h.gameplay.pending_spell.as_ref().map(|p| p.spell_id)
                    }
                };
                if let Some(spell_id) = pending {
                    crate::lua_api::globals::cursor::place(
                        s,
                        Some(crate::lua_api::globals::cursor::Cursor::Spell {
                            spell_id,
                            book_slot: 0,
                        }),
                    )?;
                }
                Ok(0)
            },
        })?;
    }

    if matches!(ch, ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2) {
        c_ns!(state, "C_Spell", {
            "GetConfirmationPromptHideOnEscape" => |s| false.into_stack(s),
        })?;
    }

    if ch == ChannelId::Ptr2 {
        c_ns!(state, "C_Spell", {
            "GetSpellDispelType" => |s| 0_u32.into_stack(s),
            "GetSpellDispelTypeInfo" => get_spell_dispel_type_info,
            "GetSpellMaxApplications" => |s| 0_u32.into_stack(s),
            "GetSpellMechanic" => |s| 0_u32.into_stack(s),
        })?;
    }

    // Universal C_SpellBook additions (all 12 channels)
    c_ns!(state, "C_SpellBook", {
        "FindBaseSpellByID" => get_base_spell,
        "FindFlyoutSlotBySpellID" => |_| Ok(0),
        "HasPetSpells" => has_pet_spells,
    })?;

    if is_modern {
        c_ns!(state, "C_SpellBook", {
            "CastSpellBookItem" => cast_spellbook_item,
            "ContainsAnyDisenchantSpell" => |s| {
                let has = sim(s)?.gameplay.known_spells.contains_key(&13262);
                has.into_stack(s)
            },
            "GetCurrentLevelSpells" => get_current_level_spells,
            "GetSkillLineIndexByID" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if id == 1 && !sim(s)?.gameplay.known_spells.is_empty() {
                    1_u32.into_stack(s)
                } else {
                    Val::Nil.into_stack(s)
                }
            },
            "GetSpellBookItemAutoCast" => sb_auto_cast,
            "GetSpellBookItemCastCount" => |s| {
                let _ = resolve_sb_spell(s)?;
                0_u32.into_stack(s)
            },
            "GetSpellBookItemChargeDuration" => sb_charge_duration,
            "GetSpellBookItemCharges" => sb_charges,
            "GetSpellBookItemCooldown" => sb_cooldown,
            "GetSpellBookItemCooldownDuration" => sb_cooldown_duration,
            "GetSpellBookItemLevelLearned" => sb_level_learned,
            "GetSpellBookItemLink" => sb_link,
            "GetSpellBookItemLossOfControlCooldownDuration" => sb_loc_duration,
            "GetSpellBookItemName" => sb_name,
            "GetSpellBookItemPowerCost" => |s| create_table(s).into_stack(s),
            "GetSpellBookItemSkillLineIndex" => |s| {
                if resolve_sb_spell(s)?.is_some() {
                    1_u32.into_stack(s)
                } else {
                    Val::Nil.into_stack(s)
                }
            },
            "GetSpellBookItemTexture" => sb_texture,
            "GetSpellBookItemTradeSkillLink" => sb_link,
            "IsAutoAttackSpellBookItem" => |s| {
                (resolve_sb_spell(s)? == Some(6603)).into_stack(s)
            },
            "IsClassTalentSpellBookItem" => |s| false.into_stack(s),
            "IsPvPTalentSpellBookItem" => |s| false.into_stack(s),
            "IsRangedAutoAttackSpellBookItem" => |s| {
                (resolve_sb_spell(s)? == Some(75)).into_stack(s)
            },
            "IsSpellBookItemHarmful" => |s| false.into_stack(s),
            "IsSpellBookItemHelpful" => |s| resolve_sb_spell(s)?.is_some().into_stack(s),
            "IsSpellBookItemInRange" => |_| Ok(0),
            "IsSpellBookItemOffSpec" => |s| false.into_stack(s),
            "IsSpellBookItemUsable" => sb_usable,
            "PickupSpellBookItem" => sb_pickup,
            "SetSpellBookItemAutoCastEnabled" => sb_set_auto_cast,
            "SpellBookItemHasRange" => |s| false.into_stack(s),
            "ToggleSpellBookItemAutoCast" => sb_toggle_auto_cast,
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_SpellBook", {
            "AbortSpellIntro" => |_| Ok(0),
            "GetClassSkillLineInfo" => super::get_spellbook_skill_line_info,
            "GetSpellBookItemLossOfControlCooldownInfo" => sb_loc_info,
            "IsSpellBookItemLooseFlyoutMember" => |s| false.into_stack(s),
            "SetBarSlotFromIntro" => |s| {
                let spell_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let slot = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
                if spell_id > 0 && slot > 0 {
                    sim_mut(s)?.gameplay.action_bar.slots.insert(
                        slot,
                        super::action_bar::ActionSlot {
                            action: super::action_bar::Action::Spell(spell_id),
                            sub_type: None,
                            text: None,
                            auto_repeat: false,
                            press_hold: false,
                            helpful: true,
                            harmful: false,
                            consumable: false,
                            stackable: false,
                            attack: false,
                            texture: None,
                            current: false,
                            usable: true,
                            insufficient_power: false,
                            autocast_allowed: false,
                            autocast_enabled: false,
                            requires_range: false,
                            range_by_guid: Default::default(),
                        },
                    );
                }
                Ok(0)
            },
        })?;
    } else if ch == ChannelId::Beta {
        c_ns!(state, "C_SpellBook", {
            "GetSpellBookItemLossOfControlCooldown" => |s| (0.0_f64, 0.0_f64).into_stack(s),
        })?;
    }

    Ok(())
}

fn cancel_spell_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    if sim(state)?.world.in_combat {
        return Ok(0);
    }
    let removed = {
        let mut s = sim_mut(state)?;
        let aid = s.world.auras.get_mut("player").and_then(|list| {
            let pos = list
                .iter()
                .position(|a| a.spell_id == spell_id && a.is_helpful)?;
            Some(list.remove(pos).aura_instance_id)
        });
        if aid.is_some() {
            crate::c_api::unit_auras::aura_sound::fire_matching(
                &mut s,
                crate::c_api::unit_auras::aura_sound::AuraSoundTrigger::Removed,
                "player",
                spell_id,
            );
        }
        aid
    };
    if let Some(aid) = removed {
        let u = create_string(state, "player");
        let update = create_table(state);
        let removed_ids = create_table(state);
        if let Val::Table(t) = removed_ids {
            table_set_num(state, t, 1.0, Val::Num(aid as f64));
        }
        table_set(state, update, "removedAuraInstanceIDs", removed_ids);
        crate::lua_api::frame::event(state, "UNIT_AURA", &[u, update])?;
    }
    Ok(0)
}

fn get_spell_queue_window(state: &mut LuaState) -> LuaResult<u32> {
    let ms = {
        let s = sim(state)?;
        s.cvars
            .get(&s.world, s.data_provider.as_ref(), "SpellQueueWindow")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(400)
    };
    ms.into_stack(state)
}

fn get_spell_loc_cooldown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let (secret, start, dur) = {
        let s = sim(state)?;
        let active = s
            .gameplay
            .active_loss_of_control
            .get("player")
            .and_then(|v| v.first());
        (
            s.gameplay.secrecy.cooldowns,
            active.and_then(|e| e.start_time).unwrap_or(0.0),
            active.and_then(|e| e.duration).unwrap_or(0.0),
        )
    };
    crate::c_api::duration::push_cooldown(state, start, dur, 1.0, secret)
}

fn get_spell_loc_cooldown_info(state: &mut LuaState) -> LuaResult<u32> {
    let (start, dur) = {
        let s = sim(state)?;
        s.gameplay
            .active_loss_of_control
            .get("player")
            .and_then(|v| v.first())
            .map_or((0.0, 0.0), |e| {
                (e.start_time.unwrap_or(0.0), e.duration.unwrap_or(0.0))
            })
    };
    lua_obj!(state, {
        "isActive" => dur > 0.0,
        "startTime" => start,
        "duration" => dur,
        "modRate" => 1.0,
        "shouldReplaceNormalCooldown" => false,
    })
    .into_stack(state)
}

fn get_aura_stat_changes(state: &mut LuaState) -> LuaResult<u32> {
    let power_changes = create_table(state);
    let stat_changes = create_table(state);
    (0_i32, power_changes, stat_changes).into_stack(state)
}

fn get_spell_auto_cast(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return (false, false).into_stack(state);
    };
    let s = sim(state)?;
    let allowed =
        s.gameplay.pet_known_spells.contains(&id) || s.gameplay.autocast_spells.contains(&id);
    let enabled = s.gameplay.autocast_spells.contains(&id);
    drop(s);
    (allowed, enabled).into_stack(state)
}

fn set_spell_auto_cast_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let enabled = !matches!(stack_val(state, 2), Val::Nil | Val::Bool(false));
    let mut s = sim_mut(state)?;
    if enabled {
        s.gameplay.autocast_spells.insert(id);
    } else {
        s.gameplay.autocast_spells.remove(&id);
    }
    Ok(0)
}

fn toggle_spell_auto_cast(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = spell_id_arg(state, 1) else {
        return Ok(0);
    };
    let mut s = sim_mut(state)?;
    if !s.gameplay.autocast_spells.remove(&id) {
        s.gameplay.autocast_spells.insert(id);
    }
    Ok(0)
}

fn get_item_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    if id == 0 {
        return Ok(0);
    }
    let (start, dur) = sim(state)?
        .gameplay
        .spell_cooldowns
        .get(&id)
        .copied()
        .unwrap_or((0.0, 0.0));
    lua_obj!(state, {
        "startTime" => start,
        "duration" => dur,
        "isEnabled" => true,
        "modRate" => 1.0,
        "isOnGCD" => false,
        "activeCategory" => 0,
    })
    .into_stack(state)
}

fn get_spell_dispel_type_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let (loc, inv) = match id {
        1 => ("Magic", "Magic"),
        2 => ("Curse", "Curse"),
        3 => ("Disease", "Disease"),
        4 => ("Poison", "Poison"),
        9 => ("Enrage", "Enrage"),
        11 => ("Bleed", "Bleed"),
        _ => return Ok(0),
    };
    (loc, inv).into_stack(state)
}

fn has_pet_spells(state: &mut LuaState) -> LuaResult<u32> {
    let count = sim(state)?.gameplay.pet_known_spells.len() as u32;
    if count == 0 {
        return Val::Nil.into_stack(state);
    }
    (count, "PET").into_stack(state)
}

fn resolve_sb_spell(state: &LuaState) -> LuaResult<Option<u32>> {
    let slot = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let bank = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    spellbook_slot_spell(state, slot, bank)
}

fn with_sb_spell_as_arg1(
    state: &mut LuaState,
    f: fn(&mut LuaState) -> LuaResult<u32>,
) -> LuaResult<u32> {
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    // Replace slot/bank args on stack with spell_id for direct delegation.
    let base = state.base;
    if state.top > base {
        state.stack_set(base, Val::Num(f64::from(spell_id)));
    }
    f(state)
}

fn cast_spellbook_item(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    if sim(state)?.world.in_combat {
        return Ok(0);
    }
    let unit = create_string(state, "player");
    let cast_guid = create_string(state, "Cast-0-0-0-0-0-0000000001");
    crate::lua_api::frame::event(
        state,
        "UNIT_SPELLCAST_SUCCEEDED",
        &[unit, cast_guid, Val::Num(f64::from(spell_id))],
    )?;
    Ok(0)
}

fn get_current_level_spells(state: &mut LuaState) -> LuaResult<u32> {
    let level = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let ids: Vec<u32> = sim(state)?
        .gameplay
        .known_spells
        .iter()
        .filter_map(|(&id, &lvl)| (lvl == level).then_some(id))
        .collect();
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, id) in ids.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(f64::from(id)));
        }
    }
    out.into_stack(state)
}

fn sb_auto_cast(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_auto_cast)
}
fn sb_charges(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_charges)
}
fn sb_charge_duration(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_charge_duration)
}
fn sb_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_cooldown)
}
fn sb_cooldown_duration(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_cooldown_duration)
}
fn sb_level_learned(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_level_learned)
}
fn sb_link(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_link)
}
fn sb_loc_duration(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_loc_cooldown_duration)
}
fn sb_loc_info(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_loc_cooldown_info)
}
fn sb_name(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    let name = match sim(state)?.data_provider.spell_name(spell_id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Spell {spell_id}"),
    };
    (name, "").into_stack(state)
}
fn sb_texture(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, get_spell_texture)
}
fn sb_usable(state: &mut LuaState) -> LuaResult<u32> {
    with_sb_spell_as_arg1(state, is_spell_usable)
}
fn sb_pickup(state: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    crate::lua_api::globals::cursor::place(
        state,
        Some(crate::lua_api::globals::cursor::Cursor::Spell {
            spell_id,
            book_slot: slot,
        }),
    )?;
    Ok(0)
}
fn sb_set_auto_cast(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    let enabled = !matches!(stack_val(state, 3), Val::Nil | Val::Bool(false));
    let mut s = sim_mut(state)?;
    if enabled {
        s.gameplay.autocast_spells.insert(spell_id);
    } else {
        s.gameplay.autocast_spells.remove(&spell_id);
    }
    Ok(0)
}
fn sb_toggle_auto_cast(state: &mut LuaState) -> LuaResult<u32> {
    let Some(spell_id) = resolve_sb_spell(state)? else {
        return Ok(0);
    };
    let mut s = sim_mut(state)?;
    if !s.gameplay.autocast_spells.remove(&spell_id) {
        s.gameplay.autocast_spells.insert(spell_id);
    }
    Ok(0)
}
