// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/pet_stats.rs, GPL-3.0-only).
use super::*;
#[derive(Default, Clone)]
pub struct PetStats {
    pub xp: u32,
    pub xp_max: u32,
    pub happiness: i32,
    pub loyalty_rate: f64,
    pub damage_percent: f64,
    pub loyalty_label: String,
    pub time_in_combat: f64,
    pub spell_bonus_damage: Option<f64>,
    pub melee_haste_pct: Option<f64>,
    pub combat_stats: PetCombatStats,
}
#[derive(Default, Clone, Copy)]
pub struct PetCombatStats {
    pub melee_crit: f64,
    pub spell_crit: f64,
    pub dodge: f64,
    pub melee_hit: f64,
    pub spell_hit: f64,
}
fn pet_stat<const N: usize>(
    state: &mut LuaState,
    read: impl FnOnce(&PetStats) -> [f64; N],
) -> LuaResult<u32> {
    let values = read(&borrow_state(state)?.gameplay.pet_stats);
    super::combat_stats::numbers(state, values)
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    let family = borrow_state(lua.state_mut())?.profile.source_family;
    if family == crate::SourceFamily::Forever {
        globals_table! { lua;
            GetPetCritChance => |s| pet_stat(s, |p| [p.combat_stats.melee_crit, p.combat_stats.spell_crit]),
            GetPetDodgeChance => |s| pet_stat(s, |p| [p.combat_stats.dodge]),
            GetPetHitChanceModifier => |s| pet_stat(s, |p| [p.combat_stats.melee_hit]),
            GetPetSpellHitChanceModifier => |s| pet_stat(s, |p| [p.combat_stats.spell_hit]),
        }?;
    }
    globals_table! { lua;
        GetPetMeleeHaste => |s| pet_stat(s, |p| [p.melee_haste_pct.unwrap_or(0.)]),
        GetPetExperience => sim_global_get!(|s| (s.gameplay.pet_stats.xp, s.gameplay.pet_stats.xp_max)),
    }?;
    if family != crate::SourceFamily::Mainline {
        lua.register_function(
            "GetPetHappiness",
            sim_global_get!(|s| {
                let pet = &s.gameplay.pet_stats;
                (pet.happiness, pet.damage_percent, pet.loyalty_rate)
            }),
        )?;
    }
    globals_table! { lua;
        GetPetLoyalty => sim_global_get!(|s| {
            let label = &s.gameplay.pet_stats.loyalty_label;
            (!label.is_empty()).then(|| label.clone())
        }),
        GetPetTimeInCombat => sim_global_get!(|s| s.gameplay.pet_stats.time_in_combat),
        GetPetSpellBonusDamage => |s| pet_stat(s, |p| [p.spell_bonus_damage.unwrap_or(0.)]),
    }
}
