use super::{EmulateSession, SessionError};
use crate::c_api::{
    auction_house::OwnedAuction,
    cooldown_viewer::CooldownViewerCooldown,
    gameplay::{ActiveLossOfControlData, GameRuleValue, Inventory},
    secure_transfer::InboxMessage,
    spell::action_bar::{Action, ActionSlot},
};
use crate::lua_api::{
    frame,
    globals::{
        cast::{CastInfoSnapshot, CastSlot},
        instance::Instance,
        totems::Totem,
        unit_status::Threat,
    },
    methods::table_get,
};
use crate::{AdminAction, SimState, UnitRecord, world::GroupMemberSpec};
use lychee_lua_vm::LuaApiMut;
use serde_json::json;
use std::collections::BTreeSet;

fn invalid(message: impl Into<String>) -> SessionError {
    SessionError::InvalidState(message.into())
}

fn unit_record<'a>(s: &'a mut SimState, token: &str) -> &'a mut UnitRecord {
    s.world
        .units
        .entry(token.into())
        .or_insert_with(|| UnitRecord {
            guid: format!("Creature-0000-{token}"),
            name: token.into(),
            class_file: "WARRIOR".into(),
            level: 80,
            health: 100,
            max_health: 100,
            power: 0,
            max_power: 0,
            power_type: 0,
        })
}

fn remove_unit(s: &mut SimState, token: &str) {
    if let Some(unit) = s.world.units.remove(token)
        && !s.world.units.values().any(|u| u.guid == unit.guid)
    {
        s.gameplay.raid_targets.remove(&unit.guid);
        s.gameplay.effective_levels.remove(&unit.guid);
        if s.world.target_guid.as_ref() == Some(&unit.guid) {
            s.world.target_guid = None;
        }
        if s.world.focus_guid.as_ref() == Some(&unit.guid) {
            s.world.focus_guid = None;
        }
        if s.world.mouseover_guid.as_ref() == Some(&unit.guid) {
            s.world.mouseover_guid = None;
        }
    }
    s.world.auras.remove(token);
    s.gameplay.unit_status.remove(token);
    s.gameplay.unit_sex.remove(token);
    s.gameplay.unit_casts.remove(token);
    s.gameplay.unit_channels.remove(token);
    s.gameplay.active_loss_of_control.remove(token);
    s.gameplay.group.unit_ranges.remove(token);
    s.gameplay.group.roles.remove(token);
    s.gameplay.group.raid_indices.remove(token);
    if s.gameplay.group.leader.as_deref() == Some(token) {
        s.gameplay.group.leader = None;
    }
    s.gameplay
        .unit_threat
        .retain(|(a, b), _| a != token && b != token);
    s.gameplay
        .combo_points
        .retain(|(a, b), _| a != token && b != token);
}

fn set_group(
    s: &mut SimState,
    raid: bool,
    leader: &Option<String>,
    members: &[GroupMemberSpec],
) -> Result<(), SessionError> {
    let mut roster = BTreeSet::new();
    for member in members {
        if !roster.insert(member.unit.as_str()) {
            return Err(invalid(format!("duplicate group unit {}", member.unit)));
        }
    }
    let obsolete: Vec<_> = s
        .world
        .units
        .keys()
        .filter(|token| {
            let index = token
                .strip_prefix("raid")
                .or_else(|| token.strip_prefix("party"));
            index.is_some_and(|n| n.parse::<u32>().is_ok()) && !roster.contains(token.as_str())
        })
        .cloned()
        .collect();
    for token in obsolete {
        remove_unit(s, &token);
    }
    let group = &mut s.gameplay.group;
    group.raid = raid;
    group.leader.clone_from(leader);
    group.roles.clear();
    group.raid_indices.clear();
    for (i, member) in members.iter().enumerate() {
        let unit = unit_record(s, &member.unit);
        if unit.guid == format!("Creature-0000-{}", member.unit) {
            unit.guid = format!("Player-0000-{}", member.unit);
        }
        unit.name.clone_from(&member.name);
        unit.class_file.clone_from(&member.class_file);
        unit.level = member.level;
        if let Some(max) = member.max_health {
            unit.max_health = max;
            unit.health = unit.health.min(max);
        }
        if let Some(hp) = member.health {
            unit.health = hp;
        }
        s.gameplay
            .unit_status
            .entry(member.unit.clone())
            .or_default()
            .connected = member.online;
        s.gameplay.group.roles.insert(
            member.unit.clone(),
            member.role.as_deref().unwrap_or("NONE").into(),
        );
        if raid {
            s.gameplay
                .group
                .raid_indices
                .insert(member.unit.clone(), i as u32 + 1);
        }
    }
    Ok(())
}

fn item_metadata(inv: &mut Inventory, item: u32, link: &Option<String>, quality: Option<u32>) {
    if let Some(link) = link {
        inv.item_links.insert(item, link.clone());
    }
    if let Some(q) = quality {
        inv.item_quality.insert(item, q);
    }
}

impl EmulateSession {
    pub(super) fn apply_gameplay_action(
        &mut self,
        action: &AdminAction,
        emit_events: bool,
    ) -> Result<(), SessionError> {
        use AdminAction::*;
        let mut state = self.env.state.borrow_mut();
        let s = &mut *state;
        let mut events = Vec::new();
        // Dispatch after releasing the host borrow so listeners can read the new state.
        macro_rules! emit {
            ($event:expr $(, $arg:expr)* $(,)?) => { events.push(($event, vec![$(json!($arg)),*])) };
        }
        let chat_event;
        match action {
            SetUnitIdentity {
                unit,
                name,
                class_file,
                level,
                guid,
                race_index,
                sex,
                effective_level,
            } => {
                let row = unit_record(s, unit);
                row.name.clone_from(name);
                row.class_file.clone_from(class_file);
                row.level = *level;
                if let Some(guid) = guid {
                    row.guid.clone_from(guid);
                }
                if let Some(level) = effective_level {
                    let guid = row.guid.clone();
                    s.gameplay.effective_levels.insert(guid, *level);
                }
                if unit == "player"
                    && let Some(index) = race_index
                {
                    s.gameplay.player_race_index = *index;
                }
                if let Some(sex) = sex {
                    s.gameplay.unit_sex.insert(unit.clone(), *sex);
                }
                emit!("UNIT_NAME_UPDATE", unit);
                emit!("UNIT_LEVEL", unit);
            }
            RemoveUnit { unit } => {
                if unit == "player" {
                    return Err(invalid("the player cannot be removed"));
                }
                remove_unit(s, unit);
                emit!("UNIT_TARGETABLE_CHANGED", unit);
            }
            SetUnitStatus {
                unit,
                dead,
                ghost,
                afk,
                dnd,
                connected,
                resting,
                in_range,
            } => {
                let row = unit_record(s, unit);
                let was_dead = row.health <= 0;
                if let Some(dead) = dead {
                    if *dead {
                        row.health = 0;
                    } else if was_dead {
                        row.health = row.max_health.max(1);
                    }
                }
                let status = s.gameplay.unit_status.entry(unit.clone()).or_default();
                if let Some(afk) = afk {
                    status.afk = *afk;
                }
                if let Some(dnd) = dnd {
                    status.dnd = *dnd;
                }
                if let Some(connected) = connected {
                    status.connected = *connected;
                }
                if let Some(in_range) = in_range {
                    s.gameplay.group.unit_ranges.insert(unit.clone(), *in_range);
                }
                emit!("UNIT_FLAGS", unit);
                if unit == "player" {
                    if let Some(ghost) = ghost {
                        s.gameplay.player_is_ghost = *ghost;
                    }
                    if let Some(dead) = dead
                        && *dead != was_dead
                    {
                        emit!(if *dead { "PLAYER_DEAD" } else { "PLAYER_ALIVE" });
                    }
                    if let Some(resting) = resting
                        && *resting != s.gameplay.resting
                    {
                        s.gameplay.resting = *resting;
                        emit!("PLAYER_UPDATE_RESTING");
                    }
                }
            }
            SetUnitThreat {
                unit,
                target,
                status,
                scaled_pct,
                raw_pct,
                threat_value,
            } => {
                s.gameplay.unit_threat.insert(
                    (unit.clone(), target.clone()),
                    Threat {
                        status: *status,
                        tanking: *status >= 2,
                        scaled: *scaled_pct,
                        raw: *raw_pct,
                        amount: *threat_value as f64,
                        ..Default::default()
                    },
                );
                emit!("UNIT_THREAT_SITUATION_UPDATE", unit);
            }
            RemoveAura {
                unit,
                aura_instance_id,
                spell_id,
            } => {
                if aura_instance_id.is_none() && spell_id.is_none() {
                    return Err(invalid("remove_aura needs an aura_instance_id or spell_id"));
                }
                let mut removed = Vec::new();
                let mut removed_spells = Vec::new();
                if let Some(auras) = s.world.auras.get_mut(unit) {
                    auras.retain(|a| {
                        let matches = aura_instance_id.is_none_or(|id| a.aura_instance_id == id)
                            && spell_id.is_none_or(|id| a.spell_id == id);
                        if matches {
                            removed.push(a.aura_instance_id);
                            removed_spells.push(a.spell_id);
                        }
                        !matches
                    });
                }
                if emit_events {
                    for sid in removed_spells {
                        crate::c_api::unit_auras::aura_sound::fire_matching(
                            s,
                            crate::c_api::unit_auras::aura_sound::AuraSoundTrigger::Removed,
                            unit,
                            sid,
                        );
                    }
                }
                emit!(
                    "UNIT_AURA",
                    unit,
                    json!({"removedAuraInstanceIDs": removed})
                );
            }
            ClearAuras { unit } => {
                let removed_spells: Vec<u32> = s
                    .world
                    .auras
                    .remove(unit)
                    .map(|list| list.into_iter().map(|a| a.spell_id).collect())
                    .unwrap_or_default();
                if emit_events {
                    for sid in removed_spells {
                        crate::c_api::unit_auras::aura_sound::fire_matching(
                            s,
                            crate::c_api::unit_auras::aura_sound::AuraSoundTrigger::Removed,
                            unit,
                            sid,
                        );
                    }
                }
                emit!("UNIT_AURA", unit, json!({"isFullUpdate": true}));
            }
            SetSpecialization { spec_index } => {
                let old = s.gameplay.specialization_index;
                s.gameplay.specialization_index = Some(*spec_index);
                emit!("PLAYER_SPECIALIZATION_CHANGED", "player");
                emit!("ACTIVE_TALENT_GROUP_CHANGED", spec_index, old);
            }
            StartCast {
                unit,
                spell_id,
                name,
                duration_sec,
                icon,
                is_channel,
                empower_stages,
            } => {
                let game = &mut s.gameplay;
                game.last_cast_id = game.last_cast_id.wrapping_add(1);
                let id = game.last_cast_id;
                let now = s.clock.seconds();
                let cast = CastInfoSnapshot {
                    spell_name: name.clone(),
                    icon_path: icon.clone(),
                    cast_id: id,
                    spell_id: *spell_id,
                    start_time: now,
                    end_time: now + duration_sec,
                    num_empower_stages: *empower_stages,
                    ..Default::default()
                };
                CastSlot::for_channel(!is_channel).replace(game, unit, None);
                CastSlot::for_channel(*is_channel).replace(game, unit, Some(cast));
                emit!(
                    if *is_channel {
                        "UNIT_SPELLCAST_CHANNEL_START"
                    } else {
                        "UNIT_SPELLCAST_START"
                    },
                    unit,
                    format!("Cast-Sim-{id}"),
                    spell_id
                );
            }
            StopCast {
                unit,
                interrupted,
                is_channel,
            } => {
                if let Some(cast) =
                    CastSlot::for_channel(*is_channel).replace(&mut s.gameplay, unit, None)
                {
                    let event = if *interrupted {
                        "UNIT_SPELLCAST_INTERRUPTED"
                    } else if *is_channel {
                        "UNIT_SPELLCAST_CHANNEL_STOP"
                    } else {
                        "UNIT_SPELLCAST_STOP"
                    };
                    emit!(
                        event,
                        unit,
                        format!("Cast-Sim-{}", cast.cast_id),
                        cast.spell_id
                    );
                }
            }
            SetSpellOverlay { spell_id, active } => {
                if *active {
                    s.spell_overlays.insert(*spell_id);
                } else {
                    s.spell_overlays.remove(spell_id);
                }
                emit!(
                    if *active {
                        "SPELL_ACTIVATION_OVERLAY_GLOW_SHOW"
                    } else {
                        "SPELL_ACTIVATION_OVERLAY_GLOW_HIDE"
                    },
                    spell_id
                );
            }
            SetComboPoints {
                unit,
                target,
                points,
            } => {
                s.gameplay
                    .combo_points
                    .insert((unit.clone(), target.clone()), *points);
                emit!("UNIT_POWER_UPDATE", unit, "COMBO_POINTS");
            }
            SetStagger { amount } => {
                s.gameplay.inventory.stagger_amount = *amount;
                emit!("UNIT_ABSORB_AMOUNT_CHANGED", "player");
            }
            SetTotem {
                slot,
                name,
                spell_id,
                duration_sec,
                icon,
            } => {
                if !(1..=4).contains(slot) {
                    return Err(invalid("totem slot must be between 1 and 4"));
                }
                s.gameplay.totems[*slot - 1] = (*duration_sec > 0.).then(|| Totem {
                    name: name.clone(),
                    start: s.clock.seconds(),
                    duration: *duration_sec,
                    icon: *icon,
                    spell: *spell_id,
                    ..Default::default()
                });
                emit!("PLAYER_TOTEM_UPDATE", slot);
            }
            SetActionSlot {
                slot,
                action_type,
                id,
                sub_type,
            } => {
                let action = match action_type.as_str() {
                    "spell" => Action::Spell(*id),
                    "item" => Action::Item(*id),
                    "macro" => Action::Macro(*id),
                    "flyout" => Action::Flyout(*id),
                    "equipmentset" => Action::EquipmentSet(*id),
                    "outfit" => Action::Outfit(*id),
                    "summonmount" => Action::Mount(*id),
                    "summonpet" => Action::Pet(id.to_string()),
                    kind => return Err(invalid(format!("unknown action bar type {kind:?}"))),
                };
                s.gameplay.action_bar.slots.insert(
                    *slot,
                    ActionSlot {
                        action,
                        sub_type: sub_type.clone(),
                        text: None,
                        auto_repeat: false,
                        press_hold: false,
                        helpful: false,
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
                emit!("ACTIONBAR_SLOT_CHANGED", slot);
            }
            SetCooldownViewer {
                cooldown_id,
                spell_id,
                category,
                charges,
            } => {
                let spell = i32::try_from(*spell_id)
                    .map_err(|_| invalid("cooldown viewer spell ID exceeds i32"))?;
                s.gameplay.cooldown_viewer_cooldowns.insert(
                    *cooldown_id,
                    CooldownViewerCooldown {
                        cooldown_id: *cooldown_id,
                        spell_id: Some(spell),
                        category: *category,
                        charges: *charges > 0,
                        is_known: true,
                        ..Default::default()
                    },
                );
                s.gameplay.cooldown_viewer_availability.is_available = true;
                s.gameplay
                    .cooldown_viewer_availability
                    .failure_reason
                    .clear();
                emit!("COOLDOWN_VIEWER_DATA_LOADED");
                emit!("SPELL_UPDATE_COOLDOWN");
            }
            SetGroup {
                is_raid,
                leader,
                members,
            } => {
                set_group(s, *is_raid, leader, members)?;
                emit!("GROUP_ROSTER_UPDATE");
            }
            SetRaidTarget { unit, marker } => {
                let guid = &s
                    .world
                    .units
                    .get(unit)
                    .ok_or_else(|| invalid(format!("unknown raid target {unit}")))?
                    .guid;
                match marker {
                    Some(marker @ 1..=8) => {
                        s.gameplay.raid_targets.insert(guid.clone(), *marker);
                    }
                    Some(0) | None => {
                        s.gameplay.raid_targets.remove(guid);
                    }
                    _ => return Err(invalid("raid marker must be between 0 and 8")),
                }
                emit!("RAID_TARGET_UPDATE");
            }
            SetEncounter {
                active,
                encounter_id,
                encounter_name,
                difficulty_id,
                group_size,
                success,
            } => {
                s.encounter_active = *active;
                if *active {
                    emit!(
                        "ENCOUNTER_START",
                        encounter_id,
                        encounter_name,
                        difficulty_id,
                        group_size
                    );
                } else {
                    emit!(
                        "ENCOUNTER_END",
                        encounter_id,
                        encounter_name,
                        difficulty_id,
                        group_size,
                        u8::from(*success)
                    );
                }
            }
            SetChallengeMode {
                active,
                map_id,
                level,
            } => {
                s.challenge_active = *active;
                s.gameplay.active_challenge_map = active.then_some(*map_id);
                s.gameplay.keystone = active.then_some((*map_id, *level));
                emit!(if *active {
                    "CHALLENGE_MODE_START"
                } else {
                    "CHALLENGE_MODE_COMPLETED"
                });
            }
            SetInstance {
                name,
                instance_type,
                difficulty_id,
                map_id,
                max_players,
            } => {
                s.gameplay.instance = Some(Instance {
                    name: name.clone(),
                    kind: instance_type.clone(),
                    max_players: *max_players,
                    id: *map_id,
                    ..Default::default()
                });
                s.gameplay.instance_difficulty = Some(*difficulty_id);
                s.gameplay.aura_sounds.clear();
                emit!("ZONE_CHANGED_NEW_AREA");
            }
            SetZone {
                zone_name,
                subzone_name,
                map_id,
                x,
                y,
                pvp_territory,
            } => {
                let map_changed =
                    map_id.is_some_and(|next| s.unit_maps.get("player").copied() != Some(next));
                let zone_changed = s.world.zone_name != *zone_name;
                s.world.zone_name.clone_from(zone_name);
                if let Some(name) = subzone_name {
                    s.world.subzone_name.clone_from(name);
                }
                if let Some(map_id) = map_id {
                    s.unit_maps.insert("player".into(), *map_id);
                }
                if map_changed || zone_changed {
                    s.gameplay.aura_sounds.clear();
                }
                if let Some(&id) = s.unit_maps.get("player")
                    && (x.is_some() || y.is_some())
                {
                    let pos = s
                        .unit_map_positions
                        .entry((id, "player".into()))
                        .or_default();
                    if let Some(x) = x {
                        pos.0 = *x;
                    }
                    if let Some(y) = y {
                        pos.1 = *y;
                    }
                }
                if let Some(territory) = pvp_territory {
                    s.gameplay.zone_pvp.territory.clone_from(territory);
                }
                emit!("ZONE_CHANGED_NEW_AREA");
                emit!("ZONE_CHANGED");
            }
            SpawnNameplate {
                unit,
                name,
                guid,
                class_file,
                level,
                health,
                max_health,
            } => {
                let row = unit_record(s, unit);
                row.name.clone_from(name);
                if let Some(guid) = guid {
                    row.guid.clone_from(guid);
                }
                if let Some(class) = class_file {
                    row.class_file.clone_from(class);
                }
                row.level = *level;
                row.health = *health;
                row.max_health = *max_health;
                if s.nameplates.contains_key(unit) {
                    return Ok(());
                }
                let parent = s.widgets.get_id_by_name("WorldFrame");
                drop(state);
                let lua = self.env.lua.state_mut();
                let (id, created) = match self.free_nameplates.pop() {
                    Some(id) => (id, false),
                    None => (frame::allocate(lua, "Frame", None, parent)?.0, true),
                };
                {
                    let mut host = self.env.state.borrow_mut();
                    host.nameplates.insert(unit.clone(), id);
                    host.widgets.set_visible(id, true);
                }
                if emit_events {
                    if created {
                        self.env.lua.reset_instruction_count();
                        let lua = self.env.lua.state_mut();
                        let object = frame::reference(lua, id);
                        frame::event(lua, "NAME_PLATE_CREATED", &[object])?;
                    }
                    return self.fire_event("NAME_PLATE_UNIT_ADDED", &[unit.clone().into()]);
                }
                return Ok(());
            }
            RemoveNameplate { unit } => {
                let Some(id) = s.nameplates.get(unit).copied() else {
                    return Ok(());
                };
                drop(state);
                let result = if emit_events {
                    self.fire_event("NAME_PLATE_UNIT_REMOVED", &[unit.clone().into()])
                } else {
                    Ok(())
                };
                let mut host = self.env.state.borrow_mut();
                host.nameplates.remove(unit);
                host.widgets.set_visible(id, false);
                self.free_nameplates.push(id);
                return result;
            }
            SetMoney { copper } => {
                s.gameplay.inventory.money = *copper;
                emit!("PLAYER_MONEY");
            }
            SetBagSlot {
                bag,
                slot,
                item_id,
                count,
                item_link,
                quality,
            } => {
                if !(1..=u16::MAX as usize).contains(slot) {
                    return Err(invalid("bag slot must be between 1 and 65535"));
                }
                let slots = s.bags.entry(*bag).or_default();
                if slots.len() < *slot {
                    slots.resize(*slot, None);
                }
                slots[*slot - 1] = item_id.map(|id| (id, *count));
                if let Some(id) = item_id {
                    item_metadata(&mut s.gameplay.inventory, *id, item_link, *quality);
                }
                emit!("BAG_UPDATE", bag);
                emit!("BAG_UPDATE_DELAYED");
            }
            SetEquipmentSlot {
                unit,
                slot,
                item_id,
                item_link,
                quality,
                durability,
            } => {
                let slots = s.equipment.entry(unit.clone()).or_default();
                let inv = &mut s.gameplay.inventory;
                if let Some(old) = slots.remove(slot)
                    && unit == "player"
                    && Some(old) != *item_id
                {
                    inv.equipped_durability.remove(&(*slot, old));
                }
                if let Some(id) = item_id {
                    slots.insert(*slot, *id);
                    item_metadata(inv, *id, item_link, *quality);
                    if unit == "player"
                        && let Some(durability) = durability
                    {
                        inv.equipped_durability.insert((*slot, *id), *durability);
                    }
                }
                emit!("PLAYER_EQUIPMENT_CHANGED", slot, item_id.is_some());
                emit!("UNIT_INVENTORY_CHANGED", unit);
            }
            SetCurrency {
                currency_id,
                quantity,
                name,
                max_quantity,
            } => {
                let row = s
                    .gameplay
                    .currency_info
                    .entry(*currency_id)
                    .or_insert_with(|| json!({"currencyID":currency_id}));
                row["quantity"] = json!(quantity);
                if let Some(name) = name {
                    row["name"] = json!(name);
                }
                if let Some(max) = max_quantity {
                    row["maxQuantity"] = json!(max);
                }
                emit!("CURRENCY_DISPLAY_UPDATE", currency_id, quantity);
            }
            SetMerchant { open, items } => {
                s.gameplay.merchant_items.clone_from(items);
                emit!(if *open {
                    "MERCHANT_SHOW"
                } else {
                    "MERCHANT_CLOSED"
                });
            }
            AddOwnedAuction {
                auction_id,
                item_id,
                quantity,
                buyout_amount,
                status,
            } => {
                let signed =
                    |n: u32| i32::try_from(n).map_err(|_| invalid("auction field exceeds i32"));
                s.gameplay.auction_owned.push(OwnedAuction {
                    auction_id: signed(*auction_id)?,
                    item_id: signed(*item_id)?,
                    quantity: signed(*quantity)?,
                    status: signed(*status)?,
                    buyout_amount: i64::try_from(*buyout_amount)
                        .map_err(|_| invalid("auction buyout exceeds i64"))?,
                    ..Default::default()
                });
                emit!("OWNED_AUCTIONS_UPDATED");
            }
            AddMailMessage {
                sender,
                subject,
                body,
                money,
                days_left,
            } => {
                s.gameplay.inbox.push(InboxMessage {
                    sender: sender.clone(),
                    subject: subject.clone(),
                    body: body.clone(),
                    money: *money,
                    days_left: *days_left,
                });
                emit!("MAIL_INBOX_UPDATE");
            }
            ReceiveChatMessage {
                event,
                message,
                sender,
                language,
                channel_name,
            } => {
                chat_event = if event.starts_with("CHAT_MSG_") {
                    event.clone()
                } else {
                    format!("CHAT_MSG_{event}")
                };
                let guid = s
                    .world
                    .units
                    .get(sender)
                    .or_else(|| s.world.units.values().find(|u| &u.name == sender))
                    .map(|u| u.guid.as_str())
                    .unwrap_or_default();
                emit!(
                    &chat_event,
                    message,
                    sender,
                    language,
                    channel_name,
                    sender,
                    "",
                    0,
                    0,
                    channel_name,
                    0,
                    s.event_trace.len() + 1,
                    guid
                );
            }
            ReceiveAddonMessage {
                prefix,
                message,
                distribution,
                sender,
            } => {
                emit!("CHAT_MSG_ADDON", prefix, message, distribution, sender);
            }
            SetLossOfControl {
                unit,
                loc_type,
                spell_id,
                display_text,
                duration_sec,
                icon_texture,
                priority,
            } => {
                let data = s
                    .gameplay
                    .active_loss_of_control
                    .entry(unit.clone())
                    .or_default();
                data.push(ActiveLossOfControlData {
                    loc_type: loc_type.clone(),
                    spell_id: (*spell_id).into(),
                    display_text: display_text.clone(),
                    icon_texture: (*icon_texture).into(),
                    start_time: Some(s.clock.seconds()),
                    time_remaining: Some(*duration_sec),
                    duration: Some(*duration_sec),
                    lockout_school: 0.,
                    priority: (*priority).into(),
                    display_type: 0.,
                    aura_instance_id: None,
                });
                emit!("LOSS_OF_CONTROL_ADDED", data.len());
                emit!("LOSS_OF_CONTROL_UPDATE");
            }
            ClearLossOfControl { unit } => {
                s.gameplay.active_loss_of_control.remove(unit);
                emit!("LOSS_OF_CONTROL_UPDATE");
            }
            SetSecrecy {
                stats,
                cooldowns,
                auras,
                hide_unit_guid,
                own_unit_guid,
            } => {
                let sec = &mut s.gameplay.secrecy;
                if let Some(v) = stats {
                    sec.stats = *v;
                }
                if let Some(v) = cooldowns {
                    sec.cooldowns = *v;
                }
                if let Some(v) = auras {
                    sec.auras = *v;
                }
                if let Some(guid) = hide_unit_guid {
                    sec.hidden_unit_guids.insert(guid.clone());
                }
                if let Some(guid) = own_unit_guid {
                    sec.owned_unit_guids.insert(guid.clone());
                }
            }
            SetGameRule {
                name,
                integer,
                number,
                text,
            } => {
                let lua = self.env.lua.state_mut();
                let enums = lua.get_global_val("Enum");
                let rules = table_get(lua, enums, "GameRule");
                let key = table_get(lua, rules, name)
                    .as_number()
                    .map(|id| (id as i64).to_string())
                    .unwrap_or_else(|| name.clone());
                s.gameplay.game_rules.insert(
                    key,
                    GameRuleValue {
                        integer: *integer,
                        number: *number,
                        text: text.clone(),
                    },
                );
            }
            SetMovementState {
                moving,
                speed,
                mounted,
                flying,
                swimming,
                falling,
                stealthed,
            } => {
                let m = &mut s.gameplay.movement;
                let mount_changed = mounted.is_some_and(|v| v != m.mounted);
                let stealth_changed = stealthed.is_some_and(|v| v != m.stealthed);
                if let Some(v) = moving {
                    m.moving = *v;
                }
                if let Some(v) = speed {
                    m.speed = *v;
                }
                if let Some(v) = mounted {
                    m.mounted = *v;
                }
                if let Some(v) = flying {
                    m.flying = *v;
                }
                if let Some(v) = swimming {
                    m.swimming = *v;
                }
                if let Some(v) = falling {
                    m.falling = *v;
                }
                if let Some(v) = stealthed {
                    m.stealthed = *v;
                }
                if mount_changed {
                    emit!("PLAYER_MOUNT_DISPLAY_CHANGED");
                }
                if stealth_changed {
                    emit!("UPDATE_STEALTH");
                }
            }
            SetShapeshiftForm {
                active_index,
                forms,
            } => {
                if let Some(specs) = forms {
                    s.gameplay.shapes.forms = specs
                        .iter()
                        .enumerate()
                        .map(
                            |(i, spec)| crate::lua_api::globals::shapeshift::ShapeshiftForm {
                                name: spec.name.clone(),
                                texture: spec.texture.clone(),
                                spell_id: spec.spell_id,
                                is_active: *active_index == (i as u32 + 1),
                                is_castable: spec.is_castable,
                            },
                        )
                        .collect();
                    emit!("UPDATE_SHAPESHIFT_FORMS");
                } else {
                    for (i, form) in s.gameplay.shapes.forms.iter_mut().enumerate() {
                        form.is_active = *active_index == (i as u32 + 1);
                    }
                }
                emit!("UPDATE_SHAPESHIFT_FORM");
            }
            SetFocus { unit_guid } => {
                s.world.focus_guid = unit_guid.clone();
                emit!("PLAYER_FOCUS_CHANGED");
            }
            SetMouseover { unit_guid } => {
                s.world.mouseover_guid = unit_guid.clone();
                emit!("UPDATE_MOUSEOVER_UNIT");
            }
            SetKnownSpell {
                spell_id,
                known,
                spell_bank,
                override_spell_id,
            } => {
                if *known {
                    s.gameplay.known_spells.insert(*spell_id, *spell_bank);
                    s.gameplay
                        .spellbook_entries
                        .entry(*spell_bank)
                        .or_default()
                        .insert(*spell_id);
                } else {
                    s.gameplay.known_spells.remove(spell_id);
                    if let Some(set) = s.gameplay.spellbook_entries.get_mut(spell_bank) {
                        set.remove(spell_id);
                    }
                }
                if let Some(ov) = override_spell_id {
                    s.gameplay
                        .spellbook_overrides
                        .insert((*spell_bank, *spell_id), *ov);
                }
                emit!("SPELLS_CHANGED");
            }
            SetSpellCooldown {
                spell_id,
                start_time,
                duration,
            } => {
                let start = start_time.unwrap_or_else(|| s.clock.seconds());
                if *duration <= 0.0 {
                    s.gameplay.spell_cooldowns.remove(spell_id);
                } else {
                    s.gameplay
                        .spell_cooldowns
                        .insert(*spell_id, (start, *duration));
                }
                emit!("SPELL_UPDATE_COOLDOWN");
            }
            SetSpellCharges {
                spell_id,
                current_charges,
                max_charges,
                cooldown_start_time,
                cooldown_duration,
                charge_mod_rate,
            } => {
                let start = cooldown_start_time.unwrap_or_else(|| {
                    if *cooldown_duration > 0.0 {
                        s.clock.seconds()
                    } else {
                        0.0
                    }
                });
                s.gameplay.spell_charges.insert(
                    *spell_id,
                    crate::c_api::gameplay::SpellChargeState {
                        current_charges: *current_charges,
                        max_charges: *max_charges,
                        cooldown_start_time: start,
                        cooldown_duration: *cooldown_duration,
                        charge_mod_rate: *charge_mod_rate,
                    },
                );
                emit!("SPELL_UPDATE_CHARGES");
            }
            SetQuestLogEntry {
                quest_id,
                title,
                level,
                is_complete,
                is_story,
                is_bounty,
                is_task,
                is_on_map,
            } => {
                let entry = crate::c_api::quest::log::QuestLogEntry {
                    title: title.clone(),
                    level: *level,
                    is_collapsed: false,
                    is_complete: *is_complete,
                    is_on_map: *is_on_map,
                    has_local_poi: *is_on_map,
                    is_task: *is_task,
                    is_bounty: *is_bounty,
                    is_story: *is_story,
                    quest_id: Some(*quest_id),
                };
                if let Some(slot) = s
                    .gameplay
                    .quest_log
                    .entries
                    .iter_mut()
                    .find(|q| q.quest_id == Some(*quest_id))
                {
                    *slot = entry;
                } else {
                    s.gameplay.quest_log.entries.push(entry);
                }
                emit!("QUEST_LOG_UPDATE");
            }
            SetReputationFaction {
                faction_id,
                name,
                reaction,
                standing,
                bottom,
                top,
                is_watched,
                is_account_wide,
            } => {
                let row = crate::c_api::reputation::ReputationFaction {
                    faction_id: *faction_id,
                    name: Some(name.clone()),
                    reaction: *reaction,
                    bottom: *bottom,
                    top: *top,
                    standing: *standing,
                    is_account_wide: *is_account_wide,
                    ..Default::default()
                };
                if let Some(existing) = s
                    .gameplay
                    .reputation
                    .factions
                    .iter_mut()
                    .find(|f| f.faction_id == *faction_id)
                {
                    *existing = row;
                } else {
                    s.gameplay.reputation.factions.push(row);
                }
                if *is_watched {
                    s.gameplay.reputation.watched_faction_id = Some(*faction_id);
                }
                emit!("UPDATE_FACTION");
            }
            SetMajorFactionRenown {
                faction_id,
                name,
                renown_level,
                max_level,
                reputation_earned,
                level_threshold,
                is_unlocked,
            } => {
                let old = s
                    .gameplay
                    .renown
                    .rows
                    .get(faction_id)
                    .map(|r| r.renown_level)
                    .unwrap_or(0);
                let row = s.gameplay.renown.rows.entry(*faction_id).or_default();
                row.faction_id = *faction_id;
                row.name.clone_from(name);
                row.renown_level = *renown_level;
                row.max_level = *max_level;
                row.renown_reputation_earned = *reputation_earned;
                row.renown_level_threshold = *level_threshold;
                row.is_unlocked = *is_unlocked;
                emit!(
                    "MAJOR_FACTION_RENOWN_LEVEL_CHANGED",
                    faction_id,
                    renown_level,
                    old
                );
            }
            SetCombatStats {
                unit,
                armor,
                defense_base,
                defense_bonus,
                dodge,
                parry,
                block,
                hit,
                spell_hit,
                crit,
                haste,
                attack_power,
                bonus_healing,
            } => {
                let guid = s
                    .world
                    .units
                    .get(unit)
                    .map(|u| u.guid.clone())
                    .unwrap_or_else(|| unit.clone());
                let st = s.gameplay.combat_stats.entry(guid).or_default();
                if let Some(a) = armor {
                    st.armor = [*a, *a, 0, 0, 0];
                }
                if let Some(b) = defense_base {
                    st.defense.0 = *b;
                }
                if let Some(b) = defense_bonus {
                    st.defense.1 = *b;
                }
                if let Some(v) = dodge {
                    st.dodge = *v;
                }
                if let Some(v) = parry {
                    st.parry = *v;
                }
                if let Some(v) = block {
                    st.block = *v;
                }
                if let Some(v) = hit {
                    st.hit = *v;
                }
                if let Some(v) = spell_hit {
                    st.spell_hit = *v;
                }
                if let Some(v) = crit {
                    st.crit = *v;
                }
                if let Some(v) = haste {
                    st.haste = *v;
                }
                if let Some(v) = attack_power {
                    st.attack = [*v, 0.0, 0.0];
                }
                if let Some(v) = bonus_healing {
                    st.bonus_healing = *v;
                }
                emit!("COMBAT_RATING_UPDATE");
            }
            SetPetActionSlot {
                slot,
                name,
                texture,
                is_token,
                is_active,
                auto_cast_allowed,
                auto_cast_enabled,
                spell_id,
            } => {
                let idx = usize::try_from(slot.checked_sub(1).unwrap_or(usize::MAX as u32))
                    .unwrap_or(usize::MAX);
                if idx >= s.gameplay.pet_bar.slots.len() {
                    return Err(invalid("pet action slot must be in 1..=10"));
                }
                s.gameplay.pet_bar.slots[idx] = crate::lua_api::globals::pet_bar::PetActionSlot {
                    has_action: name.is_some() || spell_id.is_some(),
                    name: name.clone(),
                    texture: texture.clone(),
                    is_token: *is_token,
                    is_active: *is_active,
                    auto_cast_allowed: *auto_cast_allowed,
                    auto_cast_enabled: *auto_cast_enabled,
                    spell_id: *spell_id,
                    ..Default::default()
                };
                emit!("PET_BAR_UPDATE");
            }
            SetGuildBankTab {
                tab,
                name,
                icon,
                is_viewable,
                can_deposit,
                withdrawal_limit,
                remaining_withdrawals,
            } => {
                let idx = usize::try_from(tab.checked_sub(1).unwrap_or(usize::MAX as u32))
                    .unwrap_or(usize::MAX);
                if idx >= 8 {
                    return Err(invalid("guild bank tab must be in 1..=8"));
                }
                let tabs = &mut s.gameplay.guild.bank.tabs;
                if tabs.len() <= idx {
                    tabs.resize_with(idx + 1, Default::default);
                }
                tabs[idx] = crate::c_api::guild_bank::storage::GuildBankTab {
                    name: name.clone(),
                    icon: icon.clone(),
                    is_viewable: *is_viewable,
                    can_deposit: *can_deposit,
                    withdrawal_limit: *withdrawal_limit,
                    remaining_withdrawals: *remaining_withdrawals,
                    is_filtered: false,
                };
                emit!("GUILDBANK_UPDATE_TABS");
            }
            SetGuildBankItem {
                tab,
                slot,
                item_id,
                count,
            } => {
                if *count == 0 || *item_id == 0 {
                    s.gameplay.guild.bank.items.remove(&(*tab, *slot));
                } else {
                    s.gameplay
                        .guild
                        .bank
                        .items
                        .insert((*tab, *slot), (*item_id, *count));
                }
                emit!("GUILDBANKBAGSLOTS_CHANGED");
            }
            AddAuctionBrowseResult {
                auction_id,
                item_id,
                item_level,
                min_price,
                total_quantity,
                contains_owner_item,
            } => {
                s.gameplay.auction_browse_results.push(
                    crate::c_api::auction_house::AuctionBrowseResult {
                        auction_id: *auction_id,
                        item_id: *item_id,
                        item_level: *item_level,
                        min_price: *min_price,
                        total_quantity: *total_quantity,
                        contains_owner_item: *contains_owner_item,
                    },
                );
                emit!("AUCTION_HOUSE_BROWSE_RESULTS_UPDATED");
            }
            SetPlayerInteraction {
                interaction_type,
                open,
            } => {
                if *open {
                    s.gameplay
                        .active_player_interactions
                        .insert(*interaction_type);
                    emit!("PLAYER_INTERACTION_MANAGER_FRAME_SHOW", interaction_type);
                    if *interaction_type == 17 {
                        emit!("MAIL_SHOW");
                    } else if *interaction_type == 10 {
                        s.gameplay.guild.bank.open = true;
                        emit!("GUILDBANKFRAME_OPENED");
                    }
                } else {
                    s.gameplay
                        .active_player_interactions
                        .remove(interaction_type);
                    emit!("PLAYER_INTERACTION_MANAGER_FRAME_HIDE", interaction_type);
                    if *interaction_type == 17 {
                        emit!("MAIL_CLOSED");
                    } else if *interaction_type == 10 {
                        s.gameplay.guild.bank.open = false;
                        emit!("GUILDBANKFRAME_CLOSED");
                    }
                }
            }
            SetGuildInfo {
                name,
                motd,
                faction,
            } => {
                if let Some(n) = name {
                    s.gameplay.guild.name = if n.is_empty() { None } else { Some(n.clone()) };
                }
                if let Some(m) = motd {
                    s.gameplay.guild.motd.clone_from(m);
                }
                if let Some(f) = faction {
                    s.gameplay.guild.faction = Some(*f);
                }
                emit!("PLAYER_GUILD_UPDATE", "player");
                emit!("GUILD_ROSTER_UPDATE");
            }
            SetWeeklyVaultActivity {
                id,
                activity_type,
                index,
                threshold,
                progress,
                level,
                has_rewards,
                can_claim,
            } => {
                let row = crate::c_api::weekly_rewards::GreatVaultActivity {
                    activity_type: *activity_type,
                    id: *id,
                    activity_tier_id: 0,
                    index: *index,
                    threshold: *threshold,
                    progress: *progress,
                    level: *level,
                    rewards: Vec::new(),
                    raid_string: None,
                };
                if let Some(existing) = s
                    .gameplay
                    .weekly
                    .activities
                    .iter_mut()
                    .find(|a| a.activity_type == *activity_type && a.index == *index)
                {
                    *existing = row;
                } else {
                    s.gameplay.weekly.activities.push(row);
                }
                if let Some(v) = has_rewards {
                    s.gameplay.weekly.has_rewards = *v;
                }
                if let Some(v) = can_claim {
                    s.gameplay.weekly.can_claim = *v;
                }
                emit!("WEEKLY_REWARDS_UPDATE");
            }
            SetAchievementEarned {
                achievement_id,
                earned,
            } => {
                s.gameplay.achievements.available.insert(*achievement_id);
                if *earned {
                    s.gameplay.achievements.earned.insert(*achievement_id);
                    emit!("ACHIEVEMENT_EARNED", achievement_id, false);
                } else {
                    s.gameplay.achievements.earned.remove(achievement_id);
                }
            }
            SetMacro { name, icon, body } => {
                let entry = crate::c_api::macros::MacroInfo {
                    name: name.clone(),
                    icon: icon.clone(),
                    body: body.clone(),
                };
                if let Some(existing) = s.gameplay.macros.iter_mut().find(|m| m.name == *name) {
                    *existing = entry;
                } else {
                    s.gameplay.macros.push(entry);
                }
                emit!("UPDATE_MACROS");
            }
            SetKeyBinding { key, command } => {
                if let Some(cmd) = command.as_ref().filter(|c| !c.is_empty()) {
                    s.gameplay.bindings.insert(key.clone(), cmd.clone());
                } else {
                    s.gameplay.bindings.remove(key);
                }
                emit!("UPDATE_BINDINGS");
            }
            SetMawBuffs { spell_ids } => {
                s.gameplay.maw_buffs.clone_from(spell_ids);
                emit!("JAILERS_TOWER_LEVEL_UPDATE");
            }
            SetDueler { guid, real_level } => {
                s.gameplay.dueler = guid.as_ref().map(|g| (g.clone(), real_level.unwrap_or(60)));
                if s.gameplay.dueler.is_some() {
                    emit!("DUEL_INBOUNDS");
                } else {
                    emit!("DUEL_FINISHED");
                }
            }
            SetIncomingResurrection { unit, active } => {
                s.gameplay
                    .unit_status
                    .entry(unit.clone())
                    .or_default()
                    .incoming_resurrection = *active;
                if *active {
                    s.gameplay.incoming_resurrections.insert(unit.clone());
                } else {
                    s.gameplay.incoming_resurrections.remove(unit);
                }
                emit!("INCOMING_RESURRECT_CHANGED", unit);
            }
            SetPredictedCastCost { cost } => {
                s.gameplay.predicted_cast_cost = *cost;
                emit!("UNIT_POWER_UPDATE", "player");
            }
            SetMaskedNames { enabled } => {
                s.gameplay.masked_names_enabled = *enabled;
            }
            SetUnitSelfFound { unit, self_found } => {
                if *self_found {
                    s.gameplay.self_found_units.insert(unit.clone());
                } else {
                    s.gameplay.self_found_units.remove(unit);
                }
            }
            SetForeverExperiencePreset { preset } => {
                s.gameplay.forever_experience_preset = *preset;
            }
            SetMount {
                mount_id,
                name,
                spell_id,
                icon,
                is_collected,
                is_favorite,
                is_usable,
            } => {
                s.gameplay.systems.mounts.insert(
                    *mount_id,
                    crate::c_api::gameplay_systems_extended::MountRecord {
                        mount_id: *mount_id,
                        name: name.clone(),
                        spell_id: *spell_id,
                        icon: *icon,
                        is_collected: *is_collected,
                        is_favorite: *is_favorite,
                        is_usable: *is_usable,
                    },
                );
                emit!("NEW_MOUNT_ADDED", mount_id);
            }
            SetToyCollected {
                item_id,
                collected,
                needs_fanfare,
            } => {
                if *collected {
                    s.gameplay.usable_toys.insert(*item_id);
                } else {
                    s.gameplay.usable_toys.remove(item_id);
                }
                if *needs_fanfare {
                    s.gameplay.toy_fanfare.insert(*item_id);
                } else {
                    s.gameplay.toy_fanfare.remove(item_id);
                }
                emit!("TOYS_UPDATED", item_id, collected);
            }
            SetTransmogFavorite {
                appearance_id,
                favorite,
            } => {
                if *favorite {
                    s.gameplay
                        .systems
                        .favorite_transmog_appearances
                        .insert(*appearance_id);
                } else {
                    s.gameplay
                        .systems
                        .favorite_transmog_appearances
                        .remove(appearance_id);
                }
                emit!("TRANSMOG_COLLECTION_UPDATED");
            }
            SetTraitNodeRank {
                config_id,
                node_id,
                rank,
                max_rank,
                selection_entry_id,
            } => {
                let t = &mut s.gameplay.talents;
                t.node_max_ranks.insert(*node_id, (*max_rank).max(*rank));
                if *rank == 0 {
                    t.committed_ranks.remove(&(*config_id, *node_id));
                } else {
                    t.committed_ranks.insert((*config_id, *node_id), *rank);
                }
                if let Some(eid) = selection_entry_id {
                    t.committed_selections.insert((*config_id, *node_id), *eid);
                }
                emit!("TRAIT_CONFIG_UPDATED", config_id);
            }
            SetTraitCurrency {
                currency_id,
                quantity,
                spent,
            } => {
                s.gameplay
                    .talents
                    .currency_balances
                    .insert(*currency_id, (*quantity, *spent));
                emit!("TRAIT_TREE_CURRENCY_INFO_UPDATED", currency_id);
            }
            SetQuestObjective {
                quest_id,
                text,
                objective_type,
                num_fulfilled,
                num_required,
                finished,
            } => {
                let obj = serde_json::json!({
                    "text": text,
                    "type": if objective_type.is_empty() { "monster" } else { objective_type.as_str() },
                    "numFulfilled": num_fulfilled,
                    "numRequired": num_required,
                    "finished": finished,
                });
                s.gameplay
                    .quest_log
                    .quest_objectives
                    .entry(*quest_id)
                    .or_default()
                    .push(obj);
                emit!("QUEST_LOG_UPDATE");
            }
            SetQuestCompleted {
                quest_id,
                completed,
                account_wide,
            } => {
                if *completed {
                    s.gameplay.quest_log.completed_quests.insert(*quest_id);
                    if *account_wide {
                        s.gameplay
                            .quest_log
                            .account_completed_quests
                            .insert(*quest_id);
                    }
                } else {
                    s.gameplay.quest_log.completed_quests.remove(quest_id);
                    if *account_wide {
                        s.gameplay
                            .quest_log
                            .account_completed_quests
                            .remove(quest_id);
                    }
                }
                emit!("QUEST_LOG_UPDATE");
            }
            AddAuctionBid {
                auction_id,
                item_id,
                item_level,
                quantity,
                bid_amount,
                buyout_amount,
                bidder,
            } => {
                s.gameplay
                    .auction_bids
                    .push(crate::c_api::auction_house::BidAuction {
                        auction_id: *auction_id,
                        item_id: *item_id,
                        item_level: *item_level,
                        quantity: *quantity,
                        bid_amount: *bid_amount,
                        buyout_amount: *buyout_amount,
                        time_left: 3,
                        time_left_seconds: 43200,
                        bidder: bidder.clone(),
                    });
                emit!("BIDS_UPDATED");
            }
            AddAuctionReplicateItem {
                name,
                texture,
                count,
                quality_id,
                item_link,
                time_left,
            } => {
                s.gameplay.auction_replicate_items.push(
                    crate::c_api::auction_house::ReplicateItem {
                        name: name.clone(),
                        texture: *texture,
                        count: *count,
                        quality_id: *quality_id,
                        usable: true,
                        level: 1,
                        level_type: String::new(),
                        item_link: item_link.clone(),
                        time_left: *time_left,
                        battle_pet: None,
                    },
                );
                emit!("REPLICATE_ITEM_LIST_UPDATE");
            }
            SetEncounterLoot { slots } => {
                s.gameplay.pending_loot = Some(slots.clone());
                emit!("LOOT_OPENED", false);
            }
            SetLootRoll {
                roll_id,
                duration_sec,
            } => {
                if *duration_sec <= 0.0 {
                    s.gameplay.loot_rolls.remove(roll_id);
                } else {
                    s.gameplay.loot_rolls.insert(*roll_id, *duration_sec);
                    emit!("START_LOOT_ROLL", roll_id, duration_sec);
                }
            }
            SetLfgSearchResults {
                result_ids,
                active_listing,
            } => {
                s.gameplay
                    .group_finder
                    .search_results
                    .clone_from(result_ids);
                if active_listing.is_some() {
                    s.gameplay
                        .group_finder
                        .active_listing
                        .clone_from(active_listing);
                    emit!("LFG_LIST_ACTIVE_ENTRY_UPDATE");
                }
                emit!("LFG_LIST_SEARCH_RESULTS_RECEIVED");
            }
            SetGuildMember {
                name,
                guid,
                rank_index,
                online,
            } => {
                let rec = crate::c_api::club::GuildMember {
                    name: name.clone(),
                    guid: guid.clone(),
                    rank_index: *rank_index,
                    online: *online,
                };
                if let Some(existing) = s
                    .gameplay
                    .guild
                    .members
                    .iter_mut()
                    .find(|m| m.name == *name)
                {
                    *existing = rec;
                } else {
                    s.gameplay.guild.members.push(rec);
                }
                emit!("GUILD_ROSTER_UPDATE");
            }
            SetGossipOptions { open, options } => {
                s.gameplay.systems.gossip_open = *open;
                s.gameplay.systems.gossip_options.clone_from(options);
                if *open {
                    emit!("GOSSIP_SHOW");
                } else {
                    emit!("GOSSIP_CLOSED");
                }
            }
            SetProfessionState {
                skill_line_id,
                child_skill_line_id,
                bank_money,
                bank_tabs,
            } => {
                if let Some(id) = skill_line_id {
                    s.gameplay.economy.trade_skill_open = Some(*id);
                }
                if let Some(cid) = child_skill_line_id {
                    s.gameplay.economy.trade_skill_child_line = *cid;
                }
                if let Some((bt, amt)) = bank_money {
                    s.gameplay.economy.bank_money.insert(*bt, *amt);
                }
                if let Some((bt, tabs)) = bank_tabs {
                    s.gameplay.economy.bank_tabs.insert(*bt, *tabs);
                }
            }
            SetOfflineDomainValue {
                namespace,
                key,
                value,
            } => {
                if let Some(v) = value {
                    s.gameplay
                        .offline_domain
                        .insert((namespace.clone(), key.clone()), v.clone());
                } else {
                    s.gameplay
                        .offline_domain
                        .remove(&(namespace.clone(), key.clone()));
                }
            }
            _ => return Err(invalid("expected a gameplay action")),
        }
        drop(state);
        if emit_events {
            for (name, args) in events {
                self.fire_event(name, &args)?;
            }
        }
        Ok(())
    }
}
