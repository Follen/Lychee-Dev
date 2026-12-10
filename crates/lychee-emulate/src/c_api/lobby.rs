use crate::{SourceFamily, bridge::IntoStack, lua_api::sim};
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
    super::register_namespace(
        s,
        "C_LobbyMatchmakerInfo",
        &[("IsInQueue", |s| {
            let active = sim(s)?.gameplay.lobby_queue.is_some();
            active.into_stack(s)
        })],
    )?;
    if family.is_mainline_family() {
        super::register_namespace(
            s,
            "C_LobbyMatchmakerInfo",
            &[
                ("GetQueueFromMainlineEnabled", |s| {
                    let enabled = sim(s)?.gameplay.mainline_queue_enabled;
                    enabled.into_stack(s)
                }),
                ("GetCurrQueuePlaylistEntry", |s| {
                    let id = sim(s)?
                        .gameplay
                        .lobby_queue
                        .as_ref()
                        .map_or(0, |q| q.playlist);
                    id.into_stack(s)
                }),
                ("GetCurrQueueState", |s| {
                    let state = sim(s)?
                        .gameplay
                        .lobby_queue
                        .as_ref()
                        .map_or(0, |q| q.status);
                    state.into_stack(s)
                }),
                ("GetQueueStartTime", |s| {
                    let time = sim(s)?
                        .gameplay
                        .lobby_queue
                        .as_ref()
                        .map_or(0.0, |q| q.start_time);
                    time.into_stack(s)
                }),
            ],
        )?;
    }
    Ok(())
}
