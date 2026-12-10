use crate::{SourceFamily, lua_api::sim};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};

#[derive(Debug, Default)]
pub struct Queue {
    pub playlist: i32,
    pub status: i32,
    pub start_time: f64,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    let family = sim(s)?.profile.source_family;
    if family == SourceFamily::WrathTitan {
        return Ok(());
    }
    c_ns!(s, "C_LobbyMatchmakerInfo", { "IsInQueue" => sim_get!(|h| h.gameplay.lobby_queue.is_some()) })?;
    if family.is_mainline_family() {
        c_ns!(s, "C_LobbyMatchmakerInfo", {
            "GetQueueFromMainlineEnabled" => sim_get!(|h| h.gameplay.mainline_queue_enabled),
            "GetCurrQueuePlaylistEntry" => sim_get!(|h| {
                h.gameplay.lobby_queue.as_ref().map_or(0, |q| q.playlist)
            }),
            "GetCurrQueueState" => sim_get!(|h| h.gameplay.lobby_queue.as_ref().map_or(0, |q| q.status)),
            "GetQueueStartTime" => sim_get!(|h| {
                h.gameplay
                    .lobby_queue
                    .as_ref()
                    .map_or(0.0, |q| q.start_time)
            }),
        })?;
    }
    Ok(())
}
