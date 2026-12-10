// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/global_observations.rs, GPL-3.0-only).
use super::*;
#[derive(Default)]
pub struct PlayerObservations {
    pub current_arena_season: u32,
    pub lfd_role_restrictions: std::collections::BTreeMap<u32, [bool; 3]>,
    pub platform_handheld: bool,
    pub player_difficulty_change: Option<(bool, bool)>,
    pub pvp_gear_stat_rules: bool,
    pub show_islands_weekly_poi: bool,
    pub talent_master_in_range: bool,
}

fn player_difficulty_change(state: &mut LuaState) -> LuaResult<u32> {
    let permission = borrow_state(state)?
        .gameplay
        .player_observations
        .player_difficulty_change;
    let Some((allowed, not_on_cooldown)) = permission else {
        return Ok(0);
    };
    state.push(Val::Bool(allowed));
    state.push(Val::Bool(not_on_cooldown));
    Ok(2)
}

fn lfd_role_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let dungeon_id = u32::from_stack(state, 1)?;
    let locks = borrow_state(state)?
        .gameplay
        .player_observations
        .lfd_role_restrictions
        .get(&dungeon_id)
        .copied()
        .unwrap_or_default();
    for locked in locks {
        state.push(Val::Bool(locked));
    }
    Ok(3)
}

pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    globals_table! { lua;
        GetCurrentArenaSeason => sim_global_get!(|s| s.gameplay.player_observations.current_arena_season),
        CheckTalentMasterDist => sim_global_get!(|s| s.gameplay.player_observations.talent_master_in_range),
        GetPVPGearStatRules => sim_global_get!(|s| s.gameplay.player_observations.pvp_gear_stat_rules),
        ShouldShowIslandsWeeklyPOI => sim_global_get!(|s| s.gameplay.player_observations.show_islands_weekly_poi),
        CanChangePlayerDifficulty => player_difficulty_change,
        GetLFDRoleRestrictions => lfd_role_restrictions,
        PlatformIsHandheld => sim_global_get!(|host| host.gameplay.player_observations.platform_handheld),
    }?;
    Ok(())
}
