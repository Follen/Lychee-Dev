use super::*;
use std::collections::BTreeMap;

#[derive(Clone)]
pub struct Status {
    pub incoming_resurrection: bool,
    pub tap_denied: bool,
    pub target_vehicle: bool,
    pub display_as_player: bool,
    pub show_name: bool,
    pub phase_reason: Option<u32>,
    pub widget_set: Option<u32>,
    pub distance_squared: Option<f64>,
    pub connected: bool,
    pub visible: bool,
    pub in_combat: bool,
    pub feigning: bool,
    pub afk: bool,
    pub dnd: bool,
    pub pvp: bool,
    pub ffa: bool,
    pub game_object: bool,
    pub interactable: bool,
    pub loot_interaction: bool,
    pub in_interact_range: bool,
    pub mercenary: bool,
    pub vehicle_hides_pet: bool,
    pub vehicle_skin: Option<String>,
    pub classification: String,
    pub absorbs: u32,
    pub max_health_modifier_percent: f64,
    pub heal_absorbs: u32,
    pub incoming_heals: BTreeMap<String, u32>,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            incoming_resurrection: false,
            tap_denied: false,
            target_vehicle: false,
            display_as_player: false,
            show_name: true,
            phase_reason: None,
            widget_set: None,
            distance_squared: None,
            connected: true,
            visible: true,
            in_combat: false,
            feigning: false,
            afk: false,
            dnd: false,
            pvp: false,
            ffa: false,
            game_object: false,
            interactable: false,
            loot_interaction: false,
            in_interact_range: false,
            mercenary: false,
            vehicle_hides_pet: false,
            vehicle_skin: None,
            classification: "normal".into(),
            absorbs: 0,
            max_health_modifier_percent: 0.,
            heal_absorbs: 0,
            incoming_heals: Default::default(),
        }
    }
}
#[derive(Default, Clone, Copy)]
pub struct Threat {
    pub lead_status: Option<u8>,
    pub tanking: bool,
    pub status: u8,
    pub scaled: f64,
    pub raw: f64,
    pub amount: f64,
    pub lead: f64,
}
fn unit_status<T>(s: &LuaState, read: impl FnOnce(&Status) -> T) -> LuaResult<Option<T>> {
    let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
    let host = sim(s)?;
    Ok(if let Some(row) = host.gameplay.unit_status.get(&token) {
        Some(read(row))
    } else {
        super::unit_identity::unit(&host, &token).map(|_| read(&Status::default()))
    })
}

macro_rules! unit_flag {
    ($field:ident) => {
        |s| {
            unit_status(s, |unit| unit.$field)?
                .unwrap_or(false)
                .into_stack(s)
        }
    };
}
fn stat(s: &mut LuaState, value: f64) -> LuaResult<u32> {
    let secret = {
        let host = sim(s)?;
        host.profile.caps.secret_values_12_0 && host.gameplay.secrecy.stats
    };
    let value = if secret {
        lychee_lua_vm::table_security::wrap_secret(s, Val::Num(value))?
    } else {
        Val::Num(value)
    };
    value.into_stack(s)
}
fn threat(s: &LuaState) -> LuaResult<Option<Threat>> {
    let key = (
        Option::<String>::from_stack(s, 1)?.unwrap_or_default(),
        Option::<String>::from_stack(s, 2)?.unwrap_or_default(),
    );
    let host = sim(s)?;
    Ok(host.gameplay.unit_threat.get(&key).copied())
}
#[derive(Clone, Copy)]
enum Resource {
    Health,
    Power,
}

fn unit_resource(s: &mut LuaState, kind: Resource, percent: bool) -> LuaResult<u32> {
    let token = String::from_stack(s, 1)?;
    let host = sim(s)?;
    let unit = super::unit_identity::unit(&host, &token);
    let (current, maximum) = match (kind, unit) {
        (Resource::Health, Some(unit)) => {
            let predicted = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            let heals = if predicted {
                host.gameplay.unit_status.get(&token).map_or(0, |s| {
                    s.incoming_heals.values().map(|n| i64::from(*n)).sum()
                })
            } else {
                0
            };
            (
                unit.health.saturating_add(heals).min(unit.max_health),
                unit.max_health,
            )
        }
        (Resource::Power, Some(unit))
            if Option::<i32>::from_stack(s, 2)?
                .is_none_or(|power| power == i32::from(unit.power_type)) =>
        {
            (unit.power, unit.max_power)
        }
        _ => (0, 0),
    };
    let secret = host.profile.caps.secret_values_12_0 && host.gameplay.secrecy.stats;
    drop(host);
    if !percent {
        return stat(s, (maximum - current) as f64);
    }
    let ratio = if maximum > 0 {
        current as f64 / maximum as f64
    } else {
        0.0
    };
    let curve = stack_val(
        s,
        match kind {
            Resource::Health => 3,
            Resource::Power => 4,
        },
    );
    let result = if matches!(curve, Val::Nil) {
        Val::Num(100. * ratio)
    } else {
        crate::c_api::curve::sample_observation(s, curve, ratio)?
    };
    let result = if secret {
        lychee_lua_vm::table_security::wrap_secret(s, result)?
    } else {
        result
    };
    result.into_stack(s)
}

fn chat_status(s: &mut LuaState, flag: fn(&Status) -> bool) -> LuaResult<u32> {
    let value = Val::Bool(unit_status(s, flag)?.unwrap_or(false));
    let secret = {
        let host = sim(s)?;
        host.profile.caps.secret_values_12_0 && host.gameplay.voice.messaging_lockdown
    };
    let value = if secret {
        lychee_lua_vm::table_security::wrap_secret(s, value)?
    } else {
        value
    };
    value.into_stack(s)
}

pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    globals_table! { lua;
        UnitIsAFK => |s| chat_status(s, |u| u.afk),
        UnitIsDND => |s| chat_status(s, |u| u.dnd),
        UnitHealthPercent => |s| unit_resource(s, Resource::Health, true),
        UnitHealthMissing => |s| unit_resource(s, Resource::Health, false),
        UnitPowerPercent => |s| unit_resource(s, Resource::Power, true),
        UnitPowerMissing => |s| unit_resource(s, Resource::Power, false),
    }?;
    lua.register_function("GetThreatStatusColor", |s| {
        // The four threat levels use the upstream simulator's HUD palette.
        const COLORS: [(f64, f64, f64); 4] = [
            (0.69, 0.69, 0.69),
            (1.0, 1.0, 0.47),
            (1.0, 0.6, 0.0),
            (1.0, 0.0, 0.0),
        ];
        match lychee_lua_vm::table_security::unwrap_secret(s, stack_val(s, 1))? {
            Val::Num(n) if (0.0..=3.0).contains(&n) && n.fract() == 0.0 => {
                COLORS[n as usize].into_stack(s)
            }
            _ => Val::Nil.into_stack(s),
        }
    })?;
    lua.register_function("CanBeRaidTarget", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let v = super::unit_identity::unit(&h, &token).is_some();
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function("GetUnitMaxHealthModifier", |s| {
        let token = String::from_stack(s, 1)?;
        let h = sim(s)?;
        let v = h
            .world
            .units
            .get(&token)
            .and_then(|u| h.gameplay.health_modifiers.get(&u.guid))
            .copied()
            .unwrap_or(1.);
        drop(h);
        v.into_stack(s)
    })?;
    lua.register_function("UnitStat", |s| {
        let token = String::from_stack(s, 1)?;
        let stat = u32::from_stack(s, 2)?;
        let h = sim(s)?;
        let row = h
            .world
            .units
            .get(&token)
            .and_then(|u| h.gameplay.unit_stats.get(&(u.guid.clone(), stat)))
            .copied()
            .unwrap_or_default();
        drop(h);
        super::combat_stats::numbers(s, [row.0, row.1, row.2, row.3].map(f64::from))
    })?;
    lua.register_function("GetAttackPowerForStat", |s| {
        let stat = u32::from_stack(s, 1)?;
        let amount = f64::from_stack(s, 2)?;
        let coeff = sim(s)?
            .gameplay
            .stat_attack_power
            .get(&stat)
            .copied()
            .unwrap_or_default();
        (amount * coeff).into_stack(s)
    })?;
    globals_table! { lua;
        GetCritChanceFromAgility => sim_global_get!(|host| host.gameplay.agility_crit),
        GetSpellCritChanceFromIntellect => sim_global_get!(|host| host.gameplay.intellect_crit),
        GetUnitHealthRegenRateFromSpirit => sim_global_get!(|host| host.gameplay.spirit_health_regen),
        GetUnitManaRegenRateFromSpirit => sim_global_get!(|host| host.gameplay.spirit_mana_regen),
    }?;
    lua.register_function("UnitResistance", |s| {
        let token = String::from_stack(s, 1)?;
        let school = u32::from_stack(s, 2)?;
        let h = sim(s)?;
        let r = h
            .world
            .units
            .get(&token)
            .and_then(|unit| h.gameplay.resistances.get(&(unit.guid.clone(), school)))
            .copied()
            .unwrap_or_default();
        drop(h);
        super::combat_stats::numbers(s, [r.0, r.1, r.2, r.3].map(f64::from))
    })?;
    lua.register_function("UnitPosition", |s| {
        let token = String::from_stack(s, 1)?;
        let h = sim(s)?;
        let r = h
            .world
            .units
            .get(&token)
            .and_then(|unit| h.gameplay.positions.get(&unit.guid))
            .copied();
        drop(h);
        match r {
            Some(t) => t.into_stack(s),
            None => Ok(0),
        }
    })?;
    globals_table! { lua;
        UnitHasIncomingResurrection => unit_flag!(incoming_resurrection),
        UnitIsTapDenied => unit_flag!(tap_denied),
        UnitTargetsVehicleInRaidUI => unit_flag!(target_vehicle),
        UnitTreatAsPlayerForDisplay => unit_flag!(display_as_player),
        UnitShouldDisplayName => unit_flag!(show_name),
        UnitPhaseReason => |s| unit_status(s, |u| u.phase_reason)?.flatten().into_stack(s),
        UnitWidgetSet => |s| unit_status(s, |u| u.widget_set)?.flatten().into_stack(s),
    }?;
    lua.register_function("UnitDistanceSquared", |s| {
        let distance = unit_status(s, |u| u.distance_squared)?.flatten();
        (distance, distance.is_some()).into_stack(s)
    })?;
    lua.register_function("GetReadyCheckTimeLeft", |s| {
        let h = sim(s)?;
        let n = h
            .gameplay
            .group
            .ready_expires
            .map_or(0., |v| (v - h.clock.seconds()).max(0.).floor());
        drop(h);
        n.into_stack(s)
    })?;
    lua.register_function("UnitThreatLeadSituation", |s| {
        let n = threat(s)?.and_then(|t| t.lead_status).map(u32::from);
        n.into_stack(s)
    })?;
    lua.register_function("UnitEffectiveLevel", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let level = super::unit_identity::unit(&h, &token).map(|u| {
            h.gameplay
                .effective_levels
                .get(&u.guid)
                .copied()
                .unwrap_or(u.level)
        });
        drop(h);
        level.into_stack(s)
    })?;
    globals_table! { lua;
        UnitIsGameObject => unit_flag!(game_object),
        UnitIsMercenary => unit_flag!(mercenary),
    }?;
    let family = sim(lua.state_mut())?.profile.source_family;
    if family.is_mainline_family() {
        lua.register_function("UnitIsInteractable", |s| {
            unit_status(s, |u| u.interactable)?
                .unwrap_or(false)
                .into_stack(s)
        })?;
    }
    if family == crate::SourceFamily::Forever {
        globals_table! { lua;
            UnitHasLootInteraction => unit_flag!(loot_interaction),
            UnitIsInInteractRange => unit_flag!(in_interact_range),
        }?;
    }
    lua.register_function("UnitAffectingCombat", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let v = unit_status(s, |u| u.in_combat)?.unwrap_or(false)
            || (token == "player" && sim(s)?.world.in_combat);
        v.into_stack(s)
    })?;
    globals_table! { lua;
        UnitIsConnected => unit_flag!(connected),
        UnitIsVisible => unit_flag!(visible),
        UnitIsFeignDeath => unit_flag!(feigning),
        UnitIsPVP => unit_flag!(pvp),
        UnitIsPVPFreeForAll => unit_flag!(ffa),
        UnitInVehicleHidesPetFrame => unit_flag!(vehicle_hides_pet),
        UnitClassification => |s| unit_status(s, |u| u.classification.clone())?.into_stack(s),
        UnitVehicleSkinType => |s| unit_status(s, |u| u.vehicle_skin.clone())?.flatten().into_stack(s),
    }?;
    lua.register_function("GetUnitTotalModifiedMaxHealthPercent", |s| {
        let value = unit_status(s, |u| u.max_health_modifier_percent)?.unwrap_or(0.);
        stat(s, value)
    })?;
    lua.register_function("UnitGetTotalAbsorbs", |s| {
        let amount = unit_status(s, |u| u.absorbs)?.unwrap_or(0);
        stat(s, amount.into())
    })?;
    lua.register_function("UnitGetTotalHealAbsorbs", |s| {
        let amount = unit_status(s, |u| u.heal_absorbs)?.unwrap_or(0);
        stat(s, amount.into())
    })?;
    lua.register_function("UnitGetIncomingHeals", |s| {
        let caster = Option::<String>::from_stack(s, 2)?;
        let amount = unit_status(s, |u| match caster {
            Some(caster) => u.incoming_heals.get(&caster).copied().unwrap_or_default() as u64,
            None => u.incoming_heals.values().map(|n| *n as u64).sum(),
        })?
        .unwrap_or(0u64);
        stat(s, amount as f64)
    })?;
    lua.register_function("IsThreatWarningEnabled", |s| {
        let h = sim(s)?;
        let mode = h
            .cvars
            .get(&h.world, &*h.data_provider, "threatWarning")
            .and_then(|v| v.parse::<i32>().ok());
        let inside = h.gameplay.instance.is_some();
        let active = match mode {
            Some(1) => inside,
            Some(2) => inside || !h.gameplay.group.roles.is_empty(),
            Some(3) => true,
            _ => false,
        };
        drop(h);
        active.into_stack(s)
    })?;
    lua.register_function("UnitThreatSituation", |s| {
        let status = threat(s)?.map(|t| u32::from(t.status));
        status.into_stack(s)
    })?;
    lua.register_function("UnitThreatPercentageOfLead", |s| {
        let lead = threat(s)?.map(|t| t.lead);
        lead.into_stack(s)
    })?;
    lua.register_function("UnitDetailedThreatSituation", |s| {
        let t = threat(s)?;
        if t.is_none() && sim(s)?.profile.source_family.is_mainline_family() {
            return Ok(0);
        }
        let t = t.unwrap_or_default();
        t.tanking.into_stack(s)?;
        for n in [t.status.into(), t.scaled, t.raw, t.amount] {
            s.push(Val::Num(n));
        }
        Ok(5)
    })?;
    lua.register_function("NotifyInspect", |_| Ok(0))?;
    lua.register_function("ClearInspectPlayer", |_| Ok(0))?;
    lua.register_function("CanInspect", |s| false.into_stack(s))?;
    lua.register_function("GetFramerate", |s| 60.0_f64.into_stack(s))?;
    lua.register_function("GetNetStats", |s| {
        for n in [0.0_f64, 0.0, 15.0, 18.0] {
            s.push(Val::Num(n));
        }
        Ok(4)
    })
}
