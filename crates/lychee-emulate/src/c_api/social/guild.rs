// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_guild_info and real/guild_logo, GPL-3.0-only).
pub(crate) mod preferences;
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{methods::*, sim},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
#[derive(Default, Clone)]
pub struct GuildLogo {
    pub background: [f64; 3],
    pub border: [f64; 3],
    pub emblem: [f64; 3],
    pub emblem_filename: String,
    pub tabard: Option<(i32, i32)>,
}
#[derive(Clone, Debug, Default)]
pub struct GuildChallenge {
    pub completed: u32,
    pub maximum: u32,
    pub gold: u32,
    pub maximum_gold: u32,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    preferences::install(s)?;
    if sim(s)?.profile.source_family.is_mainline_family() {
        c_ns!(s, "C_AccountServices", {
            "GetPreferredDatacenterLocalities" => |s| {
                let host = sim(s)?;
                let (ids, names): (Vec<_>, Vec<_>) = host
                    .gameplay
                    .account
                    .preferred_datacenters
                    .iter()
                    .cloned()
                    .unzip();
                drop(host);
                for data in [serde_json::json!(ids), serde_json::json!(names)] {
                    let value = crate::lua_api::encoding::json_to_lua_value(s, data);
                    s.push(value);
                }
                Ok(2)
            },
        })?;
    }
    c_ns!(s, "C_GuildInfo", { "GetMOTD" => sim_get!(|h| h.gameplay.guild.motd.clone()) })?;
    s.register_function(
        "GetNumGuildChallenges",
        sim_get!(|h| h.gameplay.guild.challenges.len() as u32),
    )?;
    s.register_function("GetGuildChallengeInfo", |s| {
        let id = i32::from_stack(s, 1)?;
        let row = sim(s)?.gameplay.guild.challenges.get(&id).cloned();
        let Some(row) = row else {
            return Val::Nil.into_stack(s);
        };
        for n in [
            f64::from(id),
            row.completed.into(),
            row.maximum.into(),
            row.gold.into(),
            row.maximum_gold.into(),
        ] {
            s.push(Val::Num(n));
        }
        Ok(5)
    })?;
    s.register_function(
        "RequestGuildChallengeInfo",
        lua_action!(|s| crate::lua_api::frame::event(s, "GUILD_CHALLENGE_UPDATED", &[])?),
    )?;
    s.register_function(
        "GetTabardCreationCost",
        sim_get!(|h| h.gameplay.guild.tabard_cost.unwrap_or(100_000)),
    )?;
    s.register_function(
        "GetGuildRenameRequired",
        sim_get!(|h| h.gameplay.guild.rename_required),
    )?;
    if sim(s)?.profile.source_family.is_classic_family() {
        s.register_function(
            "GetGuildRosterSelection",
            sim_get!(|host| {
                let guild = &host.gameplay.guild;
                if guild.roster_selection as usize <= guild.members.len() {
                    guild.roster_selection
                } else {
                    0
                }
            }),
        )?;
        s.register_function("SetGuildRosterSelection", |s| {
            let index = i32::from_stack(s, 1)?;
            let mut host = borrow_state_mut(s)?;
            let guild = &mut host.gameplay.guild;
            guild.roster_selection = u32::try_from(index)
                .ok()
                .filter(|&n| n as usize <= guild.members.len())
                .unwrap_or_default();
            Ok(0)
        })?;
    }
    s.register_function("GetGuildLogoInfo", |s| {
        let logo = sim(s)?.gameplay.guild.logo.clone();
        for rgb in [logo.background, logo.border, logo.emblem] {
            for channel in rgb {
                s.push(Val::Num(channel));
            }
        }
        let filename = create_string(s, &logo.emblem_filename);
        s.push(filename);
        Ok(10)
    })?;
    c_ns!(s, "C_GuildInfo", {
        "GetGuildTabardInfo" => |s| {
            let token = Option::<String>::from_stack(s, 1)?;
            if token
                .as_deref()
                .is_some_and(|t| !matches!(t, "player" | "self"))
            {
                return Val::Nil.into_stack(s);
            }
            let logo = sim(s)?.gameplay.guild.logo.clone();
            let Some((file, style)) = logo.tabard else {
                return Val::Nil.into_stack(s);
            };
            let row = create_table(s);
            s.push(row);
            lua_fields!(s, row, {
                "emblemFileID" => Val::Num(file.into()),
                "emblemStyle" => Val::Num(style.into()),
            });
            for (key, rgb) in [
                ("backgroundColor", logo.background),
                ("borderColor", logo.border),
                ("emblemColor", logo.emblem),
            ] {
                let factory = s.get_global_val("CreateColor");
                let [r, g, b] = rgb;
                let color = call_function_state(
                    s,
                    factory,
                    &[Val::Num(r), Val::Num(g), Val::Num(b), Val::Num(1.)],
                )?;
                table_set_static(s, row, key, color);
            }
            Ok(1)
        },
    })
}
