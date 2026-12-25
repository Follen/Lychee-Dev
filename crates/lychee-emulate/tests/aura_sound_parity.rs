use lychee_emulate::world::GroupMemberSpec;
use lychee_emulate::{
    AdminAction, AlignmentLevel, EmulateSession, RuntimeProfile, SessionConfig, SoundSource,
};

fn boot(channel: &str, version: &str, build: u32, iface: u32) -> EmulateSession {
    let profile = RuntimeProfile::from_channel_alias(
        channel,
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
fn aura_sound_raid_throttle_secret_combat_remove_and_zone_clear() {
    let mut session = boot("retail", "12.1.7.71586", 71586, 120107);

    // Seed raid roster: player (TANK), raid2 (TANK), raid3 (DAMAGER).
    session
        .apply_actions(&[AdminAction::SetGroup {
            is_raid: true,
            leader: Some("player".into()),
            members: vec![
                GroupMemberSpec {
                    unit: "player".into(),
                    name: "MainTank".into(),
                    class_file: "PALADIN".into(),
                    level: 80,
                    role: Some("TANK".into()),
                    online: true,
                    health: None,
                    max_health: None,
                },
                GroupMemberSpec {
                    unit: "raid2".into(),
                    name: "Offtank".into(),
                    class_file: "WARRIOR".into(),
                    level: 80,
                    role: Some("TANK".into()),
                    online: true,
                    health: None,
                    max_health: None,
                },
                GroupMemberSpec {
                    unit: "raid3".into(),
                    name: "Blaster".into(),
                    class_file: "MAGE".into(),
                    level: 80,
                    role: Some("DAMAGER".into()),
                    online: true,
                    health: None,
                    max_health: None,
                },
            ],
        }])
        .expect("seed raid");

    // Verify Enum.UnitAuraSoundTrigger, invalid throttle rejection, and valid registrations.
    let reg_result = session
        .eval_addon_lua(
            r#"
            assert(Enum.UnitAuraSoundTrigger.Added == 0)
            assert(Enum.UnitAuraSoundTrigger.ApplicationsIncreased == 1)
            assert(Enum.UnitAuraSoundTrigger.Removed == 2)

            -- Invalid throttleSeconds outside [0, 5] must be rejected with nil.
            assert(C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "player", spellID = 400001, soundFileName = "A.ogg", throttleSeconds = -0.1
            }) == nil)
            assert(C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "player", spellID = 400001, soundFileName = "A.ogg", throttleSeconds = 5.01
            }) == nil)

            _G.ID_PLAYER_ADD = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "player", spellID = 400001, soundFileName = "A.ogg", outputChannel = "Master", throttleSeconds = 5
            })
            _G.ID_PLAYER_STACK = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.ApplicationsIncreased, {
                unitToken = "player", spellID = 400001, soundFileName = "A_stack.ogg", throttleSeconds = 0
            })
            _G.ID_PLAYER_REM = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Removed, {
                unitToken = "player", spellID = 400001, soundFileName = "A_rem.ogg", throttleSeconds = 0
            })
            _G.ID_RAID2 = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "raid2", spellID = 400001, soundFileName = "B.ogg", throttleSeconds = 5
            })
            _G.ID_RAID3 = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "raid3", spellID = 400001, soundFileName = "B.ogg", throttleSeconds = 5
            })
            assert(type(_G.ID_PLAYER_ADD) == "number")
            assert(type(_G.ID_RAID2) == "number")
            assert(type(_G.ID_RAID3) == "number")

            -- Also play a regular Lua sound so we verify source distinction.
            PlaySoundFile("lua_ping.ogg", "SFX")
            return _G.ID_PLAYER_ADD .. "," .. _G.ID_RAID2 .. "," .. _G.ID_RAID3
            "#,
        )
        .expect("register aura sounds");
    assert_eq!(reg_result, "1,4,5");

    // 1. Trigger Added on player (t = 0.00s) -> fires A.ogg.
    // 2. Apply same spell again on player with stacks 1 -> 2 -> triggers ApplicationsIncreased (A_stack.ogg).
    // 3. Remove aura from player -> triggers Removed (A_rem.ogg).
    // 4. Advance 4.99s -> re-apply on player -> MUST be throttled!
    // 5. Advance 0.01s (total 5.00s) -> remove & re-apply on player -> MUST fire A.ogg again!
    session
        .apply_actions(&[
            AdminAction::ApplyAura {
                unit: "player".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec!["spellId".into(), "name".into(), "applications".into()],
            },
            AdminAction::ApplyAura {
                unit: "player".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 2,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec!["spellId".into(), "name".into(), "applications".into()],
            },
            AdminAction::RemoveAura {
                unit: "player".into(),
                aura_instance_id: None,
                spell_id: Some(400001),
            },
            AdminAction::StepClock {
                delta_us: 4_990_000,
            },
            AdminAction::ApplyAura {
                unit: "player".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec!["spellId".into()],
            },
            AdminAction::RemoveAura {
                unit: "player".into(),
                aura_instance_id: None,
                spell_id: Some(400001),
            },
            AdminAction::StepClock { delta_us: 10_000 },
            AdminAction::ApplyAura {
                unit: "player".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec!["spellId".into()],
            },
        ])
        .expect("player aura sequence");

    // Verify raid2 and raid3 trigger B.ogg independently, while non-matching unit does not.
    session
        .apply_actions(&[
            AdminAction::ApplyAura {
                unit: "raid2".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec!["spellId".into()],
            },
            AdminAction::ApplyAura {
                unit: "raid3".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec![],
            },
            AdminAction::ApplyAura {
                unit: "raid4".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec![],
            },
        ])
        .expect("raid aura sequence");

    let log = session.sound_log();
    let lua_sounds: Vec<_> = log
        .iter()
        .filter(|r| r.source == SoundSource::Lua)
        .collect();
    assert_eq!(lua_sounds.len(), 1);
    assert_eq!(lua_sounds[0].file.as_deref(), Some("lua_ping.ogg"));

    let aura_sounds: Vec<_> = log
        .iter()
        .filter(|r| r.source == SoundSource::AuraSound)
        .collect();
    let summary: Vec<(&str, &str, &str)> = aura_sounds
        .iter()
        .map(|r| {
            (
                r.unit_token.as_deref().unwrap_or(""),
                r.trigger.as_deref().unwrap_or(""),
                r.file.as_deref().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            ("player", "added", "A.ogg"),
            ("player", "applications_increased", "A_stack.ogg"),
            ("player", "removed", "A_rem.ogg"),
            ("player", "removed", "A_rem.ogg"),
            ("player", "added", "A.ogg"),
            ("raid2", "added", "B.ogg"),
            ("raid3", "added", "B.ogg"),
        ]
    );

    // Combat lockdown blocks AddAuraSound (returns nil) while RemoveAuraSound still works.
    session
        .apply_actions(&[AdminAction::SetCombat { in_combat: true }])
        .expect("enter combat");
    let combat_check = session
        .eval_addon_lua(
            r#"
            local blocked = C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "player", spellID = 400002, soundFileName = "C.ogg", throttleSeconds = 1
            })
            assert(blocked == nil, "AddAuraSound must return nil in combat")
            C_UnitAuras.RemoveAuraSound(_G.ID_RAID2)
            return "ok"
            "#,
        )
        .expect("combat restriction check");
    assert_eq!(combat_check, "ok");

    // Encounter restriction also blocks AddAuraSound even out of combat.
    session
        .apply_actions(&[
            AdminAction::SetCombat { in_combat: false },
            AdminAction::SetEncounter {
                active: true,
                encounter_id: 2902,
                encounter_name: "Boss".into(),
                difficulty_id: 16,
                group_size: 20,
                success: false,
            },
        ])
        .expect("start encounter");
    let enc_check = session
        .eval_addon_lua(
            r#"
            assert(C_UnitAuras.AddAuraSound(Enum.UnitAuraSoundTrigger.Added, {
                unitToken = "player", spellID = 400002, soundFileName = "C.ogg"
            }) == nil)
            return "ok"
            "#,
        )
        .expect("encounter restriction check");
    assert_eq!(enc_check, "ok");

    // Removed handle (raid2) no longer fires even after 6s; remaining handle clears on SetZone.
    let count_before_removed = session.sound_log().len();
    session
        .apply_actions(&[
            AdminAction::StepClock {
                delta_us: 6_000_000,
            },
            AdminAction::ClearAuras {
                unit: "raid2".into(),
            },
            AdminAction::ApplyAura {
                unit: "raid2".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec![],
            },
        ])
        .expect("reapply raid2 after remove");
    assert_eq!(
        session.sound_log().len(),
        count_before_removed,
        "removed aura sound handle must not fire"
    );

    // Verify A_Admin probe exposes sounds and active aura_sounds_count.
    let probe = session
        .probe_restricted_lua("A_Admin.aura_sounds_count .. ':' .. #A_Admin.sounds")
        .expect("admin probe");
    assert_eq!(probe, "4:8");

    // Switching map/zone clears all registered aura sound handles.
    session
        .apply_actions(&[
            AdminAction::SetZone {
                zone_name: "Nerub-ar Palace".into(),
                subzone_name: None,
                map_id: Some(2291),
                x: None,
                y: None,
                pvp_territory: None,
            },
            AdminAction::ClearAuras {
                unit: "raid3".into(),
            },
            AdminAction::ApplyAura {
                unit: "raid3".into(),
                spell_id: 400001,
                name: "Tank Buster".into(),
                applications: 1,
                duration_sec: 10.0,
                is_helpful: false,
                secret_fields: vec![],
            },
        ])
        .expect("zone change clears aura sounds");
    assert_eq!(
        session.sound_log().len(),
        count_before_removed,
        "zone change must clear registered aura sounds"
    );
    let after_zone = session
        .probe_restricted_lua("tostring(A_Admin.aura_sounds_count)")
        .expect("admin probe after zone");
    assert_eq!(after_zone, "0");
}

#[test]
fn aura_sound_channel_gating_matches_blizzard_docs() {
    for (ch, ver, build, iface, expected) in [
        ("retail", "12.1.7.71586", 71586, 120107, true),
        ("ptr", "12.1.7.71238", 71238, 120107, true),
        ("ptr2", "12.2.0.71601", 71601, 120200, true),
        ("forever", "1.60.1.71619", 71619, 16001, true),
        ("forever-ptr", "1.60.2.71567", 71567, 16002, true),
        ("classic", "5.5.4.71317", 71317, 50504, false),
        ("classic-era", "1.15.9.71313", 71313, 11509, false),
    ] {
        let mut s = boot(ch, ver, build, iface);
        let has = s
            .eval_addon_lua("return tostring(type(C_UnitAuras.AddAuraSound) == 'function')")
            .expect("eval");
        assert_eq!(has, expected.to_string(), "channel {ch}");
    }
}
