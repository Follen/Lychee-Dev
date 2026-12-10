// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_quest_offer, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
/// Snapshot of the currently selected quest dialog and its requirements.
#[derive(Default)]
pub struct Offer {
    pub quest_id: i32,
    pub hide_required_items: bool,
    pub currencies: Vec<RequiredCurrency>,
    pub reputation_rewards: Option<Vec<(i32, i32)>>,
}
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequiredCurrency {
    pub texture: u32,
    pub name: String,
    #[serde(rename = "currencyID")]
    pub currency_id: u32,
    pub quality: u32,
    pub required_amount: u32,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_QuestOffer",
        &[
            ("GetHideRequiredItems", |s| {
                let hide = sim(s)?
                    .gameplay
                    .quest_offer
                    .as_ref()
                    .is_some_and(|o| o.hide_required_items);
                hide.into_stack(s)
            }),
            ("GetQuestRequiredCurrencyInfo", |s| {
                let index = Option::<u32>::from_stack(s, 1)?.and_then(|i| i.checked_sub(1));
                let sim = sim(s)?;
                let row = sim
                    .gameplay
                    .quest_offer
                    .as_ref()
                    .and_then(|o| o.currencies.get(index? as usize))
                    .map(|r| serde_json::json!(r));
                drop(sim);
                if let Some(row) = row {
                    json_to_lua_value(s, row).into_stack(s)
                } else {
                    Ok(0)
                }
            }),
            ("GetQuestOfferMajorFactionReputationRewards", |s| {
                let sim = sim(s)?;
                let Some(rows) = sim
                    .gameplay
                    .quest_offer
                    .as_ref()
                    .and_then(|o| o.reputation_rewards.as_ref())
                else {
                    return Ok(0);
                };
                let values = rows
                    .iter()
                    .map(|(id, amount)| serde_json::json!({"factionID":id,"rewardAmount":amount}))
                    .collect();
                drop(sim);
                json_to_lua_value(s, serde_json::Value::Array(values)).into_stack(s)
            }),
        ],
    )
}
