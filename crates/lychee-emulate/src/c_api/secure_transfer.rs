// Adapted from Osso/wow-ui-sim@41075c91 (c_api/secure_transfer.rs, GPL-3.0-only).
use crate::lua_api::methods::{call_function_state, create_string, table_set_static};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

#[derive(Clone, Debug, Default)]
pub struct SecureTransferInputs {
    pub housing_purchase_cost: Option<f64>,
    pub housing_purchase_quantity: Option<f64>,
    pub housing_vc_purchase_product_id: Option<f64>,
}

pub(crate) fn should_show_trade_offer_warning(state: &mut LuaState) -> LuaResult<u32> {
    let show_warning = sim(state)?.gameplay.show_trade_warning;
    state.push(Val::Bool(show_warning));
    Ok(1)
}
fn get_trade_partner(state: &mut LuaState) -> LuaResult<u32> {
    let partner = sim(state)?.gameplay.trade_partner.clone();
    push_optional_string(state, partner)
}
fn push_optional_string(state: &mut LuaState, value: Option<String>) -> LuaResult<u32> {
    let value = match value {
        Some(text) => create_string(state, &text),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}
fn get_housing_purchase_cost(state: &mut LuaState) -> LuaResult<u32> {
    push_housing_input(state, "purchase cost", |input| input.housing_purchase_cost)
}

fn get_housing_purchase_quantity(state: &mut LuaState) -> LuaResult<u32> {
    push_housing_input(state, "purchase quantity", |input| {
        input.housing_purchase_quantity
    })
}

fn get_housing_vc_purchase_product_id(state: &mut LuaState) -> LuaResult<u32> {
    push_housing_input(state, "virtual-currency product ID", |input| {
        input.housing_vc_purchase_product_id
    })
}

fn push_housing_input(
    state: &mut LuaState,
    field: &str,
    select: impl FnOnce(&SecureTransferInputs) -> Option<f64>,
) -> LuaResult<u32> {
    let value = sim(state)?
        .gameplay
        .secure_transfer
        .as_ref()
        .and_then(select)
        .ok_or_else(|| runtime_error(format!("secure transfer {field} is unavailable")))?;
    state.push(Val::Num(value));
    Ok(1)
}

fn accept_trade(state: &mut LuaState) -> LuaResult<u32> {
    call_host_global(state, "AcceptTrade")
}

fn send_mail(state: &mut LuaState) -> LuaResult<u32> {
    call_host_global(state, "SendMailFrame_SendMail")
}

fn cancel(state: &mut LuaState) -> LuaResult<u32> {
    call_host_global(state, "CancelTrade")
}

fn complete_housing_purchase(state: &mut LuaState) -> LuaResult<u32> {
    call_catalog_shop(state, "ConfirmHousingPurchase")
}

fn complete_housing_vc_purchase(state: &mut LuaState) -> LuaResult<u32> {
    if let Some(input) = sim_mut(state)?.gameplay.secure_transfer.as_mut() {
        input.housing_vc_purchase_product_id = None;
    }
    Ok(0)
}

fn call_catalog_shop(state: &mut LuaState, member: &str) -> LuaResult<u32> {
    let catalog_shop = lychee_lua_vm::LuaApiMut::get_global_val(state, "C_CatalogShop");
    let key = Val::Str(state.gc.intern_string(member.as_bytes()));
    let function = state.gettable(catalog_shop, key)?;
    if !matches!(function, Val::Function(_)) {
        return Err(runtime_error(format!(
            "C_CatalogShop.{member} is unavailable"
        )));
    }
    call_function_state(state, function, &[])?;
    Ok(0)
}

fn call_host_global(state: &mut LuaState, name: &str) -> LuaResult<u32> {
    let function = lychee_lua_vm::LuaApiMut::get_global_val(state, name);
    if !matches!(function, Val::Function(_)) {
        return Err(runtime_error(format!(
            "secure transfer host action {name} is unavailable"
        )));
    }
    call_function_state(state, function, &[])?;
    Ok(0)
}

fn get_mail_send_info(state: &mut LuaState) -> LuaResult<u32> {
    let target = edit_box_text(state, "SendMailNameEditBox")?;
    let send_money = sim(state)?.gameplay.send_mail_money;
    push_mail_info(state, "target", target, "sendMoney", send_money)
}
fn get_mail_receive_info(state: &mut LuaState) -> LuaResult<u32> {
    let mail_index = open_mail_index(state)?;
    let message = sim(state)?
        .gameplay
        .inbox
        .get(mail_index)
        .cloned()
        .ok_or_else(|| runtime_error("secure transfer mail selection is unavailable"))?;
    push_mail_info(state, "sender", message.sender, "money", message.money)
}
fn edit_box_text(state: &mut LuaState, name: &str) -> LuaResult<String> {
    let edit_box = lychee_lua_vm::LuaApiMut::get_global_val(state, name);
    let key = Val::Str(state.gc.intern_string(b"GetText"));
    let method = state.gettable(edit_box, key)?;
    let value = call_function_state(state, method, &[edit_box])?;
    Ok(crate::lua_api::methods::val_to_string(state, value).unwrap_or_default())
}
fn open_mail_index(state: &mut LuaState) -> LuaResult<usize> {
    let inbox = lychee_lua_vm::LuaApiMut::get_global_val(state, "InboxFrame");
    let key = Val::Str(state.gc.intern_string(b"openMailID"));
    match state.gettable(inbox, key)? {
        Val::Num(index) if index >= 1.0 => Ok(index as usize - 1),
        _ => Err(runtime_error(
            "secure transfer mail selection is unavailable",
        )),
    }
}
fn push_mail_info(
    state: &mut LuaState,
    name_key: &'static str,
    name: String,
    amount_key: &'static str,
    amount: u64,
) -> LuaResult<u32> {
    let info = crate::lua_api::methods::create_table(state);
    let name = create_string(state, &name);
    table_set_static(state, info, name_key, name);
    table_set_static(state, info, amount_key, Val::Num(amount as f64));
    state.push(info);
    Ok(1)
}
fn take_mail_money(state: &mut LuaState) -> LuaResult<u32> {
    let index = open_mail_index(state)?;
    let mut sim = sim_mut(state)?;
    let money = sim
        .gameplay
        .inbox
        .get(index)
        .ok_or_else(|| runtime_error("secure transfer mail selection is unavailable"))?
        .money;
    let balance = sim
        .gameplay
        .inventory
        .money
        .checked_add(money)
        .ok_or_else(|| runtime_error("secure transfer mail would overflow player money"))?;
    sim.gameplay.inbox[index].money = 0;
    sim.gameplay.inventory.money = balance;
    drop(sim);
    crate::lua_api::frame::event(state, "MAIL_INBOX_UPDATE", &[])?;
    Ok(0)
}
fn should_show_trade_rmt_warning(state: &mut LuaState) -> LuaResult<u32> {
    let result = sim(state)?.gameplay.show_trade_rmt_warning;
    state.push(Val::Bool(result));
    Ok(1)
}

#[derive(Clone, Default)]
pub struct InboxMessage {
    pub sender: String,
    pub money: u64,
    pub subject: String,
    pub body: String,
    pub days_left: f64,
}

pub(super) fn install_inbox(state: &mut LuaState) -> LuaResult<()> {
    use crate::bridge::{FromStack, IntoStack};
    use lychee_lua_vm::LuaApiMut;

    fn message(state: &LuaState) -> LuaResult<Option<InboxMessage>> {
        let index = u32::from_stack(state, 1)?;
        Ok(index
            .checked_sub(1)
            .and_then(|i| sim(state).ok()?.gameplay.inbox.get(i as usize).cloned()))
    }
    state.register_function("GetInboxNumItems", |s| {
        let n = sim(s)?.gameplay.inbox.len() as u32;
        (n, n).into_stack(s)
    })?;
    state.register_function("GetInboxHeaderInfo", |s| {
        let Some(mail) = message(s)? else {
            return Ok(0);
        };
        (Val::Nil, Val::Nil, mail.sender, mail.subject).into_stack(s)?;
        (mail.money as f64, 0, mail.days_left, Val::Nil).into_stack(s)?;
        (false, false, false, true).into_stack(s)?;
        false.into_stack(s)?;
        Ok(13)
    })?;
    state.register_function("GetInboxText", |s| {
        let Some(mail) = message(s)? else {
            return Ok(0);
        };
        (mail.body, 0).into_stack(s)
    })
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_SecureTransfer",
        &[
            ("AcceptTrade", accept_trade),
            ("Cancel", cancel),
            ("CompleteHousingPurchase", complete_housing_purchase),
            ("CompleteHousingVCPurchase", complete_housing_vc_purchase),
            ("GetHousingPurchaseCost", get_housing_purchase_cost),
            ("GetHousingPurchaseQuantity", get_housing_purchase_quantity),
            (
                "GetHousingVCPurchaseProductID",
                get_housing_vc_purchase_product_id,
            ),
            ("GetTradePartner", get_trade_partner),
            ("SendMail", send_mail),
            (
                "ShouldShowTradeOfferWarning",
                should_show_trade_offer_warning,
            ),
        ],
    )?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Mainline {
        super::register_namespace(
            state,
            "C_SecureTransfer",
            &[("GetMailInfo", get_mail_send_info)],
        )
    } else {
        super::register_namespace(
            state,
            "C_SecureTransfer",
            &[
                ("GetMailSendInfo", get_mail_send_info),
                ("GetMailReceiveInfo", get_mail_receive_info),
                ("ShouldShowTradeRMTWarning", should_show_trade_rmt_warning),
                ("TakeMailMoney", take_mail_money),
            ],
        )
    }
}
