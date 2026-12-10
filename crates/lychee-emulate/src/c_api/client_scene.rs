use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if sim(s)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            s,
            "C_ClientScene",
            &[("IsSceneTypeActive", |s| {
                let requested = Option::<u32>::from_stack(s, 1)?;
                let host = sim(s)?;
                let scenes = &host.gameplay.active_client_scenes;
                let active =
                    requested.map_or_else(|| !scenes.is_empty(), |id| scenes.contains(&id));
                drop(host);
                active.into_stack(s)
            })],
        )?;
        super::register_namespace(
            s,
            "C_CharacterServicesPublic",
            &[("ShouldSeeControlPopup", |s| {
                let show = sim(s)?.gameplay.show_service_popup;
                show.into_stack(s)
            })],
        )?;
    }
    Ok(())
}
