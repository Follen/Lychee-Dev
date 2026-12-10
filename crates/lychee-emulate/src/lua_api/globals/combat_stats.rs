use super::*;
use std::collections::BTreeMap;
#[derive(Default, Clone)]
pub struct Stats {
    pub armor: [i32; 5],
    pub defense: (i32, i32),
    pub attack: [f64; 3],
    pub ranged_attack: [f64; 3],
    pub attack_speed: (f64, Option<f64>),
    pub damage: [f64; 7],
    pub ranged_damage: [f64; 6],
    pub dodge: f64,
    pub block: f64,
    pub parry: f64,
    pub shield_block: f64,
    pub crit: f64,
    pub ranged_crit: f64,
    pub hit: f64,
    pub spell_hit: f64,
    pub haste: f64,
    pub melee_haste: f64,
    pub ranged_haste: f64,
    pub spell_penetration: f64,
    pub bonus_healing: f64,
    pub spell_damage: BTreeMap<u32, f64>,
    pub mana_regen: (f64, f64),
    pub ratings: BTreeMap<u32, (i32, f64)>,
    pub spell_crit: BTreeMap<u32, f64>,
}
fn with_unit<T>(s: &LuaState, token: &str, read: impl FnOnce(&Stats) -> T) -> LuaResult<T> {
    let host = sim(s)?;
    let row = super::unit_identity::unit(&host, token)
        .and_then(|unit| host.gameplay.combat_stats.get(&unit.guid));
    Ok(match row {
        Some(stats) => read(stats),
        None => read(&Stats::default()),
    })
}

fn queried_unit<T>(s: &LuaState, read: impl FnOnce(&Stats) -> T) -> LuaResult<T> {
    let token = Option::<String>::from_stack(s, 1)?;
    with_unit(s, token.as_deref().unwrap_or("player"), read)
}

pub(super) fn numbers<const N: usize>(s: &mut LuaState, values: [f64; N]) -> LuaResult<u32> {
    let hide = {
        let h = sim(s)?;
        h.profile.caps.secret_values_12_0 && h.gameplay.secrecy.stats
    };
    for value in values {
        let n = Val::Num(value);
        let v = if hide {
            lychee_lua_vm::table_security::wrap_secret(s, n)?
        } else {
            n
        };
        s.push(v);
    }
    Ok(N as u32)
}
macro_rules! player_stat {
    ($field:ident) => {
        |s| {
            let value = with_unit(s, "player", |stats| stats.$field)?;
            numbers(s, [value])
        }
    };
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("UnitArmor", |s| {
        let a = queried_unit(s, |stats| stats.armor)?;
        numbers(s, a.map(f64::from))
    })?;
    lua.register_function("UnitDefense", |s| {
        let (a, b) = queried_unit(s, |stats| stats.defense)?;
        numbers(s, [a.into(), b.into()])
    })?;
    lua.register_function("UnitAttackPower", |s| {
        let a = queried_unit(s, |stats| stats.attack)?;
        numbers(s, a)
    })?;
    lua.register_function("UnitRangedAttackPower", |s| {
        let a = queried_unit(s, |stats| stats.ranged_attack)?;
        numbers(s, a)
    })?;
    lua.register_function("UnitDamage", |s| {
        let a = queried_unit(s, |stats| stats.damage)?;
        numbers(s, a)
    })?;
    lua.register_function("UnitRangedDamage", |s| {
        let a = queried_unit(s, |stats| stats.ranged_damage)?;
        numbers(s, a)
    })?;
    lua.register_function("UnitAttackSpeed", |s| {
        let (a, b) = queried_unit(s, |stats| stats.attack_speed)?;
        numbers(s, [a])?;
        if let Some(b) = b {
            numbers(s, [b])?
        } else {
            s.push(Val::Nil);
            1
        };
        Ok(2)
    })?;
    lua.register_function("GetSpellBonusDamage", |s| {
        let id = u32::from_stack(s, 1)?;
        let v = with_unit(s, "player", |stats| {
            stats.spell_damage.get(&id).copied().unwrap_or_default()
        })?;
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellBonusHealing", player_stat!(bonus_healing))?;
    lua.register_function("GetManaRegen", |s| {
        let (base, cast) = with_unit(s, "player", |stats| stats.mana_regen)?;
        numbers(s, [base, cast])
    })?;
    lua.register_function("GetCombatRating", |s| {
        let id = u32::from_stack(s, 1)?;
        let v = with_unit(s, "player", |stats| {
            stats.ratings.get(&id).map_or(0, |r| r.0)
        })?;
        numbers(s, [v.into()])
    })?;
    lua.register_function("GetCombatRatingBonus", |s| {
        let id = u32::from_stack(s, 1)?;
        let v = with_unit(s, "player", |stats| {
            stats.ratings.get(&id).map_or(0., |r| r.1)
        })?;
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellCritChance", |s| {
        let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(1);
        let v = with_unit(s, "player", |stats| {
            stats.spell_crit.get(&id).copied().unwrap_or_default()
        })?;
        numbers(s, [v])
    })?;
    globals_table! { lua;
        GetDodgeChance => player_stat!(dodge),
        GetBlockChance => player_stat!(block),
        GetParryChance => player_stat!(parry),
        GetShieldBlock => player_stat!(shield_block),
        GetCritChance => player_stat!(crit),
        GetRangedCritChance => player_stat!(ranged_crit),
        GetHitModifier => player_stat!(hit),
        GetSpellHitModifier => player_stat!(spell_hit),
        GetHaste => player_stat!(haste),
        GetMeleeHaste => player_stat!(melee_haste),
        GetRangedHaste => player_stat!(ranged_haste),
        GetSpellPenetration => player_stat!(spell_penetration),
    }
}
