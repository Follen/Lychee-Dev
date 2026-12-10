// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_catalog_shop_products/categories, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, methods::*, sim},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
#[derive(Clone, Debug, Default)]
pub struct CatalogShopCategoryInfo {
    pub id: i32,
    pub display_name: String,
    pub icon_texture: String,
    pub link_tag: String,
    pub is_disabled: bool,
    pub show_persistent_refund_button: bool,
    pub available: bool,
}

use std::collections::BTreeMap;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreCurrencyInfo {
    #[serde(rename = "regionID")]
    pub region_id: u32,
    pub format_short: String,
    pub format_long: String,
    pub license_accept_text: String,
    pub require_license_accept: bool,
    pub browse_has_star: bool,
    pub hide_browse_notice: bool,
    pub hide_confirmation_browse_notice: bool,
}
#[derive(Default)]
pub struct StoreSnapshot {
    pub shop2_enabled: Option<bool>,
    pub new_product_ids: Vec<u32>,
    pub currency_id: i32,
    pub currency: BTreeMap<i32, StoreCurrencyInfo>,
    pub last_list_error: i32,
    pub failure_code: Option<u32>,
    pub connected: bool,
    pub available: bool,
    pub product_list_ready: bool,
    pub purchase_list_ready: bool,
    pub distribution_list_ready: bool,
    pub region_locked: bool,
    pub purchase_in_progress: bool,
    pub purchase_list_requests: u64,
}
fn check_access(s: &LuaState) -> bool {
    lychee_lua_vm::api::state_is_secure(s)
}
fn read_flag(s: &mut LuaState, select: fn(&StoreSnapshot) -> bool) -> LuaResult<u32> {
    if !check_access(s) {
        return Ok(0);
    }
    let flag = select(&sim(s)?.gameplay.store);
    flag.into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_StoreSecure",
        &[
            ("GetFailureInfo", |s| {
                if !check_access(s) {
                    return Ok(0);
                }
                let code = sim(s)?.gameplay.store.failure_code.map(map_failure_code);
                (code, Val::Nil).into_stack(s)
            }),
            ("GetCurrencyID", |s| {
                if !check_access(s) {
                    return Ok(0);
                }
                let id = sim(s)?.gameplay.store.currency_id;
                id.into_stack(s)
            }),
            ("GetLastProductListResponseError", |s| {
                if !check_access(s) {
                    return Ok(0);
                }
                let e = sim(s)?.gameplay.store.last_list_error;
                e.into_stack(s)
            }),
            ("GetCurrencyInfo", |s| {
                if !check_access(s) {
                    return Ok(0);
                }
                let sim = sim(s)?;
                let store = &sim.gameplay.store;
                let info=store.currency.get(&store.currency_id).map(|shared|serde_json::json!({"currencyID":store.currency_id,"sharedData":shared}));
                drop(sim);
                if let Some(info) = info {
                    json_to_lua_value(s, info).into_stack(s)
                } else {
                    Val::Nil.into_stack(s)
                }
            }),
            ("GetPurchaseList", |s| {
                if check_access(s) {
                    let mut state = crate::lua_api::sim_mut(s)?;
                    let store = &mut state.gameplay.store;
                    if store.connected {
                        store.purchase_list_requests =
                            store.purchase_list_requests.saturating_add(1);
                    }
                }
                Ok(0)
            }),
            ("IsAvailable", |s| read_flag(s, |store| store.available)),
            ("HasProductList", |s| {
                read_flag(s, |store| store.product_list_ready)
            }),
            ("HasPurchaseList", |s| {
                read_flag(s, |store| store.purchase_list_ready)
            }),
            ("HasDistributionList", |s| {
                read_flag(s, |store| store.connected && store.distribution_list_ready)
            }),
            ("HasPurchaseInProgress", |s| {
                read_flag(s, |store| store.purchase_in_progress)
            }),
            ("IsRegionLocked", |s| {
                read_flag(s, |store| store.region_locked)
            }),
        ],
    )?;
    crate::c_api::register_namespace(
        s,
        "C_StorePublic",
        &[("IsEnabled", |s| {
            let available = sim(s)?.gameplay.store.available;
            available.into_stack(s)
        })],
    )?;
    crate::c_api::register_namespace(
        s,
        "C_CatalogShop",
        &[
            ("HasNewProducts", |s| {
                let has = !sim(s)?.gameplay.store.new_product_ids.is_empty();
                has.into_stack(s)
            }),
            ("GetNewProducts", |s| {
                let ids = sim(s)?.gameplay.store.new_product_ids.clone();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("IsShop2Enabled", |s| {
                let h = sim(s)?;
                let enabled = h.gameplay.store.shop2_enabled.unwrap_or_else(|| {
                    h.cvars
                        .get(&h.world, &*h.data_provider, "shop2Enabled")
                        .as_deref()
                        .is_some_and(crate::cvars::CVarStorage::bool_value)
                });
                drop(h);
                enabled.into_stack(s)
            }),
            ("GetAvailableCategoryIDs", available_categories),
            ("GetCategoryInfo", category_info),
        ],
    )
}
fn available_categories(s: &mut LuaState) -> LuaResult<u32> {
    let ids = sim(s)?
        .gameplay
        .shop_categories
        .iter()
        .filter(|r| r.available)
        .map(|r| r.id)
        .collect::<Vec<_>>();
    json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
}
fn category_info(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let row = sim(s)?
        .gameplay
        .shop_categories
        .iter()
        .find(|r| r.id == id)
        .cloned();
    if let Some(row) = row {
        push_category(s, &row)
    } else {
        s.push(Val::Nil)
    }
    Ok(1)
}
fn push_category(state: &mut LuaState, input: &CatalogShopCategoryInfo) {
    let row = create_table(state);
    state.push(row);
    table_set_static(state, row, "ID", Val::Num(f64::from(input.id)));
    for (key, text) in [
        ("displayName", &input.display_name),
        ("iconTexture", &input.icon_texture),
        ("linkTag", &input.link_tag),
    ] {
        let value = create_string(state, text);
        table_set_static(state, row, key, value);
    }
    table_set_static(state, row, "isDisabled", Val::Bool(input.is_disabled));
    table_set_static(
        state,
        row,
        "showPersistentRefundButton",
        Val::Bool(input.show_persistent_refund_button),
    );
}

fn map_failure_code(code: u32) -> u32 {
    match code {
        0 => 0,
        1 => 9,
        2 => 2,
        12 => 3,
        13 | 14 => 4,
        25 => 1,
        28 | 29 => 5,
        34 => 8,
        46 => 10,
        47 => 11,
        48 => 12,
        66 => 13,
        _ => 6,
    }
}
