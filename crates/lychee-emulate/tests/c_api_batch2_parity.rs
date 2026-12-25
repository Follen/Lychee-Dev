use lychee_emulate::{
    AdminAction, AlignmentLevel, BlizzardBootMode, BytecodeCachePolicy, EmulateSession,
    FallbackIntlProvider, FallbackTextMeasurer, NullDataProvider, RuntimeProfile, SessionConfig,
};
use std::{rc::Rc, sync::Arc};

#[allow(dead_code)]
#[path = "support/files.rs"]
mod files;
use files::Files;

fn session_for(channel: &str, interface: u32) -> EmulateSession {
    let profile = RuntimeProfile::from_channel_alias(
        channel,
        "12.1.7",
        71586,
        interface,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("valid channel");
    EmulateSession::with_ports(
        SessionConfig {
            profile,
            ..SessionConfig::default()
        },
        Arc::new(Files::default()),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        Arc::new(FallbackIntlProvider),
        BlizzardBootMode::OfflineMinimal,
        BytecodeCachePolicy::Disabled,
    )
    .expect("session init")
}

#[test]
fn unit_2a_economy_crafting_sockets_bank_mail_behavior() {
    let mut s = session_for("retail", 120107);
    s.fire_startup_events().expect("startup");
    s.apply_actions(&[AdminAction::SetBagSlot {
        bag: 0,
        slot: 1,
        item_id: Some(19019),
        count: 5,
        item_link: None,
        quality: None,
    }])
    .expect("seed bag");

    let out = s
        .eval_addon_lua(
            r#"
            -- C_AuctionHouse full posting, quote, cancel, deposit, time-left lifecycle
            assert(C_AuctionHouse.CalculateCommodityDeposit(19019, 2, 5) == 1000)
            local loc = { bagID = 0, slotIndex = 1 }
            assert(C_AuctionHouse.IsSellItemValid(loc, false) == true)
            assert(C_AuctionHouse.GetAvailablePostCount(loc) == 5)
            local key = C_AuctionHouse.GetItemKeyFromItem(loc)
            assert(key.itemID == 19019)
            local kinfo = C_AuctionHouse.GetItemKeyInfo(key, false)
            assert(type(kinfo) == "table" and kinfo.itemID == 19019)
            C_AuctionHouse.PostCommodity(loc, 2, 3, 5000)
            local owned = C_AuctionHouse.GetOwnedAuctions()
            assert(#owned == 1 and owned[1].quantity == 3)
            assert(C_AuctionHouse.CanCancelAuction(owned[1].auctionID) == true)
            C_AuctionHouse.CancelAuction(owned[1].auctionID)
            assert(#C_AuctionHouse.GetOwnedAuctions() == 0)
            C_AuctionHouse.StartCommoditiesPurchase(19019, 2)
            assert(C_AuctionHouse.GetQuoteDurationRemaining() > 0)
            C_AuctionHouse.ConfirmCommoditiesPurchase(19019, 2)
            assert(C_AuctionHouse.GetQuoteDurationRemaining() == 0)
            local lo, hi = C_AuctionHouse.GetTimeLeftBandInfo(1)
            assert(lo == 1800 and hi == 7200)

            -- C_TradeSkillUI stateful filters + tracking + profession info
            assert(C_TradeSkillUI.GetTradeSkillDisplayName(171) == "Alchemy")
            assert(C_TradeSkillUI.OpenTradeSkill(171) == true)
            assert(C_TradeSkillUI.GetBaseProfessionInfo().professionID == 171)
            C_TradeSkillUI.SetShowLearned(true)
            assert(C_TradeSkillUI.GetShowLearned() == true)
            C_TradeSkillUI.SetRecipeTracked(1234, true, false)
            assert(C_TradeSkillUI.IsRecipeTracked(1234, false) == true)
            assert(#C_TradeSkillUI.GetRecipesTracked(false) == 1)
            C_TradeSkillUI.CloseTradeSkill()

            -- C_CraftingOrders stateful favorites + place/claim/fulfill lifecycle
            C_CraftingOrders.SetCustomerOptionFavorited(777, true)
            assert(C_CraftingOrders.IsCustomerOptionFavorited(777) == true)
            assert(C_CraftingOrders.GetNumFavoriteCustomerOptions() == 1)
            C_CraftingOrders.PlaceNewOrder({})
            local orders = C_CraftingOrders.GetMyOrders()
            assert(#orders == 1)
            C_CraftingOrders.ClaimOrder(orders[1].orderID, 1)
            assert(C_CraftingOrders.GetClaimedOrder().orderID == orders[1].orderID)
            C_CraftingOrders.FulfillOrder(orders[1].orderID, "done", 1)
            assert(C_CraftingOrders.GetClaimedOrder() == nil)

            -- C_ItemSocketInfo + C_Bank + C_Mail + C_MerchantFrame
            assert(C_ItemSocketInfo.GetNumSockets() == 0)
            assert(#C_Bank.FetchViewableBankTypes() == 2)
            local canCheck, sec = C_Mail.CanCheckInbox()
            assert(canCheck == true and sec == 0)
            assert(C_MerchantFrame.IsSellAllJunkEnabled() == true)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}
