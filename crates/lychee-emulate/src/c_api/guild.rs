// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/state_backed_queries.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let _unit = Option::<String>::from_stack(s, 1)?;
    let host = sim(s)?;
    let guild = &host.gameplay.guild;
    let Some(name) = guild.name.clone() else {
        return Ok(0);
    };
    let rank = guild
        .members
        .iter()
        .find(|member| {
            Some(member.name.as_str()) == host.world.units.get("player").map(|p| p.name.as_str())
        })
        .and_then(|member| usize::try_from(member.rank_index).ok())
        .and_then(|i| guild.ranks.get(i))
        .map(|rank| rank.name.clone());
    let count = guild.members.len() as u32;
    drop(host);
    (name, rank, count).into_stack(s)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Guild",
        &[
            ("GetGuildInfo", info),
            ("IsInGuild", |s| {
                let value = sim(s)?.gameplay.guild.name.is_some();
                value.into_stack(s)
            }),
        ],
    )
}
