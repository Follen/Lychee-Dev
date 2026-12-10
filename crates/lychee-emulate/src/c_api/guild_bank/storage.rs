// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/bank_storage_verbs.rs, lua_api/state_types/collections.rs, GPL-3.0-only).
use super::*;
use crate::SourceFamily;
use crate::lua_api::frame::event as dispatch_event_now;
use std::collections::BTreeMap;
#[derive(Debug, Clone, Default)]
pub struct GuildBankTab {
    pub name: String,
    pub icon: String,
    pub is_viewable: bool,
    pub can_deposit: bool,
    pub withdrawal_limit: i32,
    pub remaining_withdrawals: i32,
    pub is_filtered: bool,
}
#[derive(Debug, Clone, Default)]
pub struct GuildStorage {
    pub enabled: Option<bool>,
    pub tabs: Vec<GuildBankTab>,
    pub items: BTreeMap<(i32, i32), (u32, u32)>,
    pub selected_tab: i32,
    pub next_tab_cost: u64,
    pub open: bool,
    pub money: u64,
    pub remaining: i64,
    pub can_repair: bool,
    pub texts: BTreeMap<i32, String>,
}
fn get_current_guild_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    let tab = borrow_state(state)?.gameplay.guild.bank.selected_tab.max(1);
    state.push(Val::Num(tab as f64));
    Ok(1)
}

fn set_current_guild_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1).unwrap_or(1).max(1);
    borrow_state_mut(state)?.gameplay.guild.bank.selected_tab = tab;
    Ok(0)
}

fn get_num_guild_bank_tabs(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.guild.bank.tabs.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_guild_bank_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1)?;
    let Some(index) = usize::try_from(tab).ok().and_then(|tab| tab.checked_sub(1)) else {
        return Ok(0);
    };
    let entry = borrow_state(state)?
        .gameplay
        .guild
        .bank
        .tabs
        .get(index)
        .cloned();
    let Some(entry) = entry else { return Ok(0) };
    let name = create_string(state, &entry.name);
    let icon = match entry.icon.parse::<u32>() {
        Ok(id) => Val::Num(f64::from(id)),
        Err(_) => create_string(state, &entry.icon),
    };
    state.push(name);
    state.push(icon);
    state.push(Val::Bool(entry.is_viewable));
    state.push(Val::Bool(entry.can_deposit));
    state.push(Val::Num(entry.withdrawal_limit as f64));
    state.push(Val::Num(entry.remaining_withdrawals as f64));
    state.push(Val::Bool(entry.is_filtered));
    Ok(7)
}

fn get_guild_bank_tab_cost(state: &mut LuaState) -> LuaResult<u32> {
    let cost = borrow_state(state)?.gameplay.guild.bank.next_tab_cost;
    state.push(Val::Num(cost as f64));
    Ok(1)
}

fn buy_guild_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    let leader = crate::lua_api::globals::guild_roster::self_rank_index(state)? == Some(1);
    let max = guild_bank_purchase_cap(state);
    {
        let mut sim = borrow_state_mut(state)?;
        let cost = sim.gameplay.guild.bank.next_tab_cost;
        let index = sim.gameplay.guild.bank.tabs.len();
        if !leader
            || !sim.gameplay.guild.bank.open
            || index >= max
            || sim.gameplay.guild.bank.money < cost
        {
            return Ok(0);
        }
        sim.gameplay.guild.bank.money -= cost;
        let tab = new_guild_bank_tab(&sim, index);
        sim.gameplay.guild.bank.tabs.push(tab);
    }
    dispatch_event_now(state, "GUILDBANK_UPDATE_TABS", &[])?;
    dispatch_event_now(state, "GUILDBANK_UPDATE_MONEY", &[])?;
    Ok(0)
}

fn guild_bank_purchase_cap(state: &mut LuaState) -> usize {
    use crate::lua_api::methods::table_get_static;
    match table_get_static(state, Val::Table(state.global), "MAX_BUY_GUILDBANK_TABS") {
        Val::Num(count) => count as usize,
        _ => 0,
    }
}

fn new_guild_bank_tab(sim: &crate::SimState, index: usize) -> GuildBankTab {
    let rank = sim.gameplay.guild.bank_rank_permissions.get(&0);
    let limit = rank
        .and_then(|p| p.tab_stacks_per_day.get(index))
        .copied()
        .unwrap_or(0);
    GuildBankTab {
        name: String::new(), // Original UI uses localized GUILDBANK_TAB_NUMBER for an unnamed tab.
        icon: "Interface\\Icons\\INV_Misc_QuestionMark".into(),
        is_viewable: true,
        can_deposit: true,
        withdrawal_limit: limit,
        remaining_withdrawals: limit,
        is_filtered: false,
    }
}

fn set_guild_bank_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1)?;
    let name = String::from_stack(state, 2)?;
    let icon = match crate::bridge::stack_val(state, 3) {
        Val::Num(id) => id.to_string(),
        _ => String::from_stack(state, 3)?,
    };
    let Some(index) = tab.checked_sub(1).and_then(|i| usize::try_from(i).ok()) else {
        return Ok(0);
    };
    {
        let mut sim = borrow_state_mut(state)?;
        if !sim.gameplay.guild.bank.open || !can_edit_tab(&sim, index) {
            return Ok(0);
        }
        let Some(entry) = sim.gameplay.guild.bank.tabs.get_mut(index) else {
            return Ok(0);
        };
        entry.name = name;
        entry.icon = icon;
    }
    dispatch_event_now(state, "GUILDBANK_UPDATE_TABS", &[])?;
    Ok(0)
}

fn get_guild_bank_text(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1).unwrap_or(1);
    let text = borrow_state(state)?
        .gameplay
        .guild
        .bank
        .texts
        .get(&tab)
        .cloned()
        .unwrap_or_default();
    let text = create_string(state, &text);
    state.push(text);
    Ok(1)
}

fn query_guild_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    set_current_guild_bank_tab(state)
}

fn get_guild_bank_money(state: &mut LuaState) -> LuaResult<u32> {
    let money = borrow_state(state)?.gameplay.guild.bank.money;
    state.push(Val::Num(money as f64));
    Ok(1)
}

fn guild_bank_money_limit(state: &LuaState) -> LuaResult<Option<i64>> {
    let sim = borrow_state(state)?;
    let selected = sim.gameplay.guild.selected_rank.checked_sub(1);
    let index = selected.and_then(|rank| usize::try_from(rank).ok());
    Ok(index
        .and_then(|index| sim.gameplay.guild.bank_rank_permissions.get(&index))
        .map(|permissions| permissions.money_per_day))
}

fn get_guild_bank_withdraw_money(state: &mut LuaState) -> LuaResult<u32> {
    let limit = guild_bank_money_remaining(state)?;
    state.push(Val::Num(limit as f64));
    Ok(1)
}

fn can_withdraw_guild_bank_money(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = guild_bank_money_remaining(state)? != 0;
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn can_guild_bank_repair(state: &mut LuaState) -> LuaResult<u32> {
    let allowed = borrow_state(state)?.gameplay.guild.bank.can_repair;
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn can_edit_guild_bank_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let tab = borrow_state(state)?.gameplay.guild.bank.selected_tab;
    can_edit_guild_tab(state, tab)
}

fn can_edit_guild_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let tab = i32::from_stack(state, 1).unwrap_or(1);
    can_edit_guild_tab(state, tab)
}

fn can_edit_tab(sim: &crate::SimState, tab: usize) -> bool {
    let selected = sim.gameplay.guild.selected_rank.checked_sub(1);
    let index = selected.and_then(|rank| usize::try_from(rank).ok());
    index
        .and_then(|index| sim.gameplay.guild.bank_rank_permissions.get(&index))
        .and_then(|permissions| permissions.tab_rights.get(tab))
        .is_some_and(|rights| rights & 0x4 != 0)
}
fn set_guild_bank_text(s: &mut LuaState) -> LuaResult<u32> {
    if borrow_state(s)?.profile.source_family != SourceFamily::Mists {
        let tab = i32::from_stack(s, 1)?;
        let text = String::from_stack(s, 2)?;
        borrow_state_mut(s)?
            .gameplay
            .guild
            .bank
            .texts
            .insert(tab, text);
    }
    Ok(0)
}
fn guild_bank_money_remaining(s: &LuaState) -> LuaResult<i64> {
    let host = borrow_state(s)?;
    match host.profile.source_family {
        SourceFamily::Mainline | SourceFamily::Forever => Ok(host.gameplay.guild.bank.remaining),
        SourceFamily::Mists => Ok(-1),
        _ => Ok(guild_bank_money_limit(s)?.unwrap_or(0)),
    }
}
fn get_guild_bank_withdraw_gold_limit(s: &mut LuaState) -> LuaResult<u32> {
    let amount = if borrow_state(s)?.profile.source_family == SourceFamily::Mists {
        0
    } else {
        guild_bank_money_limit(s)?.unwrap_or(0)
    };
    let gold = if amount < 0 { amount } else { amount / 10_000 };
    s.push(Val::Num(gold as f64));
    Ok(1)
}
fn set_guild_bank_withdraw_gold_limit(s: &mut LuaState) -> LuaResult<u32> {
    if borrow_state(s)?.profile.source_family == SourceFamily::Mists {
        return Ok(0);
    }
    let gold = i64::from_stack(s, 1)?;
    let mut host = borrow_state_mut(s)?;
    let guild = &mut host.gameplay.guild;
    if let Some(row) = guild
        .selected_rank
        .checked_sub(1)
        .and_then(|v| usize::try_from(v).ok())
        .and_then(|rank| guild.bank_rank_permissions.get_mut(&rank))
    {
        row.money_per_day = gold.saturating_mul(10_000);
    }
    Ok(0)
}
fn can_edit_guild_tab(s: &mut LuaState, tab: i32) -> LuaResult<u32> {
    let host = borrow_state(s)?;
    let yes = host.profile.source_family == SourceFamily::Mists
        || usize::try_from(tab.saturating_sub(1))
            .ok()
            .is_some_and(|index| can_edit_tab(&host, index));
    drop(host);
    s.push(Val::Bool(yes));
    Ok(1)
}
fn deposit(s: &mut LuaState) -> LuaResult<u32> {
    let amount = i64::from_stack(s, 1)?.max(0) as u64;
    if amount == 0 {
        return Ok(0);
    }
    let mut host = borrow_state_mut(s)?;
    let reserved = host.profile.source_family == SourceFamily::Mainline
        && matches!(host.gameplay.cursor,Some(crate::lua_api::globals::cursor::Cursor::Money(value)) if value==amount);
    let Some(total) = host.gameplay.guild.bank.money.checked_add(amount) else {
        return Ok(0);
    };
    if !reserved {
        let Some(balance) = host.gameplay.inventory.money.checked_sub(amount) else {
            return Ok(0);
        };
        host.gameplay.inventory.money = balance;
    }
    host.gameplay.guild.bank.money = total;
    drop(host);
    if reserved {
        crate::lua_api::globals::cursor::place(s, None)?;
    }
    dispatch_event_now(s, "GUILDBANK_UPDATE_MONEY", &[])?;
    dispatch_event_now(s, "PLAYER_MONEY", &[])?;
    Ok(0)
}
fn withdraw(s: &mut LuaState) -> LuaResult<u32> {
    let requested = i64::from_stack(s, 1)?.max(0);
    let mut host = borrow_state_mut(s)?;
    let family = host.profile.source_family;
    let bank = &host.gameplay.guild.bank;
    if family.is_mainline_family()
        && (bank.money < requested as u64 || (bank.remaining >= 0 && bank.remaining < requested))
    {
        return Ok(0);
    }
    let amount = bank.money.min(requested as u64);
    if amount == 0 {
        return Ok(0);
    }
    let Some(balance) = host.gameplay.inventory.money.checked_add(amount) else {
        return Ok(0);
    };
    host.gameplay.inventory.money = balance;
    let bank = &mut host.gameplay.guild.bank;
    bank.money -= amount;
    if family.is_mainline_family() && bank.remaining >= 0 {
        bank.remaining -= amount as i64;
    }
    drop(host);
    if family.is_mainline_family() {
        dispatch_event_now(s, "GUILDBANK_UPDATE_MONEY", &[])?;
        if family == SourceFamily::Mainline {
            dispatch_event_now(s, "GUILDBANK_UPDATE_WITHDRAWMONEY", &[])?;
        }
        dispatch_event_now(s, "PLAYER_MONEY", &[])?;
    }
    Ok(0)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        s.register_function("BuyGuildBankTab", buy_guild_bank_tab)?;
        s.register_function("SetGuildBankTabInfo", set_guild_bank_tab_info)?;
    }
    for (name, f) in [
        (
            "GetCurrentGuildBankTab",
            get_current_guild_bank_tab as RustFn,
        ),
        ("SetCurrentGuildBankTab", set_current_guild_bank_tab),
        ("GetNumGuildBankTabs", get_num_guild_bank_tabs),
        ("GetGuildBankTabInfo", get_guild_bank_tab_info),
        ("GetGuildBankTabCost", get_guild_bank_tab_cost),
        ("GetGuildBankText", get_guild_bank_text),
        ("SetGuildBankText", set_guild_bank_text),
        ("QueryGuildBankTab", query_guild_bank_tab),
        ("GetGuildBankMoney", get_guild_bank_money),
        ("GetGuildBankWithdrawMoney", get_guild_bank_withdraw_money),
        (
            "GetGuildBankWithdrawGoldLimit",
            get_guild_bank_withdraw_gold_limit,
        ),
        ("CanGuildBankRepair", can_guild_bank_repair),
        ("CanEditGuildTabInfo", can_edit_guild_tab_info),
        (
            "SetGuildBankWithdrawGoldLimit",
            set_guild_bank_withdraw_gold_limit,
        ),
        ("DepositGuildBankMoney", deposit),
        ("WithdrawGuildBankMoney", withdraw),
        ("PickupGuildBankMoney", withdraw),
        ("CanWithdrawGuildBankMoney", can_withdraw_guild_bank_money),
        ("CanEditGuildBankTabInfo", can_edit_guild_bank_tab_info),
    ] {
        s.register_function(name, f)?;
    }
    Ok(())
}
