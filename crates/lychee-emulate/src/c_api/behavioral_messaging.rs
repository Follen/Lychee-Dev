// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_behavioral_messaging.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::sim_mut;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Clone, Debug)]
pub struct BehavioralMessagingReceipt {
    pub db_id: u32,
    pub open_time_seconds: f64,
    pub read_time_seconds: f64,
}

fn send_notification_receipt(state: &mut LuaState) -> LuaResult<u32> {
    let receipt = BehavioralMessagingReceipt {
        db_id: u32::from_stack(state, 1)?,
        open_time_seconds: f64::from_stack(state, 2)?,
        read_time_seconds: f64::from_stack(state, 3)?,
    };
    sim_mut(state)?
        .gameplay
        .behavioral_messaging_receipts
        .push(receipt);
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_BehavioralMessaging",
        &[("SendNotificationReceipt", send_notification_receipt)],
    )
}
