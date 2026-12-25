//! Automated 12-client API parity & PTR-isolation regression gate.
//!
//! Verifies all 6 product families and all 12 channels independently:
//! - Shared cross-client namespaces are exposed and functional on every channel.
//! - PTR2 (`12.2.0`) APIs do not leak into Retail (`12.1.7`).
//! - Forever-PTR (`1.60.2`) APIs do not leak into Forever (`1.60.1`).
//! - Deprecated Forever-PTR APIs (`C_Bank.ShouldUsePlayerBagsInBank`) are absent on Forever-PTR.

use lychee_emulate::{AlignmentLevel, EmulateSession, RuntimeProfile, SessionConfig};

const ALL_12_CHANNELS: &[(&str, &str, u32, u32, bool, bool)] = &[
    // (alias, version, build, interface, is_ptr, is_beta)
    ("retail", "12.1.7.71586", 71586, 120107, false, false),
    ("ptr", "12.1.7.71238", 71238, 120107, true, false),
    ("ptr2", "12.2.0.71601", 71601, 120200, true, false),
    ("beta", "12.0.1.66220", 66220, 120001, false, true),
    ("classic", "5.5.4.71317", 71317, 50504, false, false),
    ("classic-ptr", "5.5.4.67849", 67849, 50504, true, false),
    ("classic-era", "1.15.9.71313", 71313, 11509, false, false),
    ("classic-era-ptr", "2.5.6.71321", 71321, 20506, true, false),
    ("anniversary", "2.5.6.71321", 71321, 20506, false, false),
    ("titan", "3.80.2.71312", 71312, 38002, false, false),
    ("forever", "1.60.1.71619", 71619, 16001, false, false),
    ("forever-ptr", "1.60.2.71567", 71567, 16002, true, false),
];

fn boot(alias: &str, version: &str, build: u32, iface: u32) -> EmulateSession {
    let profile = RuntimeProfile::from_channel_alias(
        alias,
        version,
        build,
        iface,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("valid channel");
    let mut session = EmulateSession::new(
        SessionConfig {
            profile,
            ..Default::default()
        },
        None,
        None,
    )
    .expect("session created");
    session.fire_startup_events().expect("startup events");
    session
}

#[test]
fn all_12_channels_expose_shared_namespaces_and_identity_flags() {
    for &(alias, ver, build, iface, is_ptr, is_beta) in ALL_12_CHANNELS {
        let mut s = boot(alias, ver, build, iface);
        let out = s
            .eval_addon_lua(
                r#"
                assert(type(IsTestBuild) == "function")
                assert(type(IsPublicTestClient) == "function")
                assert(type(IsPublicBuild) == "function")
                assert(type(IsBetaBuild) == "function")
                assert(IsPublicBuild() == true)

                -- Shared namespaces documented across all 12 channels.
                for _, ns in ipairs({
                    "C_Log", "C_DeathRecap", "C_CooldownViewer", "C_NamePlateManager",
                    "C_KeyBindings", "C_CombatText", "C_ToyBoxInfo", "C_PlayerInteractionManager",
                    "C_Cursor", "C_AccountInfo", "C_BarberShop", "C_DurationUtil", "C_WowTokenUI"
                }) do
                    assert(type(_G[ns]) == "table", "missing namespace " .. ns)
                end
                assert(type(C_WowTokenUI.StartTokenSell) == "function")
                local d = C_DurationUtil.CreateDuration()
                assert(d ~= nil)
                return tostring(IsPublicTestClient()) .. ":" .. tostring(IsBetaBuild())
                "#,
            )
            .unwrap_or_else(|e| panic!("channel {alias} failed: {e}"));
        assert_eq!(out, format!("{is_ptr}:{is_beta}"), "channel {alias}");
    }
}

#[test]
fn retail_ptr_ptr2_beta_isolation() {
    let mut retail = boot("retail", "12.1.7.71586", 71586, 120107);
    let mut ptr = boot("ptr", "12.1.7.71238", 71238, 120107);
    let mut ptr2 = boot("ptr2", "12.2.0.71601", 71601, 120200);
    let mut beta = boot("beta", "12.0.1.66220", 66220, 120001);

    // Retail 12.1.7 must NOT leak PTR2 12.2.0-only APIs.
    let retail_check = retail
        .eval_addon_lua(
            r#"
            assert(GetGameFamily() == "mainline" and GetGameType() == "standard")
            assert(type(C_PaperDollInfo.CursorCanGoInSlot) == "function")
            assert(C_PaperDollInfo.CanCursorCanGoInSlot == nil)
            assert(secureget == nil)
            assert(GetNumBossTokens == nil)
            assert(C_GameRules.IsHonorSystemEnabled == nil)
            assert(C_ChatInfo.IsSendableAddonMessageType == nil)
            local eb = CreateFrame("EditBox")
            assert(eb.IsReadOnly == nil)
            assert(eb.Signal == nil)
            return "ok"
            "#,
        )
        .expect("retail isolation");
    assert_eq!(retail_check, "ok");

    // PTR 12.1.7 has IsPublicTestClient=true, CursorCanGoInSlot, BuyStableSlot, GetForeverExperiencePreset.
    let ptr_check = ptr
        .eval_addon_lua(
            r#"
            assert(IsPublicTestClient() == true and IsBetaBuild() == false)
            assert(type(C_PaperDollInfo.CursorCanGoInSlot) == "function")
            assert(type(C_StableInfo.BuyStableSlot) == "function")
            assert(type(C_GameRules.GetForeverExperiencePreset) == "function")
            assert(C_WowTokenUI.ShouldDisplayInAuctionHouse() == true)
            return "ok"
            "#,
        )
        .expect("ptr check");
    assert_eq!(ptr_check, "ok");

    // PTR2 12.2.0 exposes 12.2.0 globals, C APIs, and widget methods.
    let ptr2_check = ptr2
        .eval_addon_lua(
            r#"
            assert(GetNumBossTokens() == 8)
            assert(C_ChatInfo.IsSendableAddonMessageType("RAID") == true)
            assert(C_ChatInfo.IsSendableAddonMessageType("NOT_A_CHANNEL") == false)
            assert(C_GameRules.IsHonorSystemEnabled() == true)

            -- Real 12.2.0 Enum.SecretCapability bitmask propagation & all vs any checks.
            local SC = Enum.SecretCapability
            assert(SC.Scalar == 2 and SC.Index == 4 and SC.Format == 8 and SC.Toggle == 16 and SC.Color == 32 and SC.Asset == 64)
            -- Non-secret values return false for both hasallsecretcaps and hasanysecretcaps.
            assert(hasallsecretcaps(123, SC.Scalar) == false)
            assert(hasanysecretcaps(123, SC.Scalar) == false)

            -- Type-valid subset: number keeps Scalar|Format, drops Toggle; string keeps Format, drops Scalar|Toggle; bool keeps Toggle, drops Scalar.
            local sNum, sStr, sBool = secretwrapwithcaps(SC.Scalar + SC.Format + SC.Toggle, 42, "hi", true)
            assert(issecretvalue(sNum) and issecretvalue(sStr) and issecretvalue(sBool))
            assert(hasallsecretcaps(sNum, SC.Scalar + SC.Format) == true)
            assert(hasallsecretcaps(sNum, SC.Scalar + SC.Toggle) == false)
            assert(hasanysecretcaps(sNum, SC.Scalar + SC.Toggle) == true)
            assert(hasanysecretcaps(sNum, SC.Toggle) == false)

            assert(hasallsecretcaps(sStr, SC.Format) == true)
            assert(hasanysecretcaps(sStr, SC.Scalar + SC.Toggle) == false)

            assert(hasallsecretcaps(sBool, SC.Toggle) == true)
            assert(hasanysecretcaps(sBool, SC.Scalar + SC.Format) == false)

            -- Already-secret values are returned unchanged (do not gain new caps).
            local sNumAgain = secretwrapwithcaps(SC.Color, sNum)
            assert(hasanysecretcaps(sNumAgain, SC.Color) == false)
            assert(hasallsecretcaps(sNumAgain, SC.Scalar) == true)

            -- Real secureget taint barrier: reading a tainted slot directly taints the caller,
            -- whereas secureget(t, "k") reads the value while keeping issecure() == true.
            local shared = {}
            local function taintWrite()
                forceinsecure()
                shared.tainted = 42
            end
            securecallfunction(taintWrite)
            assert(issecure() == true)
            local safeVal = secureget(shared, "tainted")
            assert(safeVal == 42 and issecure() == true, "secureget must not leak slot taint")

            local leakedTaint = nil
            securecallfunction(function()
                local _ = shared.tainted
                leakedTaint = issecure()
            end)
            assert(leakedTaint == false, "direct table read must taint caller for contrast")

            assert(UnitHasIncomingResurrection("player") == false)
            assert(UnitPredictedPowerCost("player") == 0)

            local eb = CreateFrame("EditBox")
            assert(eb:IsReadOnly() == false)
            eb:SetReadOnly(true)
            assert(eb:IsReadOnly() == true)

            local tex = eb:CreateTexture()
            assert(tex:GetTextureSliceShrinkMode() == 0)
            tex:SetTextureSliceShrinkMode(1)
            assert(tex:GetTextureSliceShrinkMode() == 1)

            local gotSignal = nil
            eb:SetScript("OnSignal", function(_, arg) gotSignal = arg end)
            eb:Signal("ping")
            assert(gotSignal == "ping")
            return "ok"
            "#,
        )
        .expect("ptr2 check");
    assert_eq!(ptr2_check, "ok");

    // Beta 12.0.1 exposes CanCursorCanGoInSlot (not CursorCanGoInSlot).
    let beta_check = beta
        .eval_addon_lua(
            r#"
            assert(IsBetaBuild() == true and IsPublicTestClient() == false)
            assert(type(C_PaperDollInfo.CanCursorCanGoInSlot) == "function")
            assert(C_PaperDollInfo.CursorCanGoInSlot == nil)
            return "ok"
            "#,
        )
        .expect("beta check");
    assert_eq!(beta_check, "ok");
}

#[test]
fn forever_and_forever_ptr_isolation() {
    let mut forever = boot("forever", "1.60.1.71619", 71619, 16001);
    let mut fptr = boot("forever-ptr", "1.60.2.71567", 71567, 16002);

    // Forever 1.60.1 must NOT leak 1.60.2-only APIs and keeps ShouldUsePlayerBagsInBank.
    let f_check = forever
        .eval_addon_lua(
            r#"
            assert(IsPublicTestClient() == false)
            assert(GetGameFamily == nil and GetGameType == nil)
            assert(C_DuelInfo == nil)
            assert(C_MawBuffs.GetMawBuff == nil)
            assert(C_ChatInfo.IsSendableAddonMessageType == nil)
            assert(C_GameRules.IsHonorSystemEnabled == nil)
            assert(C_NameUtil.GetMaskedNameNumber == nil)
            assert(C_PlayerInfo.IsUnitSelfFound == nil)
            assert(type(C_Bank.ShouldUsePlayerBagsInBank) == "function")
            local f = CreateFrame("Frame")
            assert(f.Signal == nil)
            return "ok"
            "#,
        )
        .expect("forever isolation");
    assert_eq!(f_check, "ok");

    // Forever-PTR 1.60.2 exposes all 16 new C APIs + GetGameFamily/GetGameType + Region:Signal,
    // and removes C_Bank.ShouldUsePlayerBagsInBank.
    let fp_check = fptr
        .eval_addon_lua(
            r#"
            assert(IsTestBuild() == true and IsPublicTestClient() == true and IsBetaBuild() == false)
            assert(GetGameFamily() == "mainline" and GetGameType() == "camelot")
            assert(C_Bank.ShouldUsePlayerBagsInBank == nil)

            assert(C_ChatInfo.IsSendableAddonMessageType("PARTY") == true)
            assert(C_DuelInfo.GetDuelerInfo() == nil)
            assert(C_GameRules.IsHonorSystemEnabled() == true)
            assert(type(C_KeyBindings.SetOverrideBindingSignal) == "function")
            assert(C_LegacySystem.GetCurrentLegacyPoints() == 0)
            assert(type(C_LegacySystem.GetLegacyRewardTrackData()) == "table")
            assert(type(C_LegacySystem.GetLegacyRewardTrackLevels()) == "table")
            assert(type(C_LegacySystem.GetLegacyRewardTrackRewardsForLevel(1)) == "table")
            assert(C_MawBuffs.HasAnyMawBuffs() == false)
            assert(C_MawBuffs.GetMawBuff(1) == nil)
            assert(C_NameUtil.GetMaskedNameNumber("Player-1-0001") == nil)
            assert(C_PlayerInfo.IsUnitSelfFound("player") == false)
            assert(C_Texture.GetBestTitleIconVersion(1, 1) == 1)
            assert(C_TooltipInfo.GetMawBuff(1) == nil)
            assert(C_VoiceChat.IsPartyLeaderInVoiceChat() == false)
            assert(C_VoiceChat.TryUseHeadsetIcon() == false)

            local f = CreateFrame("Frame")
            local sig = nil
            f:SetScript("OnSignal", function(_, a) sig = a end)
            f:Signal("forever-ptr-ok")
            assert(sig == "forever-ptr-ok")
            return "ok"
            "#,
        )
        .expect("forever-ptr check");
    assert_eq!(fp_check, "ok");
}
