use std::{fs, io, path::Path};

use lychee_emulate::{AdminAction, EmulateSession, SessionConfig, saved_vars::SavedVariables};

fn session() -> EmulateSession {
    EmulateSession::new(SessionConfig::default(), None, None).unwrap()
}

#[test]
fn fresh_sessions_restore_both_scopes_and_omit_unserializable_values() {
    let temp = tempfile::tempdir().unwrap();
    let addon = temp.path().join("Example");
    fs::create_dir(&addon).unwrap();
    fs::write(addon.join("Example.toc"),
        "## Interface: 120107\n## SavedVariables: Account\n## SavedVariablesPerCharacter: Character\ninit.lua\n").unwrap();
    fs::write(
        addon.join("init.lua"),
        r#"
        local f = CreateFrame("Frame")
        f:RegisterEvent("ADDON_LOADED")
        f:SetScript("OnEvent", function(_, _, name)
            if name == "Example" then
                Account = Account or { count = 0 }
                Account.count = Account.count + 1
                LoadedCharacter = Character
            end
        end)
    "#,
    )
    .unwrap();
    let store = temp.path().join("saved");
    let mut first = session();
    assert_eq!(first.load_saved_variables_dir(&store).unwrap(), 0);
    assert!(!store.exists());
    first.load_addon_dir(&addon, None).unwrap();
    first
        .eval_addon_lua("Account.callback=function() end; Account.cycle=Account; Character='first'")
        .unwrap();
    assert_eq!(first.save_saved_variables_dir(&store).unwrap(), 2);
    let account = store.join("Example.lua");
    let char_file = store.join("character/Example.lua");
    // A second link still sees the complete old file after atomic replacement.
    let previous = temp.path().join("previous");
    fs::hard_link(&char_file, &previous).unwrap();
    first.eval_addon_lua("Character='玩家'").unwrap();
    first.save_saved_variables_dir(&store).unwrap();
    assert!(fs::read_to_string(previous).unwrap().contains("first"));
    assert!(!fs::read_to_string(char_file).unwrap().contains("first"));
    let image = fs::read_to_string(account).unwrap();
    assert!(!image.contains("callback") && !image.contains("cycle"));
    assert_eq!(fs::read_dir(&store).unwrap().count(), 2);
    assert_eq!(fs::read_dir(store.join("character")).unwrap().count(), 1);
    drop(first);

    fs::write(store.join("other.txt"), "ignore").unwrap();
    fs::create_dir(store.join("other")).unwrap();
    fs::write(store.join("other/Other.lua"), "Other = 1").unwrap();
    let mut next = session();
    assert_eq!(next.load_saved_variables_dir(&store).unwrap(), 2);
    next.load_addon_dir(&addon, None).unwrap();
    assert_eq!(
        next.eval_addon_lua("Account.count, LoadedCharacter, Account.callback, Account.cycle")
            .unwrap(),
        "2\t玩家\tnil\tnil"
    );
}

#[test]
fn saved_images_reject_escapes_game_roots_and_occupied_staging_files() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("store");
    for name in ["../escape", "path/name", r"path\name", "a..b", "C:escape"] {
        let mut images = SavedVariables::default();
        images.import(name, false, "x=1".into());
        assert_eq!(
            images.save_to_dir(&base).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(!base.exists());
    fs::create_dir(&base).unwrap();
    let mut images = SavedVariables::default();
    images.import("Example", false, "x=2".into());
    let target = base.join("Example.lua");
    fs::write(&target, "x=1").unwrap();
    let staging = base.join(format!("Example.lua.tmp.{}", std::process::id()));
    fs::write(&staging, "occupied").unwrap();
    assert_eq!(
        images.save_to_dir(&base).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "x=1");
    assert_eq!(fs::read_to_string(staging).unwrap(), "occupied");
    fs::write(temp.path().join(".build.info"), "synthetic marker").unwrap();
    assert!(images.load_from_dir(&base).is_err());
    assert!(images.save_to_dir(&base).is_err());
    assert_eq!(fs::read_to_string(target).unwrap(), "x=1");
}

#[cfg(any(windows, unix))]
#[test]
fn account_and_character_stores_reject_linked_directories() {
    fn link_dir(from: &Path, to: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(from, to).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(to)
                .arg(from)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("store");
    let outside = temp.path().join("outside");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&outside).unwrap();
    link_dir(&outside, &base.join("character"));
    let mut images = SavedVariables::default();
    images.import("Example", true, "Character=2".into());
    assert!(images.load_from_dir(&base).is_err());
    assert!(images.save_to_dir(&base).is_err());
    assert!(images.save_to_dir(&base.join("character/nested")).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn sound_requests_are_ordered_cancellable_bounded_and_respect_mute() {
    let mut s = session();
    assert_eq!(
        s.eval_addon_lua("PlaySound(42, 'Master', false, true)")
            .unwrap(),
        "true\t1"
    );
    assert_eq!(
        s.eval_addon_lua("PlaySoundFile('alert.wav')").unwrap(),
        "true\t2"
    );
    s.eval_addon_lua("local _, h=C_Sound.PlaySound(5); StopSound(h, 50)")
        .unwrap();
    let sounds = s.take_pending_sounds();
    assert_eq!(sounds.len(), 2);
    assert_eq!(
        (
            sounds[0].handle,
            sounds[0].sound_kit_id,
            sounds[0].channel.as_str()
        ),
        (1, Some(42), "Master")
    );
    assert_eq!(
        (
            sounds[1].handle,
            sounds[1].file.as_deref(),
            sounds[1].channel.as_str()
        ),
        (2, Some("alert.wav"), "SFX")
    );
    assert!(s.take_pending_sounds().is_empty());
    s.eval_addon_lua("SetCVar('Sound_EnableAllSound', '0')")
        .unwrap();
    assert_eq!(s.eval_addon_lua("PlaySound(1)").unwrap(), "false\tnil");
    assert_eq!(
        s.eval_addon_lua("PlaySoundFile(12345)").unwrap(),
        "false\tnil"
    );
    assert!(s.take_pending_sounds().is_empty());
    s.eval_addon_lua("SetCVar('Sound_EnableAllSound','1'); for i=1,67 do PlaySound(i) end")
        .unwrap();
    let sounds = s.take_pending_sounds();
    assert_eq!(sounds.len(), 64);
    assert_eq!(sounds[0].sound_kit_id, Some(4));
    assert_eq!(sounds[63].sound_kit_id, Some(67));
}

#[test]
fn combat_log_exposes_the_live_payload_only_during_dispatch() {
    let mut s = session();
    s.eval_addon_lua(
        r#"
        RegisterEventCallback("COMBAT_LOG_EVENT_UNFILTERED", function()
            CombatRow = {CombatLogGetCurrentEventInfo()}
        end)
    "#,
    )
    .unwrap();
    s.step_clock(1_250_000).unwrap();
    s.apply_actions(&[AdminAction::CombatLogEvent {
        subevent: "SPELL_DAMAGE".into(),
        source_guid: "from".into(),
        source_name: "Mage".into(),
        dest_guid: "to".into(),
        dest_name: "Dummy".into(),
        spell_id: 133,
        spell_name: "Fireball".into(),
        amount: 77,
        critical: true,
    }])
    .unwrap();
    assert_eq!(
        s.eval_addon_lua("unpack(CombatRow)").unwrap(),
        "1.25\tSPELL_DAMAGE\tfalse\tfrom\tMage\t1297\t0\tto\tDummy\t68168\t0\t133\tFireball\t1\t77\t-1\t1\t0\t0\t0\ttrue"
    );
    assert_eq!(
        s.eval_addon_lua("select('#',CombatLogGetCurrentEventInfo())")
            .unwrap(),
        "0"
    );
    s.eval_addon_lua("RegisterEventCallback('COMBAT_LOG_EVENT_UNFILTERED', function() error('observer failed') end)").unwrap();
    assert!(
        s.apply_actions(&[AdminAction::SimulateCombatTick { step: 0 }])
            .is_err()
    );
    assert_eq!(
        s.eval_addon_lua("select('#',CombatLogGetCurrentEventInfo())")
            .unwrap(),
        "0"
    );
}

#[test]
fn combat_demo_updates_both_units_refreshes_auras_and_emits_damage() {
    let mut s = session();
    s.eval_addon_lua("RegisterEventCallback('COMBAT_LOG_EVENT_UNFILTERED', function() row={CombatLogGetCurrentEventInfo()} end)").unwrap();
    s.apply_actions(&[AdminAction::SimulateCombatTick { step: 0 }])
        .unwrap();
    let first = s.world_state();
    assert!(first.in_combat);
    assert_eq!(
        first.target_guid.as_ref(),
        Some(&first.units["target"].guid)
    );
    assert_eq!(
        s.eval_addon_lua(
            "row[2], row[4]==UnitGUID('player'), row[8]==UnitGUID('target'), row[15]>0"
        )
        .unwrap(),
        "SPELL_DAMAGE\ttrue\ttrue\ttrue"
    );
    s.step_clock(1_000_000).unwrap();
    s.apply_actions(&[AdminAction::SimulateCombatTick { step: 1 }])
        .unwrap();
    let second = s.world_state();
    for unit in ["player", "target"] {
        assert_ne!(first.units[unit].health, second.units[unit].health);
        assert_ne!(first.units[unit].power, second.units[unit].power);
        assert_eq!(second.auras[unit].len(), 1);
        let aura = &second.auras[unit][0];
        assert_eq!(aura.is_helpful, unit == "player");
        assert_eq!(aura.aura_instance_id, first.auras[unit][0].aura_instance_id);
        assert_eq!(
            aura.expiration_time_sec,
            first.auras[unit][0].expiration_time_sec + 1.
        );
        for name in ["UNIT_HEALTH", "UNIT_POWER_UPDATE", "UNIT_AURA"] {
            assert_eq!(
                s.event_trace()
                    .iter()
                    .filter(|e| e.event == name && e.args[0] == unit)
                    .count(),
                2
            );
        }
    }
    let mut replay = session();
    replay
        .apply_actions(&[
            AdminAction::SimulateCombatTick { step: 0 },
            AdminAction::StepClock {
                delta_us: 1_000_000,
            },
            AdminAction::SimulateCombatTick { step: 1 },
        ])
        .unwrap();
    assert_eq!(replay.world_state(), second);
}
