use crate::SourceFamily;
use crate::c_api::source_family;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};

#[derive(Debug, Default)]
pub struct Queue {
    pub playlist: i32,
    pub status: i32,
    pub start_time: f64,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    let family = source_family(s)?;
    if family == SourceFamily::WrathTitan {
        return Ok(());
    }
    c_ns!(s, "C_LobbyMatchmakerInfo", { "IsInQueue" => sim_get!(gameplay.lobby_queue.is_some()) })?;
    if family.is_mainline_family() {
        c_ns!(s, "C_LobbyMatchmakerInfo", {
            "GetQueueFromMainlineEnabled" => sim_get!(gameplay.mainline_queue_enabled),
            "GetCurrQueuePlaylistEntry" => sim_get!(gameplay.lobby_queue.as_ref().map_or(0, |q| q.playlist)),
            "GetCurrQueueState" => sim_get!(gameplay.lobby_queue.as_ref().map_or(0, |q| q.status)),
            "GetQueueStartTime" => sim_get!(gameplay.lobby_queue.as_ref().map_or(0.0, |q| q.start_time)),
        })?;
    }
    Ok(())
}
