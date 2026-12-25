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
                + ch_base.counts.restricted
                + ch_base.counts.not_applicable
                + ch_base.counts.missing,
            "{channel} baseline counts must sum cleanly"
        );

        let mut s = session_for(channel);
        s.fire_startup_events().expect("startup");

        // Build one Lua verification script checking EVERY documented (ns, fn) in this channel.
        let mut lua = String::with_capacity(64 * 1024);
        lua.push_str("local bad = {}\n");
        for (ns, fns) in &ch_base.namespaces {
            lua.push_str(&format!("do local t = rawget(_G, {ns:?});\n"));
            for (fn_name, status) in fns {
                match status.as_str() {
                    "implemented" | "offline_contract" => {
                        lua.push_str(&format!(
                            "if type(t) ~= 'table' or type(t[{fn_name:?}]) ~= 'function' then bad[#bad+1] = 'missing:{ns}.{fn_name}' end\n"
                        ));
                    }
                    "not_applicable" | "restricted" => {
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
    }
}

#[test]
fn gate_offline_contracts_enforce_combat_restrictions_and_stateful_roundtrip() {
    let mut s = session_for("retail");
    s.fire_startup_events().expect("startup");

    // Out of combat: setter/getter round-trips cleanly.
    let out = s
        .eval_addon_lua(
            r#"
            C_Commentator.SetCameraCollision(true)
            assert(C_Commentator.GetCameraCollision() == true)
            C_Commentator.SetCameraCollision(false)
            assert(C_Commentator.GetCameraCollision() == false)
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
