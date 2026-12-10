// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/account_store.rs, GPL-3.0-only).
use super::bindings::LuaValue;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug)]
pub struct AccountStoreItemInfo {
    pub id: i64,
    pub status: i64,
    pub mode: i64,
    pub currency_id: i64,
    pub flags: i64,
    pub custom_ui_model_scene_id: Option<i64>,
    pub name: String,
    pub description: Option<String>,
    pub price: i64,
    pub nonrefundable: bool,
    pub creature_display_id: Option<i64>,
    pub transmog_set_id: Option<i64>,
    pub display_icon: Option<i64>,
    pub refund_seconds_remaining: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct AccountStoreCategoryInfo {
    pub id: i64,
    pub name: String,
    pub category_type: i64,
    pub icon: i64,
}

#[derive(Clone, Debug)]
pub struct AccountStoreCurrencyInfo {
    pub id: i64,
    pub amount: i64,
    pub max_quantity: Option<i64>,
    pub name: String,
    pub icon: i64,
}

impl LuaValue for &AccountStoreCategoryInfo {
    fn lua_value(self, state: &mut LuaState) -> Val {
        lua_obj!(state, {
            "id" => self.id,
            "name" => &self.name,
            "type" => self.category_type,
            "icon" => self.icon,
        })
    }
}

impl LuaValue for &AccountStoreItemInfo {
    fn lua_value(self, state: &mut LuaState) -> Val {
        let table = lua_obj!(state, {
            "id" => self.id,
            "status" => self.status,
            "mode" => self.mode,
            "currencyID" => self.currency_id,
            "flags" => self.flags,
            "name" => &self.name,
            "price" => self.price,
            "nonrefundable" => self.nonrefundable,
        });
        lua_fields!(state, table, optional table_set; {
            "customUIModelSceneID" => self.custom_ui_model_scene_id,
            "description" => self.description.as_deref(),
            "creatureDisplayID" => self.creature_display_id,
            "transmogSetID" => self.transmog_set_id,
            "displayIcon" => self.display_icon,
            "refundSecondsRemaining" => self.refund_seconds_remaining,
        });
        table
    }
}

impl LuaValue for &AccountStoreCurrencyInfo {
    fn lua_value(self, state: &mut LuaState) -> Val {
        let table = lua_obj!(state, { "id" => self.id, "amount" => self.amount });
        lua_fields!(state, table, optional table_set; { "maxQuantity" => self.max_quantity });
        lua_fields!(state, table, { "name" => &self.name, "icon" => self.icon });
        table
    }
}

fn categories(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = sim(state)?
        .gameplay
        .account_store_categories
        .keys()
        .copied()
        .collect();
    lua_values!(state, lua_array!(state, id in ids => Val::Num(id as f64)))
}

c_ns_fns! { install, "C_AccountStore";
    "BeginPurchase" => sim_edit!(|host, id: i64| {
        host.gameplay.last_account_store_purchase_request = Some(id);
        host.gameplay.account_store_begin_purchase_succeeds
    }),
    "RefundItem" => sim_edit!(|host, id: i64| {
        host.gameplay.last_account_store_refund_request = Some(id);
        host.gameplay.account_store_refund_succeeds
    }),
    "GetCategories" => categories,
    "GetCategoryItems" => lua_get!(|state, id: i64| {
        let items = sim(state)?.gameplay.account_store_category_items.get(&id).cloned().unwrap_or_default();
        lua_array!(state, item in items => Val::Num(item as f64))
    }),
    "GetCurrencyAvailable" => sim_get!(|host, id: i64| {
        host.gameplay.account_store_currency_info.get(&id).map_or(0, |row| row.amount)
    }),
    "GetCurrencyIDForStore" => sim_get!(|host, id: i64| host.gameplay.account_store_currency_for_store.get(&id).copied()),
    "GetCategoryInfo" => sim_lookup!(i64 => account_store_categories),
    "GetCurrencyInfo" => sim_lookup!(i64 => account_store_currency_info),
    "GetItemInfo" => sim_lookup!(i64 => account_store_items),
    "GetStoreFrontState" => sim_get!(|host, id: i64| {
        host.gameplay.account_store_storefront_state.get(&id).copied().unwrap_or(0)
    }),
    "RequestStoreFrontInfoUpdate" => sim_set!(|host, id: i64| {
        host.gameplay.last_account_store_storefront_info_request = Some(id)
    }),
}
