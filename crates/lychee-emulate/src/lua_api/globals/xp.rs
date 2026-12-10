// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/real/xp_honor_rest, GPL-3.0-only).
use crate::{
    bridge::{IntoStack, stack_val},
    lua_api::{
        methods::{create_string, val_to_string},
        sim,
    },
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val, vm::state::LuaState};
#[derive(Debug, Clone)]
pub struct PlayerXpState {
    pub xp: i64,
    pub xp_max: i64,
    pub timerunning_season: Option<i32>,
    /// Rest XP banked at an inn, in raw XP. `None` = no rest XP, which
    /// matches `GetXPExhaustion()` returning nil rather than 0.
    pub exhaustion: Option<i64>,
    /// `GetRestState()` first return: 1 = Rested, 2 = Normal, etc.
    pub rest_state: i32,
    /// `GetRestState()` second return — localized state name.
    pub rest_state_name: String,
    /// `GetRestState()` third return — XP gain multiplier (1.5 while rested).
    pub rest_multiplier: f64,
    /// `IsPlayerAtEffectiveMaxLevel()`. Default false — the seeded paladin
    /// is at 70, not at the cap.
    pub is_max_level: bool,
    /// `UnitHonor("player")` — current honor within the level.
    pub honor: i32,
    /// `UnitHonorMax("player")` — honor required for the next level.
    pub honor_max: i32,
    /// `UnitTrialXP("player")` — capped XP shown while a trial-account
    /// level limit is active. Drives the `ExpBar:IsCapped` branch.
    pub trial_xp: i32,
    /// `UnitTrialBankedLevels("player")` — banked levels held for trial
    /// accounts that have not subscribed yet.
    pub trial_banked_levels: i32,
    /// `GameLimitedMode_IsBankedXPActive()` — true while the trial cap is
    /// armed (the player has stopped earning XP toward the next level).
    pub banked_xp_active: bool,
    /// `GameLimitedMode_GetLevelLimit()` — the level the trial cap
    /// enforces. Defaults to the historical level cap of 20.
    pub level_limit: i32,
}
impl Default for PlayerXpState {
    fn default() -> Self {
        Self {
            xp: 0,
            xp_max: 180_000,
            timerunning_season: None,
            exhaustion: None,
            rest_state: 1,
            rest_state_name: "Rested".to_string(),
            rest_multiplier: 1.5,
            is_max_level: false,
            honor: 0,
            honor_max: 0,
            trial_xp: 0,
            trial_banked_levels: 0,
            banked_xp_active: false,
            level_limit: 20,
        }
    }
}
fn unit_arg_is_player(state: &mut LuaState, index: i32) -> bool {
    val_to_string(state, stack_val(state, index)).as_deref() == Some("player")
}

fn get_xp_exhaustion(state: &mut LuaState) -> LuaResult<u32> {
    let exhaustion = sim(state)?.gameplay.player_xp.exhaustion;
    match exhaustion {
        Some(value) => state.push(Val::Num(value as f64)),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn get_rest_state(state: &mut LuaState) -> LuaResult<u32> {
    let (rest_state, name, multiplier) = {
        let xp = &sim(state)?.gameplay.player_xp;
        (
            xp.rest_state,
            xp.rest_state_name.clone(),
            xp.rest_multiplier,
        )
    };
    let name_val = create_string(state, &name);
    state.push(Val::Num(rest_state as f64));
    state.push(name_val);
    state.push(Val::Num(multiplier));
    Ok(3)
}

fn is_player_at_effective_max_level(state: &mut LuaState) -> LuaResult<u32> {
    let at_max = sim(state)?.gameplay.player_xp.is_max_level;
    state.push(Val::Bool(at_max));
    Ok(1)
}

fn game_limited_mode_is_banked_xp_active(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.player_xp.banked_xp_active;
    state.push(Val::Bool(active));
    Ok(1)
}

fn game_limited_mode_get_level_limit(state: &mut LuaState) -> LuaResult<u32> {
    let limit = sim(state)?.gameplay.player_xp.level_limit;
    state.push(Val::Num(limit as f64));
    Ok(1)
}

fn push_player_xp_field(
    state: &mut LuaState,
    read: impl FnOnce(&PlayerXpState) -> i64,
) -> LuaResult<u32> {
    let value = if unit_arg_is_player(state, 1) {
        read(&sim(state)?.gameplay.player_xp)
    } else {
        0
    };
    state.push(Val::Num(value as f64));
    Ok(1)
}

fn unit_honor(state: &mut LuaState) -> LuaResult<u32> {
    push_player_xp_field(state, |xp| xp.honor as i64)
}

fn unit_honor_max(state: &mut LuaState) -> LuaResult<u32> {
    push_player_xp_field(state, |xp| xp.honor_max as i64)
}

fn unit_trial_xp(state: &mut LuaState) -> LuaResult<u32> {
    push_player_xp_field(state, |xp| xp.trial_xp as i64)
}

fn unit_trial_banked_levels(state: &mut LuaState) -> LuaResult<u32> {
    push_player_xp_field(state, |xp| xp.trial_banked_levels as i64)
}
fn remaining(state: &LuaState) -> LuaResult<Option<f64>> {
    let sim = sim(state)?;
    Ok(sim
        .gameplay
        .account
        .expansion_trial_expiry
        .map(|expiry| expiry - sim.clock.seconds())
        .filter(|seconds| *seconds > 0.))
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("UnitXP", |s| push_player_xp_field(s, |xp| xp.xp))?;
    lua.register_function("UnitXPMax", |s| push_player_xp_field(s, |xp| xp.xp_max))?;
    lua.register_function("PlayerIsTimerunning", |s| {
        let active = sim(s)?.gameplay.player_xp.timerunning_season.is_some();
        active.into_stack(s)
    })?;
    lua.register_function("PlayerGetTimerunningSeasonID", |s| {
        let id = sim(s)?
            .gameplay
            .player_xp
            .timerunning_season
            .unwrap_or_default();
        id.into_stack(s)
    })?;
    lua.register_function("IsExpansionTrial", |s| {
        remaining(s)?.is_some().into_stack(s)
    })?;
    lua.register_function("GetExpansionTrialInfo", |s| {
        let time = remaining(s)?;
        (time.is_some(), time).into_stack(s)
    })?;
    lua.register_function("GetXPExhaustion", get_xp_exhaustion)?;
    lua.register_function("GetRestState", get_rest_state)?;
    if sim(lua.state_mut())?.profile.interface_version < 120100 {
        lua.register_function(
            "IsPlayerAtEffectiveMaxLevel",
            is_player_at_effective_max_level,
        )?;
    }
    lua.register_function(
        "GameLimitedMode_IsBankedXPActive",
        game_limited_mode_is_banked_xp_active,
    )?;
    lua.register_function(
        "GameLimitedMode_GetLevelLimit",
        game_limited_mode_get_level_limit,
    )?;
    lua.register_function("UnitHonor", unit_honor)?;
    lua.register_function("UnitHonorMax", unit_honor_max)?;
    lua.register_function("UnitTrialXP", unit_trial_xp)?;
    lua.register_function("UnitTrialBankedLevels", unit_trial_banked_levels)?;
    Ok(())
}
