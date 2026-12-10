// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_action_bar_queries and globals/inventory_verbs, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{
    LuaApiMut, LuaResult, Val, table_security::unwrap_secret, vm::state::LuaState,
};
use std::collections::BTreeMap;
mod caps;

#[derive(Clone)]
pub enum Action {
    Spell(u32),
    Item(u32),
    Macro(u32),
    Flyout(u32),
    EquipmentSet(u32),
    Outfit(u32),
    Mount(u32),
    Pet(String),
}
pub struct ActionSlot {
    pub action: Action,
    pub sub_type: Option<String>,
    pub text: Option<String>,
    pub auto_repeat: bool,
    pub press_hold: bool,
    pub helpful: bool,
    pub harmful: bool,
    pub consumable: bool,
    pub stackable: bool,
    pub attack: bool,
    pub texture: Option<u32>,
    pub current: bool,
    pub usable: bool,
    pub insufficient_power: bool,
    pub autocast_allowed: bool,
    pub autocast_enabled: bool,
    pub requires_range: bool,
    pub range_by_guid: BTreeMap<String, bool>,
}
#[derive(Default)]
pub struct Pages {
    pub vehicle_bar_index: i32,
    pub override_bar_index: i32,
    pub temp_shapeshift_bar_index: i32,
    pub bonus_bar_index: i32,
    pub override_bar_skin: Option<i32>,
    pub has_vehicle_action_bar: bool,
    pub has_override_action_bar: bool,
    pub has_bonus_action_bar: bool,
    pub has_temp_shapeshift_action_bar: bool,
    pub extra_spell: Option<u32>,
    pub possess_bar_visible: bool,
    pub override_bar_shows_health_bar: bool,
    pub override_bar_shows_mana_bar: bool,
}
pub struct ActionBar {
    pub keyring_ui_enabled: bool,
    pub spell_labels: BTreeMap<i32, std::collections::BTreeSet<i32>>,
    pub pages: Pages,
    pub page: u32,
    pub buttons: BTreeMap<u64, u32>,
    pub range_checks: std::collections::BTreeSet<u32>,
    pub assisted: AssistedCombat,
    pub slots: BTreeMap<u32, ActionSlot>,
}
impl Default for ActionBar {
    fn default() -> Self {
        Self {
            page: 1,
            keyring_ui_enabled: false,
            spell_labels: Default::default(),
            pages: Default::default(),
            slots: BTreeMap::new(),
            buttons: BTreeMap::new(),
            range_checks: Default::default(),
            assisted: AssistedCombat::default(),
        }
    }
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    caps::install(s)?;
    for (name, method) in [
        ("GetActionInfo", info as lychee_lua_vm::RustFn),
        ("HasAction", has),
        ("GetActionTexture", texture),
        ("IsCurrentAction", current),
        ("IsUsableAction", usable),
        ("ActionHasRange", range_required),
        ("IsActionInRange", in_range),
        ("GetActionBarPage", page),
    ] {
        s.register_function(name, method)?;
    }
    {
        crate::c_api::register_namespace(
            s,
            "C_ActionBar",
            &[
                ("HasAction", has),
                ("GetActionTexture", texture),
                ("IsCurrentAction", current),
                ("IsUsableAction", usable),
                ("EnableActionRangeCheck", |s| {
                    let slot = slot(s)?;
                    if slot == 0 {
                        return Ok(0);
                    }
                    let enabled = bool::from_stack(s, 2)?;
                    let mut state = crate::lua_api::sim_mut(s)?;
                    let checks = &mut state.gameplay.action_bar.range_checks;
                    if enabled {
                        checks.insert(slot);
                    } else {
                        checks.remove(&slot);
                    }
                    Ok(0)
                }),
                ("RegisterActionUIButton", register_button),
                ("UnregisterActionUIButton", unregister_button),
                ("UsesActionText", |s| {
                    let yes = sim(s)?
                        .gameplay
                        .action_bar
                        .slots
                        .get(&slot(s)?)
                        .is_some_and(|a| a.text.is_some());
                    yes.into_stack(s)
                }),
                ("GetActionText", |s| {
                    let text = sim(s)?
                        .gameplay
                        .action_bar
                        .slots
                        .get(&slot(s)?)
                        .and_then(|a| a.text.clone());
                    text.into_stack(s)
                }),
                ("IsAssistedCombatAction", is_assisted),
                ("HasAssistedCombatActionButtons", has_assisted),
                ("IsItemAction", |s| {
                    predicate(s, |a| matches!(a.action, Action::Item(_)))
                }),
                ("IsEquippedAction", equipped),
                ("IsAutoRepeatAction", |s| predicate(s, |a| a.auto_repeat)),
                ("IsPressHoldReleaseSpell", |s| {
                    predicate(s, |a| a.press_hold)
                }),
                ("IsHelpfulAction", |s| predicate(s, |a| a.helpful)),
                ("IsHarmfulAction", |s| predicate(s, |a| a.harmful)),
                ("IsConsumableAction", |s| predicate(s, |a| a.consumable)),
                ("IsStackableAction", |s| predicate(s, |a| a.stackable)),
                ("IsAttackAction", |s| predicate(s, |a| a.attack)),
                ("GetActionBarPage", page),
                ("FindSpellActionButtons", spell_slots),
            ],
        )?;
    }
    if sim(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_ActionBar",
            &[
                ("GetActionAutocast", autocast),
                ("HasRangeRequirements", range_required),
                ("IsActionInRange", in_range),
            ],
        )?;
        crate::c_api::register_namespace(
            s,
            "C_AssistedCombat",
            &[
                ("GetActionSpell", |s| {
                    let id = sim(s)?.gameplay.action_bar.assisted.spell;
                    id.into_stack(s)
                }),
                ("GetNextCastSpell", |s| {
                    let id = sim(s)?.gameplay.action_bar.assisted.next;
                    id.into_stack(s)
                }),
                ("GetRotationSpells", |s| {
                    let ids = sim(s)?.gameplay.action_bar.assisted.rotation.clone();
                    json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
                }),
                ("IsAvailable", |s| {
                    let reason = sim(s)?
                        .gameplay
                        .action_bar
                        .assisted
                        .unavailable_reason
                        .clone();
                    (reason.is_none(), reason).into_stack(s)
                }),
            ],
        )?;
    }
    Ok(())
}
fn slot(s: &LuaState) -> LuaResult<u32> {
    unwrap_secret(s, stack_val(s, 1))?
        .as_number()
        .filter(|n| *n >= 0.0 && *n <= u32::MAX as f64 && n.fract() == 0.0)
        .map(|n| n as u32)
        .ok_or_else(|| lychee_lua_vm::runtime_error("expected a nonnegative action slot"))
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let raw = unwrap_secret(s, stack_val(s, 1))?;
    let slot = raw
        .as_number()
        .filter(|n| n.is_finite() && n.fract() == 0. && (0.0..=u32::MAX as f64).contains(n))
        .map(|n| n as u32);
    let action = slot.and_then(|key| {
        sim(s)
            .ok()?
            .gameplay
            .action_bar
            .slots
            .get(&key)
            .map(|slot| (slot.action.clone(), slot.sub_type.clone()))
    });
    let Some((action, sub_type)) = action else {
        return (Val::Nil, Val::Nil, Val::Nil).into_stack(s);
    };
    let (kind, id) = match action {
        Action::Spell(id) => ("spell", id),
        Action::Item(id) => ("item", id),
        Action::Macro(id) => ("macro", id),
        Action::Flyout(id) => ("flyout", id),
        Action::EquipmentSet(id) => ("equipmentset", id),
        Action::Outfit(id) => ("outfit", id),
        Action::Mount(id) => ("summonmount", id),
        Action::Pet(guid) => return ("summonpet", guid, sub_type).into_stack(s),
    };
    (kind, id, sub_type).into_stack(s)
}
fn texture(s: &mut LuaState) -> LuaResult<u32> {
    let sim = sim(s)?;
    let slot = sim.gameplay.action_bar.slots.get(&slot(s)?);
    let value = slot.and_then(|slot| {
        slot.texture.or_else(|| {
            let icon = match slot.action {
                Action::Item(id) => sim.data_provider.item_icon(id),
                Action::Spell(id) => sim.data_provider.spell_icon(id),
                _ => return None,
            };
            match icon {
                DataLookup::Found { value, .. } => Some(value),
                _ => None,
            }
        })
    });
    drop(sim);
    value.into_stack(s)
}
fn page(s: &mut LuaState) -> LuaResult<u32> {
    let n = sim(s)?.gameplay.action_bar.page;
    n.into_stack(s)
}
fn has(s: &mut LuaState) -> LuaResult<u32> {
    let yes = sim(s)?.gameplay.action_bar.slots.contains_key(&slot(s)?);
    yes.into_stack(s)
}
fn current(s: &mut LuaState) -> LuaResult<u32> {
    let yes = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .is_some_and(|a| a.current);
    yes.into_stack(s)
}
fn usable(s: &mut LuaState) -> LuaResult<u32> {
    let pair = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .map_or((false, false), |a| (a.usable, a.insufficient_power));
    pair.into_stack(s)
}
fn autocast(s: &mut LuaState) -> LuaResult<u32> {
    let pair = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .map_or((false, false), |a| {
            (a.autocast_allowed, a.autocast_allowed && a.autocast_enabled)
        });
    pair.into_stack(s)
}
fn range_required(s: &mut LuaState) -> LuaResult<u32> {
    let yes = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .is_some_and(|a| a.requires_range);
    yes.into_stack(s)
}
fn in_range(s: &mut LuaState) -> LuaResult<u32> {
    let target = Option::<String>::from_stack(s, 2)?.unwrap_or_else(|| "target".into());
    let sim = sim(s)?;
    let slot = sim.gameplay.action_bar.slots.get(&slot(s)?);
    let guid = sim
        .world
        .units
        .get(&target)
        .map(|u| u.guid.as_str())
        .or_else(|| {
            (target == "target")
                .then_some(sim.world.target_guid.as_deref())
                .flatten()
        });
    let result = slot.and_then(|a| a.range_by_guid.get(guid?).copied());
    drop(sim);
    result.into_stack(s)
}
fn spell_slots(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let gamepad = sim(s)?.profile.source_family == crate::SourceFamily::Forever
        && stack_val(s, 2) == Val::Num(2.0);
    let slots = sim(s)?
        .gameplay
        .action_bar
        .slots
        .iter()
        .filter(|(slot, _)| !gamepad || (4096..4180).contains(*slot))
        .filter_map(|(slot, entry)| {
            matches!(entry.action,Action::Spell(spell) if spell==id).then_some(*slot)
        })
        .collect::<Vec<_>>();
    if gamepad && slots.is_empty() {
        return Ok(0);
    }
    json_to_lua_value(s, serde_json::json!(slots)).into_stack(s)
}

pub struct AssistedCombat {
    pub spell: Option<u32>,
    pub next: Option<u32>,
    pub rotation: Vec<u32>,
    pub unavailable_reason: Option<String>,
}
impl Default for AssistedCombat {
    fn default() -> Self {
        Self {
            spell: None,
            next: None,
            rotation: vec![],
            unavailable_reason: Some("Not available".into()),
        }
    }
}
fn predicate(s: &mut LuaState, f: fn(&ActionSlot) -> bool) -> LuaResult<u32> {
    let yes = sim(s)?
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .is_some_and(f);
    yes.into_stack(s)
}
fn register_button(s: &mut LuaState) -> LuaResult<u32> {
    let button = crate::lua_api::methods::frame_id_from_stack(s, 1)?;
    let action = u32::from_stack(s, 2)?;
    crate::lua_api::sim_mut(s)?
        .gameplay
        .action_bar
        .buttons
        .insert(button, action);
    Ok(0)
}
fn unregister_button(s: &mut LuaState) -> LuaResult<u32> {
    let button = crate::lua_api::methods::frame_id_from_stack(s, 1)?;
    crate::lua_api::sim_mut(s)?
        .gameplay
        .action_bar
        .buttons
        .remove(&button);
    Ok(0)
}
fn is_assisted(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let bar = &state.gameplay.action_bar;
    let result = bar
        .slots
        .get(&slot(s)?)
        .is_some_and(|a| matches!(a.action,Action::Spell(id) if Some(id)==bar.assisted.spell));
    drop(state);
    result.into_stack(s)
}
fn has_assisted(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let bar = &state.gameplay.action_bar;
    let found = bar
        .slots
        .values()
        .any(|a| matches!(a.action,Action::Spell(id) if Some(id)==bar.assisted.spell));
    drop(state);
    found.into_stack(s)
}
fn equipped(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let result = state
        .gameplay
        .action_bar
        .slots
        .get(&slot(s)?)
        .is_some_and(|a| match a.action {
            Action::Item(id) => state
                .equipment
                .get("player")
                .is_some_and(|e| e.values().any(|v| *v == id)),
            _ => false,
        });
    drop(state);
    result.into_stack(s)
}
