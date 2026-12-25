use lychee_emulate::{
    AdminAction, AlignmentLevel, BlizzardBootMode, BytecodeCachePolicy, EmulateSession,
    FallbackIntlProvider, FallbackTextMeasurer, NullDataProvider, RuntimeProfile, SessionConfig,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::{rc::Rc, sync::Arc};

#[allow(dead_code)]
#[path = "support/files.rs"]
mod files;
use files::Files;

#[derive(Deserialize)]
struct Baseline {
    schema_version: u32,
    channels: BTreeMap<String, ChannelBaseline>,
}

#[derive(Deserialize)]
struct ChannelBaseline {
    counts: BaselineCounts,
    accessible: usize,
    applicable: usize,
    namespaces: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct BaselineCounts {
    documented: usize,
    implemented: usize,
    offline_contract: usize,
    restricted_guarded: usize,
    restricted: usize,
    not_applicable: usize,
    missing: usize,
}

fn session_for(channel: &str) -> EmulateSession {
    let (version, build, interface) = match channel {
        "retail" => ("12.1.7", 71586, 120107),
        "ptr" => ("12.1.7", 71586, 120107),
        "ptr2" => ("12.2.0", 72000, 120200),
        "beta" => ("12.0.5", 66000, 120005),
        "classic" => ("5.5.4", 66000, 50504),
        "classic-ptr" => ("5.5.4", 66000, 50504),
        "classic-era" => ("1.15.9", 66000, 11509),
        "classic-era-ptr" => ("1.15.9", 66000, 11509),
        "anniversary" => ("2.5.6", 66000, 20506),
        "titan" => ("3.80.2", 66000, 38002),
        "forever" => ("1.60.1", 71037, 16001),
        "forever-ptr" => ("1.60.1", 71200, 16001),
        other => panic!("unexpected channel {other}"),
    };
    let profile = RuntimeProfile::from_channel_alias(
        channel,
        version,
        build,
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
fn gate_all_12_channels_match_classified_baseline_without_regression_or_leaks() {
    let raw = include_str!("fixtures/c_api_12client_baseline.json");
    let baseline: Baseline = serde_json::from_str(raw).expect("valid baseline json");
    assert_eq!(baseline.schema_version, 1);
    assert_eq!(baseline.channels.len(), 12, "must cover all 12 channels");

    for (channel, ch_base) in &baseline.channels {
        assert_eq!(
            ch_base.counts.missing, 0,
            "{channel} must have 0 unclassified missing C_* APIs"
        );
        assert_eq!(
            ch_base.accessible, ch_base.applicable,
            "{channel} must cover 100% of applicable C_* APIs"
        );
        assert!(
            ch_base.counts.implemented >= 1200,
            "{channel} native implemented count regressed: {}",
            ch_base.counts.implemented
        );
        assert_eq!(
            ch_base.counts.documented,
            ch_base.counts.implemented
                + ch_base.counts.offline_contract
                + ch_base.counts.restricted_guarded
                + ch_base.counts.restricted
                + ch_base.counts.not_applicable
                + ch_base.counts.missing,
            "{channel} baseline counts must sum cleanly"
        );

        let mut s = session_for(channel);
        let ch_id = s.status().profile.channel;
        s.fire_startup_events().expect("startup");

        // Build one Lua verification script checking EVERY documented (ns, fn) in this channel
        // AND verify strict 0-overlap mutual exclusion between native implementations and offline contracts.
        let mut lua = String::with_capacity(64 * 1024);
        lua.push_str("local bad = {}\n");
        for (ns, fns) in &ch_base.namespaces {
            lua.push_str(&format!("do local t = rawget(_G, {ns:?});\n"));
            for (fn_name, status) in fns {
                let in_offline = lychee_emulate::has_offline_contract(ch_id, ns, fn_name);
                match status.as_str() {
                    "implemented" | "restricted_guarded" => {
                        assert!(
                            !in_offline,
                            "{channel} {ns}.{fn_name} is {status} but still present in offline_contracts/specs.rs"
                        );
                        lua.push_str(&format!(
                            "if type(t) ~= 'table' or type(t[{fn_name:?}]) ~= 'function' then bad[#bad+1] = 'missing:{ns}.{fn_name}' end\n"
                        ));
                    }
                    "offline_contract" => {
                        assert!(
                            in_offline,
                            "{channel} {ns}.{fn_name} is marked offline_contract but absent from offline_contracts/specs.rs"
                        );
                        lua.push_str(&format!(
                            "if type(t) ~= 'table' or type(t[{fn_name:?}]) ~= 'function' then bad[#bad+1] = 'missing:{ns}.{fn_name}' end\n"
                        ));
                    }
                    "not_applicable" | "restricted" => {
                        assert!(
                            !in_offline,
                            "{channel} {ns}.{fn_name} is {status} but present in offline_contracts/specs.rs"
                        );
                        lua.push_str(&format!(
                            "if type(t) == 'table' and type(t[{fn_name:?}]) == 'function' then bad[#bad+1] = 'leaked:{ns}.{fn_name}' end\n"
                        ));
                    }
                    other => panic!("unexpected status {other} for {channel} {ns}.{fn_name}"),
                }
            }
            lua.push_str("end\n");
        }
        lua.push_str("return table.concat(bad, ',')\n");

        let violations = s.eval_addon_lua(&lua).expect("eval coverage gate");
        assert!(
            violations.is_empty(),
            "{channel} coverage gate violations: {violations}"
        );
        let overlaps = s.offline_contract_overlaps();
        assert!(
            overlaps.is_empty(),
            "{channel} has {} offline_contracts overlapping native Rust implementations (remove them from specs.rs): {:?}",
            overlaps.len(),
            &overlaps[..overlaps.len().min(20)]
        );
    }
}

#[test]
fn gate_offline_contracts_enforce_combat_restrictions_and_stateful_roundtrip() {
    let mut s = session_for("retail");
    s.fire_startup_events().expect("startup");

    // Out of combat: setter/getter round-trips cleanly (including 7-arg/7-return SetCamera/GetCamera).
    let out = s
        .eval_addon_lua(
            r#"
            C_Commentator.SetCameraCollision(true)
            assert(C_Commentator.GetCameraCollision() == true)
            C_Commentator.SetCameraCollision(false)
            assert(C_Commentator.GetCameraCollision() == false)
            -- Multi-arg / multi-return round-trip (P2-3)
            C_Commentator.SetCamera(10, 20, 30, 1.5, 0.5, 0.25, 75)
            local x, y, z, yaw, pitch, roll, fov = C_Commentator.GetCamera()
            assert(x == 10 and y == 20 and z == 30 and yaw == 1.5 and pitch == 0.5 and roll == 0.25 and fov == 75,
                "SetCamera/GetCamera must round-trip all 7 values")
            -- Missing required args must not overwrite stored value
            C_Commentator.SetCamera(99)
            local x2 = C_Commentator.GetCamera()
            assert(x2 == 10, "incomplete required args must not clobber stored state")
            return "ok"
            "#,
        )
        .expect("eval ooc");
    assert_eq!(out, "ok");

    // In combat: HasRestrictions=true APIs must refuse execution cleanly.
    s.apply_actions(&[AdminAction::SetCombat { in_combat: true }])
        .expect("enter combat");
    let out_combat = s
        .eval_addon_lua(
            r#"
            assert(InCombatLockdown() == true)
            -- C_PartyInfo.DoCountdown has HasRestrictions = true -> returns false in combat
            assert(C_PartyInfo.DoCountdown(10) == false)
            -- C_ChatInfo.PerformEmote has HasRestrictions = true -> returns false in combat
            assert(C_ChatInfo.PerformEmote("dance") == false)
            return "ok"
            "#,
        )
        .expect("eval combat");
    assert_eq!(out_combat, "ok");
}

#[test]
fn gate_phase10_p2_cross_channel_isolation_and_behavioral_fidelity() {
    // P2-2: Classic-only 0x3f0 methods must NOT leak onto modern channels; AreCVarsLoaded must NOT leak onto classic/beta.
    for modern in ["retail", "ptr", "forever"] {
        let mut s = session_for(modern);
        s.fire_startup_events().expect("startup");
        let leaked = s
            .eval_addon_lua(
                r#"
                local leaks = {}
                local checks = {
                    { C_Container, "GetContainerItemGems" },
                    { C_Container, "IsBagSlotFlagEnabledOnOtherBankBags" },
                    { C_Item, "IsDressableItem" },
                    { C_PlayerInfo, "IsXPUserDisabled" },
                    { C_TradeSkillUI, "GetTradeSkillTexture" },
                    { C_Map, "GetBountySetIDForMap" },
                    { C_QuestLog, "GetQuestInfo" },
                }
                for _, pair in ipairs(checks) do
                    if type(pair[1]) == "table" and pair[1][pair[2]] ~= nil then
                        leaks[#leaks+1] = pair[2]
                    end
                end
                return table.concat(leaks, ",")
                "#,
            )
            .expect("leak check");
        assert!(
            leaked.is_empty(),
            "{modern} leaked Classic-only APIs: {leaked}"
        );
    }
    for non_temp in ["classic", "beta"] {
        let mut s = session_for(non_temp);
        s.fire_startup_events().expect("startup");
        let leaked = s
            .eval_addon_lua("return C_CVar.AreCVarsLoaded == nil and 'ok' or 'leaked'")
            .expect("cvar gate check");
        assert_eq!(leaked, "ok", "{non_temp} leaked C_CVar.AreCVarsLoaded");
    }

    // P2-1, P2-6, P2-7, P2-8, P2-9 behavioral checks on retail.
    let mut s = session_for("retail");
    s.apply_initial_actions(&[
        AdminAction::SetCurrency {
            currency_id: 2032,
            name: Some("Trader's Tender".into()),
            quantity: 500,
            max_quantity: Some(5000),
        },
        AdminAction::SetBagSlot {
            bag: 0,
            slot: 1,
            item_id: Some(6948),
            count: 10,
            item_link: None,
            quality: Some(1),
        },
        AdminAction::SetTraitCurrency {
            currency_id: 1,
            quantity: 10,
            spent: 0,
        },
        AdminAction::SetKnownSpell {
            spell_id: 370543,
            known: true,
            override_spell_id: None,
            spell_bank: 0,
        },
        AdminAction::SetQuestLogEntry {
            quest_id: 80001,
            title: "Test Quest".into(),
            level: 80,
            is_complete: false,
            is_on_map: true,
            is_task: false,
            is_bounty: false,
            is_story: false,
        },
        AdminAction::SetZone {
            zone_name: "Dornogal".into(),
            subzone_name: Some("Forgegrounds".into()),
            map_id: Some(2339),
            x: None,
            y: None,
            pvp_territory: None,
        },
    ])
    .expect("init");
    s.fire_startup_events().expect("startup");

    let res = s
        .eval_addon_lua(
            r#"
            -- C_CVar contract: AreCVarsLoaded on retail, GetCVarBool returns nil for unknown CVar
            assert(C_CVar.AreCVarsLoaded() == true)
            assert(C_CVar.GetCVarBool("nonexistent_cvar_xyz_123") == nil, "unknown CVar must return nil")
            -- P2-1: GetCurrencyListSize reflects real currency count (not shadowed hardcoded 0)
            assert(C_CurrencyInfo.GetCurrencyListSize() == 1, "GetCurrencyListSize must reflect currency list")
            -- P2-1: Forever experience preset setter and getter share storage
            C_GameRules.SetForeverExperiencePresetPostLogin(3)
            assert(C_GameRules.GetForeverExperiencePreset() == 3, "Forever preset getter/setter must share storage")
            -- P2-6: SplitContainerItem + ClearCursor restores stack count without losing items
            C_Container.SplitContainerItem(0, 1, 4)
            assert(C_Container.GetContainerItemInfo(0, 1).stackCount == 6)
            ClearCursor()
            assert(C_Container.GetContainerItemInfo(0, 1).stackCount == 10, "ClearCursor must restore split stack")
            -- P2-7: GetTreeCurrencyInfo isolates staged ranks per config ID
            C_Traits.PurchaseRank(1, 100)
            C_Traits.PurchaseRank(2, 200)
            local c1 = C_Traits.GetTreeCurrencyInfo(1, 1, false)
            assert(c1[1].spent == 1 and c1[1].quantity == 9, "config 1 currency must ignore config 2 staged ranks")
            -- P2-8: OpenWorldMap must not overwrite player's current map
            assert(C_Map.GetBestMapForUnit("player") == 2339)
            C_Map.OpenWorldMap(84)
            assert(C_Map.GetBestMapForUnit("player") == 2339, "OpenWorldMap must not mutate player map")
            -- P2-9: Crafting & quest reward tooltip queries return stateful results
            assert(C_TradeSkillUI.GetCraftableCount(370543) == 1)
            assert(C_TradeSkillUI.GetCraftingOperationInfo(370543).recipeID == 370543)
            local qt = C_TooltipInfo.GetQuestLogItem("reward", 1, 80001)
            assert(qt ~= nil and qt.id == 80001)
            -- 12.x Housing item class (Auctionator) + StatusBar:SetTimerDuration & NumericRuleFormatter (BigWigs)
            assert(C_Item.GetItemClassInfo(20) == "Housing", "Enum.ItemClass.Housing (20) must return Housing")
            local bar = CreateFrame("StatusBar", nil, UIParent)
            local dur = C_DurationUtil.CreateDuration()
            dur:SetTimeFromStart(0, 10)
            bar:SetTimerDuration(dur, 0, 1)
            assert(bar:GetTimerDuration() == dur, "StatusBar:SetTimerDuration must store duration object")
            local fmt = C_StringUtil.CreateNumericRuleFormatter()
            fmt:SetBreakpoints({ { threshold = 0, format = "%.1fs" } })
            assert(fmt:FormatNumber(4.5) == "4.5s", "NumericRuleFormatter must format numbers with breakpoints")
            return "p2_ok"
            "#,
        )
        .expect("p2 check");
    assert_eq!(res, "p2_ok");
}
