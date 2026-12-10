// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_achievement_telemetry.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::sim_mut;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AchievementTelemetryEvent {
    ShowAchievements,
    LinkInClub(i32),
    LinkInWhisper(i32),
}

fn record(state: &mut LuaState, event: AchievementTelemetryEvent) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.achievement_telemetry.push(event);
    Ok(0)
}

fn show_achievements(state: &mut LuaState) -> LuaResult<u32> {
    record(state, AchievementTelemetryEvent::ShowAchievements)
}

fn link_in_club(state: &mut LuaState) -> LuaResult<u32> {
    let achievement_id = i32::from_stack(state, 1)?;
    record(state, AchievementTelemetryEvent::LinkInClub(achievement_id))
}

fn link_in_whisper(state: &mut LuaState) -> LuaResult<u32> {
    let achievement_id = i32::from_stack(state, 1)?;
    record(
        state,
        AchievementTelemetryEvent::LinkInWhisper(achievement_id),
    )
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_AchievementTelemetry",
        &[
            ("ShowAchievements", show_achievements),
            ("LinkAchievementInClub", link_in_club),
            ("LinkAchievementInWhisper", link_in_whisper),
        ],
    )
}
