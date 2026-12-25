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

#[test]
fn unit_2b_runtime_utils_and_globals_behavior() {
    let mut s = session_for("retail", 120107);
    s.fire_startup_events().expect("startup");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_Secrets
            assert(C_Secrets.CanCompareUnitTokens("player", "target") == true)
            assert(C_Secrets.ShouldUnitComparisonBeSecret("player", "target") == false)
            assert(C_Secrets.GetPowerTypeSecrecy(0) == 0)
            assert(C_Secrets.ShouldSpellCooldownBeSecret(133) == false)

            -- C_StringUtil
            assert(C_StringUtil.BreakUpLargeNumbers(1234567) == "1,234,567")
            C_StringUtil.SetEuropeanNumbers(true)
            assert(C_StringUtil.IsEuropeanNumbers() == true)
            assert(C_StringUtil.BreakUpLargeNumbers(1234567) == "1.234.567")
            assert(C_StringUtil.AbbreviateNumbers(1500000) == "1.5M")
            assert(C_StringUtil.CaseAccentInsensitiveParse("Arthas") == "arthas")
            assert(C_StringUtil.LocalizedClassList(false).MAGE == "Mage")

            -- C_GameRules
            assert(C_GameRules.IsStandard() == true)
            assert(C_GameRules.IsClassAllowedForGameMode(8) == true)
            C_GameRules.SetSDHDToggleValue(true, 0)
            assert(C_GameRules.IsSDHDToggleEnabled() == true)
            C_GameRules.SetAlreadyShownOnce(true)
            assert(C_GameRules.ShouldShowGameModeSplashScreen() == false)

            -- C_Intl
            assert(C_Intl.ToUpper("lychee") == "LYCHEE")
            assert(C_Intl.ToTitle("hello world") == "Hello World")
            assert(C_Intl.Length("你好") == 2)
            assert(C_Intl.SelectPlural(1, 0) == "one")
            assert(C_Intl.SelectPlural(5, 0) == "other")
            assert(C_Intl.ParseNumber("1,234.5") == 1234.5)
            assert(C_Intl.GetCurrencyFractionDigits("JPY") == 0)

            -- High-freq globals
            local guid = UnitGUID("player")
            local cname, cfile = UnitClassFromGUID(guid)
            assert(cfile == "MAGE" and cname == "MAGE", "class=" .. tostring(cname) .. "/" .. tostring(cfile) .. " guid=" .. tostring(guid))
            assert(UnitCreatureType("player") == "Humanoid", "ctype=" .. tostring(UnitCreatureType("player")))
            assert(UnitIsInteractable("player") == false)
            assert(UnitIsPlayerControlledOrGroupMember("player") == true)
            assert(UnitIsBossMob("boss1") == true)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_2c_gameplay_systems_behavior() {
    let mut s = session_for("retail", 120107);
    s.fire_startup_events().expect("startup");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_MountJournal filters & summon/dismiss -> IsMounted linkage
            assert(C_MountJournal.IsUsingDefaultFilters() == true)
            C_MountJournal.SetCollectedFilterSetting(1, false)
            assert(C_MountJournal.GetCollectedFilterSetting(1) == false)
            assert(C_MountJournal.IsUsingDefaultFilters() == false)
            C_MountJournal.SetDefaultFilters()
            assert(C_MountJournal.IsUsingDefaultFilters() == true)
            C_MountJournal.SummonByID(460)
            assert(IsMounted() == true)
            C_MountJournal.Dismiss()
            assert(IsMounted() == false)

            -- C_TransmogCollection favorites & tooltip toggle
            C_TransmogCollection.SetIsAppearanceFavorite(900, true)
            assert(C_TransmogCollection.GetIsAppearanceFavorite(900) == true)
            C_TransmogCollection.SetShowMissingSourceInItemTooltips(true)
            assert(C_TransmogCollection.GetShowMissingSourceInItemTooltips() == true)

            -- C_PvP war mode toggle + event
            assert(C_PvP.CanToggleWarMode() == true)
            assert(C_PvP.IsWarModeDesired() == false)
            C_PvP.ToggleWarMode()
            assert(C_PvP.IsWarModeDesired() == true and C_PvP.IsWarModeActive() == true)

            -- C_LFGList apply & cancel
            C_LFGList.ApplyToGroup(42)
            local apps = C_LFGList.GetApplications()
            assert(#apps == 1 and apps[1] == 42)
            C_LFGList.CancelApplication(42)
            assert(#C_LFGList.GetApplications() == 0)

            -- C_MythicPlus & C_ChallengeMode & C_EncounterTimeline
            assert(C_ChallengeMode.IsChallengeModeActive() == false)
            assert(#C_MythicPlus.GetCurrentAffixes() == 0)
            assert(C_EncounterTimeline.HasAnyEvents() == false)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_3_offline_contract_engine_state_and_isolation() {
    let mut s = session_for("retail", 120107);
    s.fire_startup_events().expect("startup");
    let out = s
        .eval_addon_lua(
            r#"
            -- Long-tail namespaces like C_Commentator, C_Housing, C_VoiceChat, C_Garrison are now live & stateful
            assert(type(C_Commentator) == "table" and type(C_Commentator.GetMode) == "function")
            assert(type(C_Commentator.SetCameraCollision) == "function")
            C_Commentator.SetCameraCollision(true)
            assert(C_Commentator.GetCameraCollision() == true)
            C_Commentator.SetCameraCollision(false)
            assert(C_Commentator.GetCameraCollision() == false)

            -- C_HousingDecor, C_CatalogShop, C_ArtifactUI, C_TransmogOutfitInfo available on retail
            assert(type(C_HousingDecor) == "table" and type(C_CatalogShop) == "table")
            assert(type(C_TransmogOutfitInfo) == "table" and type(C_ArtifactUI) == "table")

            -- Forever-only namespace must NOT leak into retail
            assert(C_SwingTimer == nil and C_BlizzCon2026 == nil and C_Reincarnation == nil)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");

    // Verify Classic isolates MODERN namespaces cleanly
    let mut classic = session_for("classic", 50504);
    classic.fire_startup_events().expect("classic startup");
    let out_c = classic
        .eval_addon_lua(
            r#"
            assert(C_Housing == nil and C_HousingDecor == nil and C_AzeriteEssence == nil)
            assert(type(C_Commentator) == "table" and type(C_PvP) == "table")
            return "ok"
            "#,
        )
        .expect("eval classic");
    assert_eq!(out_c, "ok");

    // Verify Forever PTR has forever-only namespaces + modern namespaces
    let mut fp = session_for("forever-ptr", 16001);
    fp.fire_startup_events().expect("fp startup");
    let out_fp = fp
        .eval_addon_lua(
            r#"
            assert(type(C_SwingTimer) == "table" and type(C_Commentator) == "table")
            assert(type(C_TransmogCollection) == "table" and type(C_PvP) == "table")
            return "ok"
            "#,
        )
        .expect("eval fp");
    assert_eq!(out_fp, "ok");
}
