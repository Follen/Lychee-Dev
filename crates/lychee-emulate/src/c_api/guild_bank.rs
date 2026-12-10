mod items;
pub(super) mod storage;
// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/guild_bank_capability.rs, lua_api/globals/bank_storage_verbs.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaApiMut, LuaResult, RustFn, Val, vm::state::LuaState};
#[derive(Debug, Clone, Default)]
pub struct GuildBankRankPermissions {
    pub money_per_day: i64,
    pub tab_rights: [i32; 6],
    pub tab_stacks_per_day: [i32; 6],
}
fn set_guild_bank_tab_permissions(state: &mut LuaState) -> LuaResult<u32> {
    let tab = u32::from_stack(state, 1)?;
    let permission = u32::from_stack(state, 2)?;
    let enabled = bool::from_stack(state, 3)?;
    if !(1..=3).contains(&permission) {
        return Err(lychee_lua_vm::runtime_error(
            "invalid guild bank permission index",
        ));
    }
    let mask = 1 << (permission - 1);
    edit_guild_tab_permission(state, tab, |row, index| {
        let rights = &mut row.tab_rights[index];
        if enabled {
            *rights |= mask;
        } else {
            *rights &= !mask;
        }
    })
}

fn set_guild_bank_tab_item_withdraw(state: &mut LuaState) -> LuaResult<u32> {
    let tab = u32::from_stack(state, 1)?;
    let stacks = match crate::bridge::stack_val(state, 2) {
        Val::Str(_) => String::from_stack(state, 2)?
            .parse::<i32>()
            .map_err(|_| lychee_lua_vm::runtime_error("invalid guild bank withdrawal count"))?,
        _ => i32::from_stack(state, 2)?,
    };
    if stacks < 0 {
        return Err(lychee_lua_vm::runtime_error(
            "negative guild bank withdrawal count",
        ));
    }
    edit_guild_tab_permission(state, tab, |row, index| {
        row.tab_stacks_per_day[index] = stacks
    })
}

fn edit_guild_tab_permission(
    state: &mut LuaState,
    tab: u32,
    edit: impl FnOnce(&mut GuildBankRankPermissions, usize),
) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let world = &mut sim.gameplay.guild;
    let rank = world.selected_rank.checked_sub(1).filter(|rank| *rank >= 0);
    let Some(row) = rank.and_then(|rank| world.bank_rank_permissions.get_mut(&(rank as usize)))
    else {
        return Err(lychee_lua_vm::runtime_error(
            "no selected guild bank rank permissions",
        ));
    };
    let Some(index) = tab
        .checked_sub(1)
        .filter(|index| (*index as usize) < row.tab_rights.len())
    else {
        return Err(lychee_lua_vm::runtime_error("invalid guild bank tab"));
    };
    edit(row, index as usize);
    drop(sim);
    crate::lua_api::frame::event(state, "GUILDBANK_UPDATE_TABS", &[])?;
    Ok(0)
}

fn guild_bank_tab_permissions(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let row = sim
        .gameplay
        .guild
        .selected_rank
        .checked_sub(1)
        .and_then(|rank| {
            sim.gameplay
                .guild
                .bank_rank_permissions
                .get(&(rank as usize))
        });
    let tab = usize::try_from(tab).ok().and_then(|tab| tab.checked_sub(1));
    let (rights, stacks) = row
        .zip(tab)
        .and_then(|(row, index)| {
            Some((
                *row.tab_rights.get(index)?,
                *row.tab_stacks_per_day.get(index)?,
            ))
        })
        .unwrap_or_default();
    drop(sim);
    for mask in [0x1, 0x2, 0x4] {
        state.push(Val::Bool(rights & mask != 0));
    }
    state.push(Val::Num(f64::from(stacks)));
    Ok(4)
}
fn is_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let host = borrow_state(state)?;
    let enabled = host
        .gameplay
        .guild
        .bank
        .enabled
        .unwrap_or(host.profile.source_family != crate::SourceFamily::ClassicEra);
    drop(host);
    state.push(Val::Bool(enabled));
    Ok(1)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    storage::install(s)?;
    items::install(s)?;
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        for (name, f) in [
            (
                "GetGuildBankTabPermissions",
                guild_bank_tab_permissions as RustFn,
            ),
            ("SetGuildBankTabPermissions", set_guild_bank_tab_permissions),
            (
                "SetGuildBankTabItemWithdraw",
                set_guild_bank_tab_item_withdraw,
            ),
        ] {
            s.register_function(name, f)?;
        }
    }
    super::register_namespace(s, "C_GuildBank", &[("IsGuildBankEnabled", is_enabled)])
}
