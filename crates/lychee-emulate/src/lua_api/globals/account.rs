// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (real/xp_honor_rest and guild_probes, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult};
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetClassicExpansionLevel", |s| {
        let level = sim(s)?.profile.source_family.expansion_level();
        level.into_stack(s)
    })?;
    lua.register_function("ClassicExpansionAtLeast", |s| {
        let required = u32::from_stack(s, 1)?;
        let current = sim(s)?.profile.source_family.expansion_level();
        (current >= required).into_stack(s)
    })?;
    lua.register_function("ClassicExpansionAtMost", |s| {
        let limit = u32::from_stack(s, 1)?;
        let current = sim(s)?.profile.source_family.expansion_level();
        (current <= limit).into_stack(s)
    })?;
    lua.register_function("IsTrialAccount", |s| {
        let yes = sim(s)?.gameplay.account.account_type == 5;
        yes.into_stack(s)
    })?;
    lua.register_function("IsVeteranTrialAccount", |s| {
        let yes = sim(s)?.gameplay.account.account_type == 4;
        yes.into_stack(s)
    })?;
    lua.register_function("IsRestrictedAccount", |s| {
        let yes = sim(s)?.gameplay.account.restricted;
        yes.into_stack(s)
    })?;
    lua.register_function("GetRestrictedAccountData", |s| {
        let state = sim(s)?;
        let account = &state.gameplay.account;
        let limits = (account.restricted_level, account.restricted_money as f64, 0);
        drop(state);
        limits.into_stack(s)
    })?;
    lua.register_function("CanPortGraveyard", |s| {
        let yes = sim(s)?.gameplay.can_port_graveyard;
        yes.into_stack(s)
    })?;
    for name in ["IsInGuild", "CanGuildInvite"] {
        lua.register_function(name, |s| {
            let yes = sim(s)?.gameplay.guild.name.is_some();
            yes.into_stack(s)
        })?;
    }
    lua.register_function("GetGuildRosterShowOffline", |s| {
        let yes = sim(s)?.gameplay.guild.show_offline;
        yes.into_stack(s)
    })?;
    lua.register_function("SetGuildRosterShowOffline", |s| {
        sim_mut(s)?.gameplay.guild.show_offline = bool::from_stack(s, 1)?;
        Ok(0)
    })?;
    lua.register_function("GetAutoDeclineGuildInvites", |s| {
        let yes = sim(s)?.gameplay.guild.auto_decline;
        yes.into_stack(s)
    })?;
    lua.register_function("SetAutoDeclineGuildInvites", |s| {
        sim_mut(s)?.gameplay.guild.auto_decline = bool::from_stack(s, 1)?;
        Ok(0)
    })?;
    lua.register_function("CanReplaceGuildMaster", |s| {
        let yes = sim(s)?.gameplay.guild.can_replace_master;
        yes.into_stack(s)
    })
}
