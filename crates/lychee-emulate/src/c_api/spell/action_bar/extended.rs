use super::{Action, ActionSlot, autocast, in_range, range_required, slot};
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{create_table, table_set_num};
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

    c_ns!(state, "C_ActionBar", {
        "GetActionAutocast" => autocast,
        "HasRangeRequirements" => range_required,
        "IsActionInRange" => in_range,
        "GetActionCooldown" => get_action_cooldown,
        "GetActionCharges" => get_action_charges,
        "GetActionChargeDuration" => get_action_charge_duration,
        "GetActionCooldownDuration" => get_action_cooldown_duration,
        "GetActionLossOfControlCooldownDuration" => get_action_loc_duration,
        "GetActionUseCount" => |s| {
            let sl = slot(s)?;
            let count = sim(s)?
                .gameplay
                .action_bar
                .slots
                .get(&sl)
                .and_then(|a| match a.action {
                    Action::Item(id) => Some(
                        sim(s)
                            .ok()?
                            .bags
                            .values()
                            .flatten()
                            .flatten()
                            .filter(|&&(item_id, _)| item_id == id)
                            .map(|&(_, c)| c)
                            .sum::<u32>(),
                    ),
                    _ => None,
                })
                .unwrap_or(0);
            count.into_stack(s)
        },
        "GetItemActionOnEquipSpellID" => |s| {
            let sl = slot(s)?;
            let spell = {
                let h = sim(s)?;
                h.gameplay
                    .action_bar
                    .slots
                    .get(&sl)
                    .and_then(|a| match a.action {
                        Action::Item(id) => match h.data_provider.item_use_spell(id) {
                            crate::DataLookup::Found { value, .. } => Some(value),
                            _ => None,
                        },
                        _ => None,
                    })
            };
            spell.into_stack(s)
        },
        "GetSpell" => |s| {
            let sl = slot(s)?;
            let id = sim(s)?
                .gameplay
                .action_bar
                .slots
                .get(&sl)
                .and_then(|a| match a.action {
                    Action::Spell(id) => Some(id),
                    _ => None,
                })
                .unwrap_or(0);
            id.into_stack(s)
        },
        "GetProfessionQuality" => |s| Val::Nil.into_stack(s),
        "FindAssistedCombatActionButtons" => find_assisted_buttons,
        "FindPetActionButtons" => find_pet_action_buttons,
        "GetPetActionPetBarIndices" => get_pet_bar_indices,
        "HasPetActionButtons" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let has = sim(s)?
                .gameplay
                .action_bar
                .slots
                .values()
                .any(|a| matches!(a.action, Action::Spell(sid) if sid == id));
            has.into_stack(s)
        },
        "HasPetActionPetBarIndices" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let has = sim(s)?
                .gameplay
                .pet_bar
                .slots
                .iter()
                .any(|p| p.has_action && p.spell_id == Some(id));
            has.into_stack(s)
        },
        "HasSpellActionButtons" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let has = sim(s)?
                .gameplay
                .action_bar
                .slots
                .values()
                .any(|a| matches!(a.action, Action::Spell(sid) if sid == id));
            has.into_stack(s)
        },
        "IsOnBarOrSpecialBar" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let has = {
                let h = sim(s)?;
                h.gameplay
                    .action_bar
                    .slots
                    .values()
                    .any(|a| matches!(a.action, Action::Spell(sid) if sid == id))
                    || h.gameplay.action_bar.pages.extra_spell == Some(id)
            };
            has.into_stack(s)
        },
        "IsAutoCastPetAction" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let ok = idx
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.gameplay.pet_bar.slots.get(i).map(|p| p.auto_cast_allowed))
                .unwrap_or(false);
            ok.into_stack(s)
        },
        "IsEnabledAutoCastPetAction" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let ok = idx
                .checked_sub(1)
                .and_then(|i| {
                    sim(s)
                        .ok()?
                        .gameplay
                        .pet_bar
                        .slots
                        .get(i)
                        .map(|p| p.auto_cast_allowed && p.auto_cast_enabled)
                })
                .unwrap_or(false);
            ok.into_stack(s)
        },
        "ToggleAutoCastPetAction" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            if let Some(i) = idx.checked_sub(1)
                && let Some(p) = sim_mut(s)?.gameplay.pet_bar.slots.get_mut(i)
                && p.auto_cast_allowed
            {
                p.auto_cast_enabled = !p.auto_cast_enabled;
            }
            Ok(0)
        },
        "IsEquippedGearOutfitAction" => |s| {
            let sl = slot(s)?;
            let is_outfit = sim(s)?
                .gameplay
                .action_bar
                .slots
                .get(&sl)
                .is_some_and(|a| matches!(a.action, Action::Outfit(_) | Action::EquipmentSet(_)));
            is_outfit.into_stack(s)
        },
    })?;

    if ch != ChannelId::Beta {
        c_ns!(state, "C_ActionBar", {
            "GetActionLossOfControlCooldownInfo" => get_action_loc_info,
        })?;
    } else {
        c_ns!(state, "C_ActionBar", {
            "GetActionLossOfControlCooldown" => |s| (0.0_f64, 0.0_f64).into_stack(s),
        })?;
    }

    if is_modern {
        c_ns!(state, "C_ActionBar", {
            "FindFlyoutActionButtons" => find_flyout_buttons,
            "HasFlyoutActionButtons" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let has = sim(s)?
                    .gameplay
                    .action_bar
                    .slots
                    .values()
                    .any(|a| matches!(a.action, Action::Flyout(fid) if fid == id));
                has.into_stack(s)
            },
            "ForceUpdateAction" => |s| {
                let sl = slot(s)?;
                let suppress = matches!(stack_val(s, 2), Val::Bool(true));
                if !suppress && sl > 0 {
                    crate::lua_api::frame::event(
                        s,
                        "ACTIONBAR_SLOT_CHANGED",
                        &[Val::Num(f64::from(sl))],
                    )?;
                }
                Ok(0)
            },
            "GetBonusBarIndexForSlot" => |s| {
                let sl = slot(s)?;
                let idx = if (73..=120).contains(&sl) {
                    Some((sl - 73) / 12 + 7)
                } else {
                    None
                };
                idx.into_stack(s)
            },
            "GetProfessionQualityInfo" => |s| Val::Nil.into_stack(s),
            "PutActionInSlot" => put_action_in_slot,
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_ActionBar", {
            "IsHighestSpellRank" => |s| true.into_stack(s),
            "IsMacroActionWithShowTooltip" => |s| {
                let sl = slot(s)?;
                let ok = {
                    let h = sim(s)?;
                    h.gameplay
                        .action_bar
                        .slots
                        .get(&sl)
                        .and_then(|a| match a.action {
                            Action::Macro(id) => h.gameplay.macros.get(id.saturating_sub(1) as usize),
                            _ => None,
                        })
                        .is_some_and(|m| m.body.to_ascii_lowercase().contains("#showtooltip"))
                };
                ok.into_stack(s)
            },
        })?;
    }

    if matches!(ch, ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2) {
        c_ns!(state, "C_ActionBar", {
            "EnableActionCombatActionRangeCheck" => |s| {
                let sl = slot(s)?;
                let enabled = !matches!(stack_val(s, 2), Val::Nil | Val::Bool(false));
                if sl > 0 {
                    let mut h = sim_mut(s)?;
                    if enabled {
                        h.gameplay.action_bar.range_checks.insert(sl);
                    } else {
                        h.gameplay.action_bar.range_checks.remove(&sl);
                    }
                }
                Ok(0)
            },
            "EnterActionButton" => |_| Ok(0),
            "LeaveActionButton" => |_| Ok(0),
            "GetSpellTypeRestrictionForAction" => |s| 0_u32.into_stack(s),
            "GetWoWHackUltimateProgressPercent" => |s| 0.0_f64.into_stack(s),
        })?;
    }

    Ok(())
}

fn get_action_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let sl = slot(state)?;
    let (secret, start, dur) = {
        let s = sim(state)?;
        let (st, d) = s
            .gameplay
            .action_bar
            .slots
            .get(&sl)
            .and_then(|a| match a.action {
                Action::Spell(id) => s.gameplay.spell_cooldowns.get(&id).copied(),
                _ => None,
            })
            .unwrap_or((0.0, 0.0));
        (
            s.profile.caps.secret_values_12_0 && s.gameplay.secrecy.cooldowns,
            st,
            d,
        )
    };
    let start_val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(start))?
    } else {
        Val::Num(start)
    };
    let dur_val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(dur))?
    } else {
        Val::Num(dur)
    };
    lua_obj!(state, {
        "startTime" => start_val,
        "duration" => dur_val,
        "isEnabled" => true,
        "modRate" => 1.0,
        "isOnGCD" => false,
        "activeCategory" => 0,
    })
    .into_stack(state)
}

fn get_action_charges(state: &mut LuaState) -> LuaResult<u32> {
    let sl = slot(state)?;
    let (secret, charge) = {
        let s = sim(state)?;
        let c = s
            .gameplay
            .action_bar
            .slots
            .get(&sl)
            .and_then(|a| match a.action {
                Action::Spell(id) => s.gameplay.spell_charges.get(&id).cloned(),
                _ => None,
            });
        (
            s.profile.caps.secret_values_12_0 && s.gameplay.secrecy.cooldowns,
            c,
        )
    };
    let Some(c) = charge else {
        return Ok(0);
    };
    let cur = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(f64::from(c.current_charges)))?
    } else {
        Val::Num(f64::from(c.current_charges))
    };
    let st = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(c.cooldown_start_time))?
    } else {
        Val::Num(c.cooldown_start_time)
    };
    let dur = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(c.cooldown_duration))?
    } else {
        Val::Num(c.cooldown_duration)
    };
    lua_obj!(state, {
        "currentCharges" => cur,
        "maxCharges" => c.max_charges,
        "cooldownStartTime" => st,
        "cooldownDuration" => dur,
        "chargeModRate" => c.charge_mod_rate,
    })
    .into_stack(state)
}

fn get_action_cooldown_duration(state: &mut LuaState) -> LuaResult<u32> {
    let sl = slot(state)?;
    let (secret, start, dur) = {
        let s = sim(state)?;
        let (st, d) = s
            .gameplay
            .action_bar
            .slots
            .get(&sl)
            .and_then(|a| match a.action {
                Action::Spell(id) => s.gameplay.spell_cooldowns.get(&id).copied(),
                _ => None,
            })
            .unwrap_or((0.0, 0.0));
        (s.gameplay.secrecy.cooldowns, st, d)
    };
    crate::c_api::duration::push_cooldown(state, start, dur, 1.0, secret)
}

fn get_action_charge_duration(state: &mut LuaState) -> LuaResult<u32> {
    let sl = slot(state)?;
    let (secret, start, dur, mr) = {
        let s = sim(state)?;
        let (st, d, m) = s
            .gameplay
            .action_bar
            .slots
            .get(&sl)
            .and_then(|a| match a.action {
                Action::Spell(id) => s.gameplay.spell_charges.get(&id).map(|c| {
                    (
                        c.cooldown_start_time,
                        c.cooldown_duration,
                        c.charge_mod_rate,
                    )
                }),
                _ => None,
            })
            .unwrap_or((0.0, 0.0, 1.0));
        (s.gameplay.secrecy.cooldowns, st, d, m)
    };
    crate::c_api::duration::push_cooldown(state, start, dur, mr, secret)
}

fn get_action_loc_duration(state: &mut LuaState) -> LuaResult<u32> {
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

fn get_action_loc_info(state: &mut LuaState) -> LuaResult<u32> {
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

fn find_assisted_buttons(state: &mut LuaState) -> LuaResult<u32> {
    let slots: Vec<u32> = {
        let h = sim(state)?;
        let bar = &h.gameplay.action_bar;
        bar.slots
            .iter()
            .filter_map(|(&sl, a)| {
                matches!(a.action, Action::Spell(id) if Some(id) == bar.assisted.spell)
                    .then_some(sl)
            })
            .collect()
    };
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, sl) in slots.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(f64::from(sl)));
        }
    }
    out.into_stack(state)
}

fn find_flyout_buttons(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let slots: Vec<u32> = sim(state)?
        .gameplay
        .action_bar
        .slots
        .iter()
        .filter_map(|(&sl, a)| matches!(a.action, Action::Flyout(fid) if fid == id).then_some(sl))
        .collect();
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, sl) in slots.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(f64::from(sl)));
        }
    }
    out.into_stack(state)
}

fn find_pet_action_buttons(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let slots: Vec<u32> = sim(state)?
        .gameplay
        .action_bar
        .slots
        .iter()
        .filter_map(|(&sl, a)| matches!(a.action, Action::Spell(sid) if sid == id).then_some(sl))
        .collect();
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, sl) in slots.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(f64::from(sl)));
        }
    }
    out.into_stack(state)
}

fn get_pet_bar_indices(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let slots: Vec<u32> = sim(state)?
        .gameplay
        .pet_bar
        .slots
        .iter()
        .enumerate()
        .filter_map(|(i, p)| (p.has_action && p.spell_id == Some(id)).then_some((i + 1) as u32))
        .collect();
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, sl) in slots.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(f64::from(sl)));
        }
    }
    out.into_stack(state)
}

fn put_action_in_slot(state: &mut LuaState) -> LuaResult<u32> {
    let sl = slot(state)?;
    if sl == 0 || sim(state)?.world.in_combat {
        return Ok(0);
    }
    let cursor = sim_mut(state)?.gameplay.cursor.take();
    let action = match cursor {
        Some(crate::lua_api::globals::cursor::Cursor::Spell { spell_id, .. }) => {
            Some(Action::Spell(spell_id))
        }
        Some(crate::lua_api::globals::cursor::Cursor::Item { item_id, .. }) => {
            Some(Action::Item(item_id))
        }
        Some(crate::lua_api::globals::cursor::Cursor::Macro(id)) => Some(Action::Macro(id)),
        Some(crate::lua_api::globals::cursor::Cursor::EquipmentSet(id)) => {
            Some(Action::EquipmentSet(id.max(0) as u32))
        }
        Some(crate::lua_api::globals::cursor::Cursor::BattlePet(guid)) => Some(Action::Pet(guid)),
        _ => None,
    };
    if let Some(action) = action {
        sim_mut(state)?.gameplay.action_bar.slots.insert(
            sl,
            ActionSlot {
                action,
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
        crate::lua_api::frame::event(state, "ACTIONBAR_SLOT_CHANGED", &[Val::Num(f64::from(sl))])?;
    }
    Ok(0)
}
