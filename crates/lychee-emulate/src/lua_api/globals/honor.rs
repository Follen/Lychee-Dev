// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/pvp_probes.rs, lua_api/state_types/pvp.rs, GPL-3.0-only).
use super::*;
#[derive(Debug, Default, Clone)]
pub struct PvpHonorState {
    pub levels: std::collections::BTreeMap<String, u32>,
    pub rewards: std::collections::BTreeMap<u32, HonorReward>,
    pub last_gain: i32,
    pub player_rank: i32,
    /// `HonorSystemEnabled()` — MoP Classic keeps the old HonorFrame gate but
    /// returns false for the disabled legacy honor surface.
    pub classic_honor_system_enabled: bool,
    /// `GetPVPYesterdayStats()` — honorable and dishonorable kills.
    pub yesterday_honorable_kills: i32,
    pub yesterday_dishonorable_kills: i32,
    /// Vanilla third return; supplied contribution snapshot, zero when absent.
    pub yesterday_contribution: i32,
    /// `GetPVPThisWeekStats()` — honorable kills and contribution.
    pub this_week_honorable_kills: i32,
    pub this_week_contribution: i32,
    /// `GetPVPLastWeekStats()` — honorable kills, dishonorable kills,
    /// contribution, and rank.
    pub last_week_honorable_kills: i32,
    pub last_week_dishonorable_kills: i32,
    pub last_week_contribution: i32,
    pub last_week_rank: i32,
    /// `GetPVPSessionStats()` — honorable and dishonorable kills.
    pub session_honorable_kills: i32,
    pub session_dishonorable_kills: i32,
    /// `GetPVPLifetimeStats()` — honorable kills, dishonorable kills, and
    /// highest rank.
    pub lifetime_honorable_kills: i32,
    pub lifetime_dishonorable_kills: i32,
    pub lifetime_highest_rank: i32,
    /// `GetPVPRankProgress()` — fractional progress toward the next rank.
    pub rank_progress: f64,
}
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct HonorReward {
    #[serde(rename = "honorLevelName")]
    pub name: String,
    #[serde(rename = "badgeFileDataID")]
    pub badge: u32,
    #[serde(rename = "achievementRewardedID")]
    pub achievement: u32,
}
fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    }
}

fn honor_system_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .honor
        .classic_honor_system_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn get_pvp_last_honor_gain(state: &mut LuaState) -> LuaResult<u32> {
    let honor = borrow_state(state)?.gameplay.honor.last_gain;
    state.push(Val::Num(honor as f64));
    Ok(1)
}

fn get_pvp_yesterday_stats(state: &mut LuaState) -> LuaResult<u32> {
    let (kills, dishonorable, contribution) = {
        let sim = borrow_state(state)?;
        let honor = &sim.gameplay.honor;
        (
            honor.yesterday_honorable_kills,
            honor.yesterday_dishonorable_kills,
            honor.yesterday_contribution,
        )
    };
    state.push(Val::Num(kills as f64));
    state.push(Val::Num(dishonorable as f64));

    if matches!(
        borrow_state(state)?.profile.source_family,
        crate::SourceFamily::ClassicEra | crate::SourceFamily::Anniversary
    ) {
        state.push(Val::Num(contribution as f64));
        return Ok(3);
    }
    Ok(2)
}

fn get_pvp_this_week_stats(state: &mut LuaState) -> LuaResult<u32> {
    push_pvp_pair(state, |xp| {
        (xp.this_week_honorable_kills, xp.this_week_contribution)
    })
}

fn get_pvp_last_week_stats(state: &mut LuaState) -> LuaResult<u32> {
    let (honorable_kills, dishonorable_kills, contribution, rank) = {
        let state_ref = borrow_state(state)?;
        let xp = &state_ref.gameplay.honor;
        (
            xp.last_week_honorable_kills,
            xp.last_week_dishonorable_kills,
            xp.last_week_contribution,
            xp.last_week_rank,
        )
    };
    state.push(Val::Num(honorable_kills as f64));
    state.push(Val::Num(dishonorable_kills as f64));
    state.push(Val::Num(contribution as f64));
    state.push(Val::Num(rank as f64));
    Ok(4)
}

fn get_pvp_session_stats(state: &mut LuaState) -> LuaResult<u32> {
    push_pvp_pair(state, |xp| {
        (xp.session_honorable_kills, xp.session_dishonorable_kills)
    })
}

fn get_pvp_lifetime_stats(state: &mut LuaState) -> LuaResult<u32> {
    let (honorable_kills, dishonorable_kills, highest_rank) = {
        let state_ref = borrow_state(state)?;
        let xp = &state_ref.gameplay.honor;
        (
            xp.lifetime_honorable_kills,
            xp.lifetime_dishonorable_kills,
            xp.lifetime_highest_rank,
        )
    };
    state.push(Val::Num(honorable_kills as f64));
    state.push(Val::Num(dishonorable_kills as f64));
    state.push(Val::Num(highest_rank as f64));
    Ok(3)
}

fn get_pvp_rank_info(state: &mut LuaState) -> LuaResult<u32> {
    let rank = stack_i32(state, 1).unwrap_or(0);
    let rank_name = if rank > 0 { "Rank" } else { "None" };
    let rank_name = create_string(state, rank_name);
    state.push(rank_name);
    state.push(Val::Num(rank.max(0) as f64));
    Ok(2)
}

fn unit_pvp_rank(state: &mut LuaState) -> LuaResult<u32> {
    let rank = if stack_arg_is_player(state, 1) {
        borrow_state(state)?.gameplay.honor.player_rank
    } else {
        0
    };
    state.push(Val::Num(rank as f64));
    Ok(1)
}

fn get_pvp_rank_progress(state: &mut LuaState) -> LuaResult<u32> {
    let progress = borrow_state(state)?.gameplay.honor.rank_progress;
    state.push(Val::Num(progress));
    Ok(1)
}

fn stack_arg_is_player(state: &LuaState, index: i32) -> bool {
    val_to_string(state, stack_val(state, index)).as_deref() == Some("player")
}

fn push_pvp_pair(
    state: &mut LuaState,
    read: impl FnOnce(&PvpHonorState) -> (i32, i32),
) -> LuaResult<u32> {
    let (first, second) = read(&borrow_state(state)?.gameplay.honor);
    state.push(Val::Num(first as f64));
    state.push(Val::Num(second as f64));
    Ok(2)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("UnitHonorLevel", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let level = super::unit_identity::unit(&h, &token).map_or(0, |u| {
            h.gameplay
                .honor
                .levels
                .get(&u.guid)
                .copied()
                .unwrap_or_default()
        });
        drop(h);
        level.into_stack(s)
    })?;
    for (name, f) in [
        ("HonorSystemEnabled", honor_system_enabled as RustFn),
        ("GetPVPYesterdayStats", get_pvp_yesterday_stats),
        ("GetPVPThisWeekStats", get_pvp_this_week_stats),
        ("GetPVPLastWeekStats", get_pvp_last_week_stats),
        ("GetPVPSessionStats", get_pvp_session_stats),
        ("GetPVPLifetimeStats", get_pvp_lifetime_stats),
        ("GetPVPRankInfo", get_pvp_rank_info),
        ("UnitPVPRank", unit_pvp_rank),
        ("GetPVPRankProgress", get_pvp_rank_progress),
        ("GetPVPLastHonorGain", get_pvp_last_honor_gain),
    ] {
        lua.register_function(name, f)?;
    }
    Ok(())
}
