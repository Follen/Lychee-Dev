// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_achievement_telemetry.rs, GPL-3.0-only).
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

c_ns_fns! { install, "C_AchievementTelemetry";
    "ShowAchievements" => |state| record(state, AchievementTelemetryEvent::ShowAchievements),
    "LinkAchievementInClub" => lua_call!(|state, achievement_id: i32| {
        record(state, AchievementTelemetryEvent::LinkInClub(achievement_id))
    }),
    "LinkAchievementInWhisper" => lua_call!(|state, achievement_id: i32| {
        record(
            state,
            AchievementTelemetryEvent::LinkInWhisper(achievement_id),
        )
    }),
}
