// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/real/client_info, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{methods::table_get_num, sim},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val, vm::state::LuaState};
const CAPS: &[(u32, i32)] = &[
    (0, 60),
    (1, 70),
    (2, 80),
    (3, 85),
    (4, 90),
    (10, 80),
    (11, 90),
];
fn cap(state: &mut LuaState, expansion: u32) -> LuaResult<i32> {
    if let Val::Table(table) = state.get_global_val("MAX_PLAYER_LEVEL_TABLE")
        && let Val::Num(level) = table_get_num(state, table, expansion.into())
    {
        return Ok(level as i32);
    }
    let current = sim(state)?.profile.source_family.expansion_level();
    Ok(CAPS
        .iter()
        .find(|(id, _)| *id == expansion && expansion <= current)
        .or_else(|| CAPS.iter().find(|(id, _)| *id == current))
        .map_or(60, |x| x.1))
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetExpansionDisplayInfo", |s| {
        let level = u32::from_stack(s, 1)?;
        let release = Option::<u32>::from_stack(s, 2)?;
        let h = sim(s)?;
        let rows = &h.gameplay.expansion_displays;
        let row = rows
            .get(&(level, release))
            .or_else(|| rows.get(&(level, None)))
            .cloned();
        drop(h);
        row.map_or(Val::Nil, |v| super::json_to_lua_value(s, v))
            .into_stack(s)
    })?;
    lua.register_function("GetBuildOption", |s| {
        let name = String::from_stack(s, 1)?;
        let h = sim(s)?;
        let value = h.gameplay.build_options.get(&name).copied().or_else(|| {
            (name == "RestrictedAuraAPI"
                && h.profile.source_family == crate::SourceFamily::Mainline
                && h.profile.caps.aura_containers)
                .then_some(true)
        });
        drop(h);
        value.into_stack(s)
    })?;
    lua.register_function("GetExpansionForLevel", |s| {
        let level = i32::from_stack(s, 1)?;
        let current = sim(s)?.profile.source_family.expansion_level();
        let result = CAPS
            .iter()
            .filter(|(e, c)| *e <= current && level > 0 && level <= *c)
            .min_by_key(|(e, c)| (*c, std::cmp::Reverse(*e)))
            .map(|(e, _)| *e);
        result.into_stack(s)
    })?;
    lua.register_function("GetMaxLevelForExpansionLevel", |s| {
        let expansion = u32::from_stack(s, 1)?;
        cap(s, expansion)?.into_stack(s)
    })?;
    for name in [
        "GetMaxLevelForPlayerExpansion",
        "GetMaxLevelForLatestExpansion",
    ] {
        lua.register_function(name, |s| {
            let expansion = sim(s)?.profile.source_family.expansion_level();
            cap(s, expansion)?.into_stack(s)
        })?;
    }
    lua.register_function("GetMaxPlayerLevel", |s| {
        let expansion = sim(s)?.profile.source_family.expansion_level();
        let max = s
            .get_global_val("MAX_PLAYER_LEVEL")
            .as_number()
            .unwrap_or(cap(s, expansion)? as f64);
        max.into_stack(s)
    })?;
    lua.register_function("CanUpgradeToCurrentExpansion", |s| {
        let st = sim(s)?;
        let current = st.profile.source_family.expansion_level();
        let can = st
            .gameplay
            .account
            .expansion_level
            .is_some_and(|level| level < current);
        drop(st);
        can.into_stack(s)
    })
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (real/xp_honor_rest and guild_probes, GPL-3.0-only).
pub(super) fn install_account(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function(
        "GetClassicExpansionLevel",
        sim_global_get!(|host| host.profile.source_family.expansion_level()),
    )?;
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
    globals_table! { lua;
        IsTrialAccount => sim_global_get!(|host| host.gameplay.account.account_type == 5),
        IsVeteranTrialAccount => sim_global_get!(|host| host.gameplay.account.account_type == 4),
        IsRestrictedAccount => sim_global_get!(|host| host.gameplay.account.restricted),
    }?;
    lua.register_function("GetRestrictedAccountData", |s| {
        let state = sim(s)?;
        let account = &state.gameplay.account;
        let limits = (account.restricted_level, account.restricted_money as f64, 0);
        drop(state);
        limits.into_stack(s)
    })?;
    lua.register_function(
        "CanPortGraveyard",
        sim_global_get!(|host| host.gameplay.can_port_graveyard),
    )?;
    for name in ["IsInGuild", "CanGuildInvite"] {
        lua.register_function(
            name,
            sim_global_get!(|host| host.gameplay.guild.name.is_some()),
        )?;
    }
    globals_table! { lua;
        GetGuildRosterShowOffline => sim_global_get!(|host| host.gameplay.guild.show_offline),
        SetGuildRosterShowOffline => sim_global_set!(gameplay.guild.show_offline, bool),
        GetAutoDeclineGuildInvites => sim_global_get!(|host| host.gameplay.guild.auto_decline),
        SetAutoDeclineGuildInvites => sim_global_set!(gameplay.guild.auto_decline, bool),
        CanReplaceGuildMaster => sim_global_get!(|host| host.gameplay.guild.can_replace_master),
    }
}
