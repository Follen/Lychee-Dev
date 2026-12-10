use crate::{
    bridge::IntoStack,
    lua_api::{encoding::json_to_lua_value, frame::event, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

#[derive(Default)]
pub struct Services {
    pub social_ui_disabled: bool,
    pub photo_enabled: bool,
    pub photo_authorized: bool,
    pub recruiting_enabled: bool,
    pub recruiting_supported: bool,
    pub recruit: Option<serde_json::Value>,
    pub raf_info: Option<serde_json::Value>,
    pub raf_system_info: Option<serde_json::Value>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    c_ns!(s, "C_SocialUI", {
        "IsSystemEnabled" => sim_get!(|h| !h.gameplay.social_services.social_ui_disabled
        && h.cvars
            .get(&h.world, &*h.data_provider, "socialUIEnabledClient")
            .as_deref()
            .is_some_and(crate::cvars::CVarStorage::bool_value)),
    })?;
    c_ns!(s, "C_PhotoSharing", {
        "IsAuthorized" => sim_get!(|h| h.gameplay.social_services.photo_authorized),
        "IsEnabled" => sim_get!(|h| h.gameplay.social_services.photo_enabled),
        "GetStatus" => sim_get!(|h| {
            let g = &h.gameplay.social_services;
            if !g.photo_enabled { 0 } else if g.photo_authorized { 2 } else { 1 }
        }),
        "ClearAuthorization" => |s| {
            if std::mem::take(&mut sim_mut(s)?.gameplay.social_services.photo_authorized) {
                event(
                    s,
                    "PHOTO_SHARING_AUTHORIZATION_UPDATED",
                    &[Val::Bool(false)],
                )?;
            }
            Ok(0)
        },
    })?;
    c_ns!(s, "C_RecruitAFriend", {
        "IsSystemEnabled" => sim_get!(|h| h.gameplay.social_services.recruiting_enabled),
        "IsSystemSupported" => sim_get!(|h| h.gameplay.social_services.recruiting_supported),
        "IsRecruitingEnabled" => sim_get!(|h| h.gameplay.social_services.recruiting_enabled),
        "GetRecruitInfo" => |s| {
            let recruit = sim(s)?.gameplay.social_services.recruit.clone();
            let present = recruit.is_some();
            let row = json_to_lua_value(s, recruit.unwrap_or_default());
            (present, row).into_stack(s)
        },
        "GetRAFInfo" => |s| {
            let info = sim(s)?
                .gameplay
                .social_services
                .raf_info
                .clone()
                .unwrap_or_default();
            json_to_lua_value(s, info).into_stack(s)
        },
        "GetRAFSystemInfo" => |s| {
            let info = sim(s)?
                .gameplay
                .social_services
                .raf_system_info
                .clone()
                .unwrap_or_default();
            json_to_lua_value(s, info).into_stack(s)
        },
    })
}
