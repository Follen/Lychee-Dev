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
fn unit(s: &LuaState, token: &str) -> LuaResult<Stats> {
    let h = sim(s)?;
    Ok(super::unit_identity::unit(&h, token)
        .and_then(|u| h.gameplay.combat_stats.get(&u.guid))
        .cloned()
        .unwrap_or_default())
}
fn queried_unit(s: &LuaState) -> LuaResult<Stats> {
    unit(
        s,
        &Option::<String>::from_stack(s, 1)?.unwrap_or_else(|| "player".into()),
    )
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
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("UnitArmor", |s| {
        let a = queried_unit(s)?.armor;
        numbers(s, a.map(f64::from))
    })?;
    lua.register_function("UnitDefense", |s| {
        let (a, b) = queried_unit(s)?.defense;
        numbers(s, [a.into(), b.into()])
    })?;
    lua.register_function("UnitAttackPower", |s| {
        let a = queried_unit(s)?.attack;
        numbers(s, a)
    })?;
    lua.register_function("UnitRangedAttackPower", |s| {
        let a = queried_unit(s)?.ranged_attack;
        numbers(s, a)
    })?;
    lua.register_function("UnitDamage", |s| {
        let a = queried_unit(s)?.damage;
        numbers(s, a)
    })?;
    lua.register_function("UnitRangedDamage", |s| {
        let a = queried_unit(s)?.ranged_damage;
        numbers(s, a)
    })?;
    lua.register_function("UnitAttackSpeed", |s| {
        let (a, b) = queried_unit(s)?.attack_speed;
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
        let v = unit(s, "player")?
            .spell_damage
            .get(&id)
            .copied()
            .unwrap_or_default();
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellBonusHealing", |s| {
        let v = unit(s, "player")?.bonus_healing;
        numbers(s, [v])
    })?;
    lua.register_function("GetManaRegen", |s| {
        let (base, cast) = unit(s, "player")?.mana_regen;
        numbers(s, [base, cast])
    })?;
    lua.register_function("GetCombatRating", |s| {
        let id = u32::from_stack(s, 1)?;
        let v = unit(s, "player")?.ratings.get(&id).map_or(0, |r| r.0);
        numbers(s, [v.into()])
    })?;
    lua.register_function("GetCombatRatingBonus", |s| {
        let id = u32::from_stack(s, 1)?;
        let v = unit(s, "player")?.ratings.get(&id).map_or(0., |r| r.1);
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellCritChance", |s| {
        let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(1);
        let v = unit(s, "player")?
            .spell_crit
            .get(&id)
            .copied()
            .unwrap_or_default();
        numbers(s, [v])
    })?;
    lua.register_function("GetDodgeChance", |s| {
        let v = unit(s, "player")?.dodge;
        numbers(s, [v])
    })?;
    lua.register_function("GetBlockChance", |s| {
        let v = unit(s, "player")?.block;
        numbers(s, [v])
    })?;
    lua.register_function("GetParryChance", |s| {
        let v = unit(s, "player")?.parry;
        numbers(s, [v])
    })?;
    lua.register_function("GetShieldBlock", |s| {
        let v = unit(s, "player")?.shield_block;
        numbers(s, [v])
    })?;
    lua.register_function("GetCritChance", |s| {
        let v = unit(s, "player")?.crit;
        numbers(s, [v])
    })?;
    lua.register_function("GetRangedCritChance", |s| {
        let v = unit(s, "player")?.ranged_crit;
        numbers(s, [v])
    })?;
    lua.register_function("GetHitModifier", |s| {
        let v = unit(s, "player")?.hit;
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellHitModifier", |s| {
        let v = unit(s, "player")?.spell_hit;
        numbers(s, [v])
    })?;
    lua.register_function("GetHaste", |s| {
        let v = unit(s, "player")?.haste;
        numbers(s, [v])
    })?;
    lua.register_function("GetMeleeHaste", |s| {
        let v = unit(s, "player")?.melee_haste;
        numbers(s, [v])
    })?;
    lua.register_function("GetRangedHaste", |s| {
        let v = unit(s, "player")?.ranged_haste;
        numbers(s, [v])
    })?;
    lua.register_function("GetSpellPenetration", |s| {
        let v = unit(s, "player")?.spell_penetration;
        numbers(s, [v])
    })?;
    Ok(())
}
