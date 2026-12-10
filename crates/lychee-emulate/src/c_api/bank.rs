// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/forever_startup.rs and c_api/forever_startup/bank_access.rs, GPL-3.0-only).
use super::set_table_array;
use crate::{
    SimState,
    bridge::{FromStack, stack_val},
    lua_api::{frame::event as dispatch_event_now, methods::*},
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::collections::{HashMap, HashSet};
const BANK_TYPE_IDS: [i32; 3] = [0, 1, 2];
const CHARACTER_BANK_TYPE: i32 = 0;
const ACCOUNT_BANK_TYPE: i32 = 2;
#[derive(Debug, Clone, Default)]
pub struct BankTabData {
    pub id: u32,
    pub name: String,
    pub icon: u32,
    pub deposit_flags: u32,
    pub tab_cleanup_confirmation: String,
    pub tab_name_edit_box_header: String,
}

#[derive(Debug, Clone, Default)]
pub struct PurchasableBankTab {
    pub tab_cost: u64,
    pub can_afford: bool,
    pub purchase_prompt_title: String,
    pub purchase_prompt_body: String,
    pub purchase_prompt_confirmation: String,
}
#[derive(Debug, Default)]
pub struct BankAccess {
    pub money: u64,
    pub money_transfer: bool,
    pub auto_deposit: bool,
    pub disallowed_item_ids: HashSet<u32>,
    pub next_tab: Option<BankTabData>,
    pub maximum_tabs: Option<usize>,
}
#[derive(Default)]
pub struct StartupInputs {
    reporting_forbidden: bool,
    pub purchased_bag_slots: i32,
    pub purchasable_bank_types: HashSet<i32>,
    pub bank_locked_reasons: HashMap<i32, i32>,
    pub max_bank_tab_types: HashSet<i32>,
    pub next_bank_tabs: HashMap<i32, PurchasableBankTab>,
    pub should_use_player_bags_in_bank: bool,
    pub viewable_bank_types: Vec<i32>,
    pub purchased_bank_tabs: HashMap<i32, Vec<BankTabData>>,
    pub pending_bank_sorts: Vec<i32>,
    pub bank_access: HashMap<i32, BankAccess>,
}
fn can_purchase_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = i32::from_stack(state, 1)?;
    let allowed = borrow_state(state)?
        .gameplay
        .bank
        .purchasable_bank_types
        .contains(&bank_type);
    state.push(Val::Bool(allowed));
    Ok(1)
}

fn should_use_player_bags_in_bank(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?
        .gameplay
        .bank
        .should_use_player_bags_in_bank;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn are_any_bank_types_viewable(state: &mut LuaState) -> LuaResult<u32> {
    let viewable = !borrow_state(state)?
        .gameplay
        .bank
        .viewable_bank_types
        .is_empty();
    state.push(Val::Bool(viewable));
    Ok(1)
}

fn can_view_bank(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = read_bank_type(stack_val(state, 1))?;
    let viewable = borrow_state(state)?
        .gameplay
        .bank
        .viewable_bank_types
        .contains(&bank_type);
    state.push(Val::Bool(viewable));
    Ok(1)
}

fn fetch_purchased_bank_tab_data(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = read_bank_type(stack_val(state, 1))?;
    let tabs = borrow_state(state)?
        .gameplay
        .bank
        .purchased_bank_tabs
        .get(&bank_type)
        .cloned()
        .unwrap_or_default();
    let result = create_table(state);
    for (index, tab) in tabs.iter().enumerate() {
        let row = create_bank_tab_data(state, bank_type, tab);
        set_table_array(state, result, (index + 1) as i64, row);
    }
    state.push(result);
    Ok(1)
}

fn create_bank_tab_data(state: &mut LuaState, bank_type: i32, tab: &BankTabData) -> Val {
    let name = create_string(state, &tab.name);
    let cleanup = create_string(state, &tab.tab_cleanup_confirmation);
    let header = create_string(state, &tab.tab_name_edit_box_header);
    create_table_with_fields(
        state,
        &[
            ("ID", Val::Num(f64::from(tab.id))),
            ("bankType", Val::Num(f64::from(bank_type))),
            ("name", name),
            ("icon", Val::Num(f64::from(tab.icon))),
            ("depositFlags", Val::Num(f64::from(tab.deposit_flags))),
            ("tabCleanupConfirmation", cleanup),
            ("tabNameEditBoxHeader", header),
        ],
    )
}

fn read_bank_type(value: Val) -> LuaResult<i32> {
    match value {
        Val::Num(number)
            if number.is_finite()
                && number.fract() == 0.0
                && number >= f64::from(i32::MIN)
                && number <= f64::from(i32::MAX)
                && BANK_TYPE_IDS.contains(&(number as i32)) =>
        {
            Ok(number as i32)
        }
        _ => Err(lychee_lua_vm::runtime_error(
            "bankType must be a documented Enum.BankType value",
        )),
    }
}

fn next_bank_tab(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = i32::from_stack(state, 1)?;
    let offer = borrow_state(state)?
        .gameplay
        .bank
        .next_bank_tabs
        .get(&bank_type)
        .cloned();
    let value = offer
        .as_ref()
        .map_or(Val::Nil, |offer| create_bank_offer_table(state, offer));
    state.push(value);
    Ok(1)
}

fn create_bank_offer_table(state: &mut LuaState, offer: &PurchasableBankTab) -> Val {
    let title = create_string(state, &offer.purchase_prompt_title);
    let body = create_string(state, &offer.purchase_prompt_body);
    let confirmation = create_string(state, &offer.purchase_prompt_confirmation);
    create_table_with_fields(
        state,
        &[
            ("tabCost", Val::Num(offer.tab_cost as f64)),
            ("canAfford", Val::Bool(offer.can_afford)),
            ("purchasePromptTitle", title),
            ("purchasePromptBody", body),
            ("purchasePromptConfirmation", confirmation),
        ],
    )
}

fn bank_locked_reason(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = i32::from_stack(state, 1)?;
    let reason = borrow_state(state)?
        .gameplay
        .bank
        .bank_locked_reasons
        .get(&bank_type)
        .copied();
    state.push(reason.map_or(Val::Nil, |reason| Val::Num(f64::from(reason))));
    Ok(1)
}

fn has_max_bank_tabs(state: &mut LuaState) -> LuaResult<u32> {
    let bank_type = i32::from_stack(state, 1)?;
    let has_max = borrow_state(state)?
        .gameplay
        .bank
        .max_bank_tab_types
        .contains(&bank_type);
    state.push(Val::Bool(has_max));
    Ok(1)
}
fn bank_bag_inventory_slot(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (R88h168, 70707): the API publishes the native offsets. The UI adds one.
    const CHARACTER_START: f64 = 63.0;
    const ACCOUNT_START: f64 = 103.0;
    let bank = read_bank_type(stack_val(state, 1))?;
    let ordinal = u32::from_stack(state, 2)?;
    let index = f64::from(ordinal) - 1.0;
    let result = match bank {
        CHARACTER_BANK_TYPE => Val::Num(CHARACTER_START + index),
        ACCOUNT_BANK_TYPE => Val::Num(ACCOUNT_START + index),
        _ => Val::Nil,
    };
    state.push(result);
    Ok(1)
}

fn fetch_max_tabs(state: &mut LuaState) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    let host = borrow_state(state)?;
    let model = &host.gameplay.bank;
    let default_capacity = match bank {
        0 | 2 => 9,
        _ => 0,
    };
    let capacity = model
        .bank_access
        .get(&bank)
        .and_then(|access| access.maximum_tabs)
        .unwrap_or(default_capacity);
    let purchased = model.purchased_bank_tabs.get(&bank).map_or(0, Vec::len);
    let capacity = capacity.max(purchased);
    drop(host);
    state.push(Val::Num(capacity as f64));
    Ok(1)
}

fn usable(model: &StartupInputs, bank: i32) -> bool {
    model.viewable_bank_types.contains(&bank)
        && model.bank_locked_reasons.get(&bank).copied().unwrap_or(0) == 0
}

fn project_bool(
    state: &mut LuaState,
    project: impl FnOnce(&SimState, i32) -> bool,
) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    let yes = project(&*borrow_state(state)?, bank);
    state.push(Val::Bool(yes));
    Ok(1)
}

fn can_use(state: &mut LuaState) -> LuaResult<u32> {
    project_bool(state, |host, bank| usable(&host.gameplay.bank, bank))
}

fn supports_auto_deposit(state: &mut LuaState) -> LuaResult<u32> {
    project_bool(state, |host, bank| {
        host.gameplay
            .bank
            .bank_access
            .get(&bank)
            .is_some_and(|access| access.auto_deposit)
    })
}

fn supports_money_transfer(state: &mut LuaState) -> LuaResult<u32> {
    project_bool(state, |host, bank| {
        host.gameplay
            .bank
            .bank_access
            .get(&bank)
            .is_some_and(|access| access.money_transfer)
    })
}

fn can_deposit(state: &mut LuaState) -> LuaResult<u32> {
    project_bool(state, |host, bank| {
        transfer_access(host, bank).is_some() && host.gameplay.inventory.money > 0
    })
}

fn can_withdraw(state: &mut LuaState) -> LuaResult<u32> {
    project_bool(state, |host, bank| {
        transfer_access(host, bank).is_some_and(|access| access.money > 0)
    })
}

fn transfer_access(host: &SimState, bank: i32) -> Option<&BankAccess> {
    if !usable(&host.gameplay.bank, bank) {
        return None;
    }
    host.gameplay
        .bank
        .bank_access
        .get(&bank)
        .filter(|access| access.money_transfer)
}

fn deposit(state: &mut LuaState) -> LuaResult<u32> {
    transfer(state, true)
}

fn withdraw(state: &mut LuaState) -> LuaResult<u32> {
    transfer(state, false)
}

fn transfer(state: &mut LuaState, depositing: bool) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    let amount = i64::from_stack(state, 2)?;
    if amount <= 0 {
        return Ok(0);
    }
    let changed = update_balances(&mut *borrow_state_mut(state)?, bank, amount, depositing);
    if changed {
        dispatch_event_now(state, "PLAYER_MONEY", &[])?;
        dispatch_event_now(state, "ACCOUNT_MONEY", &[])?;
    }
    Ok(0)
}

fn update_balances(host: &mut SimState, bank: i32, amount: i64, depositing: bool) -> bool {
    let Some(access) = transfer_access(host, bank) else {
        return false;
    };
    let player = host.gameplay.inventory.money;
    let stored = access.money;
    let Ok(amount) = u64::try_from(amount) else {
        return false;
    };
    let (source, target) = if depositing {
        (player, stored)
    } else {
        (stored, player)
    };
    if source < amount {
        return false;
    }
    let Some(target) = target.checked_add(amount) else {
        return false;
    };
    let (player, stored) = if depositing {
        (source - amount, target)
    } else {
        (target, source - amount)
    };
    host.gameplay.inventory.money = player;
    if let Some(access) = host.gameplay.bank.bank_access.get_mut(&bank) {
        access.money = stored;
    }
    true
}

fn purchased_ids(state: &mut LuaState) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    let ids: Vec<u32> = borrow_state(state)?
        .gameplay
        .bank
        .purchased_bank_tabs
        .get(&bank)
        .into_iter()
        .flatten()
        .map(|tab| tab.id)
        .collect();
    let array = create_table(state);
    for (i, id) in ids.into_iter().enumerate() {
        set_table_array(state, array, i as i64 + 1, Val::Num(f64::from(id)));
    }
    state.push(array);
    Ok(1)
}

fn close(state: &mut LuaState) -> LuaResult<u32> {
    let was_open = {
        let mut host = borrow_state_mut(state)?;
        let open = !host.gameplay.bank.viewable_bank_types.is_empty();
        host.gameplay.bank.viewable_bank_types.clear();
        open
    };
    if was_open {
        dispatch_event_now(state, "BANKFRAME_CLOSED", &[])?;
    }
    Ok(0)
}

fn purchase(state: &mut LuaState) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    if let Some(origin) = lychee_lua_vm::api::stack_taint_origin(state).map(str::to_owned) {
        if !borrow_state(state)?.gameplay.bank.reporting_forbidden {
            let origin = create_string(state, &origin);
            let method = create_string(state, "C_Bank.PurchaseBankTab");
            borrow_state_mut(state)?.gameplay.bank.reporting_forbidden = true;
            let result = dispatch_event_now(state, "ADDON_ACTION_FORBIDDEN", &[origin, method]);
            borrow_state_mut(state)?.gameplay.bank.reporting_forbidden = false;
            result?;
        }
        return Ok(0);
    }
    let purchased = purchase_tab(&mut *borrow_state_mut(state)?, bank);
    if purchased {
        dispatch_event_now(state, "PLAYER_MONEY", &[])?;
        dispatch_event_now(state, "BANK_TABS_CHANGED", &[Val::Num(f64::from(bank))])?;
    }
    Ok(0)
}

fn purchase_tab(host: &mut SimState, bank: i32) -> bool {
    let model = &mut host.gameplay.bank;
    if !usable(model, bank) || !model.purchasable_bank_types.contains(&bank) {
        return false;
    }
    let Some(offer) = model.next_bank_tabs.get(&bank) else {
        return false;
    };
    let cost = offer.tab_cost;
    if host.gameplay.inventory.money < cost || !offer.can_afford {
        return false;
    }
    let Some(tab) = model
        .bank_access
        .get_mut(&bank)
        .and_then(|access| access.next_tab.take())
    else {
        return false;
    };
    host.gameplay.inventory.money -= cost;
    model.purchased_bank_tabs.entry(bank).or_default().push(tab);
    model.next_bank_tabs.remove(&bank);
    model.purchasable_bank_types.remove(&bank);
    true
}

fn update_tab(state: &mut LuaState) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(state, 1))?;
    let id = u32::from_stack(state, 2)?;
    let name = String::from_stack(state, 3)?;
    let icon = read_icon(state)?;
    let flags = u32::from_stack(state, 5)?;
    let changed = change_tab(
        &mut borrow_state_mut(state)?.gameplay.bank,
        bank,
        id,
        name,
        icon,
        flags,
    );
    if changed {
        dispatch_event_now(
            state,
            "BANK_TAB_SETTINGS_UPDATED",
            &[Val::Num(f64::from(bank))],
        )?;
        dispatch_event_now(
            state,
            "BANK_BAG_SLOT_FLAGS_UPDATED",
            &[Val::Num(f64::from(id))],
        )?;
    }
    Ok(0)
}

fn read_icon(state: &mut LuaState) -> LuaResult<u32> {
    if matches!(stack_val(state, 4), Val::Num(_)) {
        return u32::from_stack(state, 4);
    }
    String::from_stack(state, 4)?
        .parse()
        .map_err(|_| runtime_error("bank tab icon must be a file ID"))
}

fn change_tab(
    model: &mut StartupInputs,
    bank: i32,
    id: u32,
    name: String,
    icon: u32,
    flags: u32,
) -> bool {
    if !usable(model, bank) {
        return false;
    }
    let Some(tab) = model
        .purchased_bank_tabs
        .get_mut(&bank)
        .and_then(|tabs| tabs.iter_mut().find(|tab| tab.id == id))
    else {
        return false;
    };
    tab.name = name;
    tab.icon = icon;
    tab.deposit_flags = flags;
    true
}

fn item_allowed_in_bank(host: &SimState, bank: i32, id: u32) -> bool {
    host.gameplay
        .bank
        .bank_access
        .get(&bank)
        .is_some_and(|access| !access.disallowed_item_ids.contains(&id))
}
fn item_allowed(s: &mut LuaState) -> LuaResult<u32> {
    let bank = read_bank_type(stack_val(s, 1))?;
    let location = stack_val(s, 2);
    let bag = table_get(s, location, "bagID");
    let slot = table_get(s, location, "slotIndex");
    let equip = table_get(s, location, "equipmentSlotIndex");
    let host = borrow_state(s)?;
    let id = match (bag, slot, equip) {
        (Val::Num(b), Val::Num(n), _) if n >= 1. => host
            .bags
            .get(&(b as i32))
            .and_then(|slots| slots.get((n as usize) - 1))
            .copied()
            .flatten()
            .map(|v| v.0),
        (_, _, Val::Num(n)) => host
            .equipment
            .get("player")
            .and_then(|items| items.get(&(n as u32)))
            .copied(),
        _ => None,
    };
    let yes = id.is_some_and(|id| item_allowed_in_bank(&host, bank, id));
    drop(host);
    s.push(Val::Bool(yes));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_Bank",
        &[
            ("IsItemAllowedInBankType", item_allowed),
            ("CanUseBank", can_use),
            ("DoesBankTypeSupportAutoDeposit", supports_auto_deposit),
            ("DoesBankTypeSupportMoneyTransfer", supports_money_transfer),
            ("CanDepositMoney", can_deposit),
            ("CanWithdrawMoney", can_withdraw),
            ("DepositMoney", deposit),
            ("WithdrawMoney", withdraw),
            ("FetchPurchasedBankTabIDs", purchased_ids),
            ("CloseBankFrame", close),
            ("PurchaseBankTab", purchase),
            ("UpdateBankTabSettings", update_tab),
            ("AreAnyBankTypesViewable", are_any_bank_types_viewable),
            ("CanViewBank", can_view_bank),
            ("FetchPurchasedBankTabData", fetch_purchased_bank_tab_data),
            ("CanPurchaseBankTab", can_purchase_bank_tab),
            ("FetchBankLockedReason", bank_locked_reason),
            ("HasMaxBankTabs", has_max_bank_tabs),
            ("FetchNextPurchasableBankTabData", next_bank_tab),
            ("ShouldUsePlayerBagsInBank", should_use_player_bags_in_bank),
            ("FetchMaxNumBankTabs", fetch_max_tabs),
            ("BankBagTypeAndIDToInvSlot", bank_bag_inventory_slot),
        ],
    )
}
