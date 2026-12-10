use lychee_emulate::{AdminAction, EmulateSession, SessionConfig, saved_vars::SavedVariables};
use serde_json::{Value, json};
use std::fs;

fn session() -> EmulateSession {
    EmulateSession::new(SessionConfig::default(), None, None).unwrap()
}

fn apply(s: &mut EmulateSession, rows: Value) {
    let actions: Vec<AdminAction> = serde_json::from_value(rows).unwrap();
    let receipt = s.apply_actions(&actions).unwrap();
    assert!(receipt.lua_errors.is_empty(), "{:?}", receipt.lua_errors);
}

#[path = "support/session.rs"]
mod session_assertions;
use session_assertions::SessionAssertions;

#[test]
fn identity_status_threat_and_specialization_reach_unit_queries() {
    let mut s = session();
    apply(
        &mut s,
        json!([
            {"op":"set_unit_identity","unit":"player","name":"River","class_file":"DRUID","level":77,"guid":"Player-1","sex":3,"effective_level":70},
            {"op":"set_unit_status","unit":"player","dead":true,"resting":true,"afk":true,"dnd":true,"connected":false},
            {"op":"set_unit_status","unit":"player","dead":true,"resting":true},
            {"op":"set_unit_status","unit":"party1","in_range":false},
            {"op":"set_unit_threat","unit":"player","target":"boss1","status":3,"scaled_pct":99.5,"raw_pct":120,"threat_value":512},
            {"op":"set_specialization","spec_index":2}
        ]),
    );
    for (lua, expected) in [
        (
            "UnitName('player'), select(2,UnitClass('player')), UnitLevel('player'), UnitEffectiveLevel('player'), UnitSex('player'), UnitGUID('player')",
            "River\tDRUID\t77\t70\t3\tPlayer-1",
        ),
        (
            "UnitIsDead('player'), IsResting(), UnitIsAFK('player'), UnitIsDND('player'), UnitIsConnected('player'), UnitInRange('party1')",
            "true\ttrue\ttrue\ttrue\tfalse\tfalse\ttrue",
        ),
        (
            "UnitThreatSituation('player','boss1'), GetSpecialization(), UnitDetailedThreatSituation('player','boss1')",
            "3\t2\ttrue\t3\t99.5\t120\t512",
        ),
    ] {
        s.assert_lua(lua, expected);
    }
    apply(
        &mut s,
        json!([{"op":"set_unit_status","unit":"player","ghost":true},{"op":"set_unit_status","unit":"player","ghost":false,"dead":false,"resting":false},{"op":"remove_unit","unit":"party1"}]),
    );
    s.assert_lua(
        "UnitIsDead('player'), UnitIsGhost('player'), IsResting(), UnitExists('party1')",
        "false\tfalse\tfalse\tfalse",
    );
    let trace = s.event_trace();
    for (name, count) in [
        ("PLAYER_DEAD", 1),
        ("PLAYER_ALIVE", 1),
        ("PLAYER_UPDATE_RESTING", 2),
    ] {
        assert_eq!(
            trace.iter().filter(|e| e.event == name).count(),
            count,
            "{name}"
        );
    }
    assert!(
        s.apply_actions(&[AdminAction::RemoveUnit {
            unit: "player".into()
        }])
        .is_err()
    );
}

#[test]
fn aura_list_and_event_deltas_agree() {
    let mut s = session();
    s.eval_addon_lua("RegisterEventCallback('UNIT_AURA',function(_, unit, delta) AuraUnit=unit; Delta=delta end)").unwrap();
    let aura = json!({"op":"apply_aura","unit":"player","spell_id":117,"name":"Fortitude","applications":2,"duration_sec":12,"is_helpful":true});
    apply(&mut s, json!([aura, aura]));
    s.assert_lua("AuraUnit, Delta.addedAuras[1].auraInstanceID, C_UnitAuras.GetAuraDataByIndex('player',1).spellId",
        "player\t2\t117",
    );
    apply(
        &mut s,
        json!([{"op":"remove_aura","unit":"player","aura_instance_id":1}]),
    );
    s.assert_lua("Delta.removedAuraInstanceIDs[1], C_UnitAuras.GetAuraDataByIndex('player',1).auraInstanceID",
        "1\t2",
    );
    apply(
        &mut s,
        json!([aura,{"op":"remove_aura","unit":"player","spell_id":117}]),
    );
    s.assert_lua("table.concat(Delta.removedAuraInstanceIDs, ','), C_UnitAuras.GetAuraDataByIndex('player',1)==nil",
        "2,3\ttrue",
    );
    apply(&mut s, json!([aura,{"op":"clear_auras","unit":"player"}]));
    s.assert_lua(
        "Delta.isFullUpdate, C_UnitAuras.GetAuraDataByIndex('player',1)==nil",
        "true\ttrue",
    );
}

#[test]
fn casts_and_channels_keep_unit_identity_and_the_same_guid_through_stop() {
    let mut s = session();
    s.eval_addon_lua(r#"
        RegisterEventCallback("UNIT_SPELLCAST_START", function(_,unit,guid,spell) Start={unit,guid,spell} end)
        RegisterEventCallback("UNIT_SPELLCAST_INTERRUPTED", function(_,unit,guid,spell) Stop={unit,guid,spell} end)
    "#).unwrap();
    apply(
        &mut s,
        json!([
            {"op":"step_clock","delta_us":500000},
            {"op":"start_cast","spell_id":15,"name":"Flare","duration_sec":3,"icon":"FlareIcon"},
            {"op":"start_cast","unit":"target","spell_id":27,"name":"Beam","duration_sec":5,"is_channel":true,"empower_stages":2}
        ]),
    );
    s.assert_lua(
        r#"local name,_,icon,start,finish,_,guid,_,spell=UnitCastingInfo('player')
        return name, icon, start, finish, guid==Start[2], Start[1], spell==Start[3]"#,
        "Flare\tFlareIcon\t500\t3500\ttrue\tplayer\ttrue",
    );
    s.assert_lua(r#"local name,_,_,start,finish,_,_,id,empowered,stages=UnitChannelInfo('target')
        return name,start,finish,id,empowered,stages,UnitChannelDuration('target')~=nil,UnitChannelInfo('player')==nil"#,
        "Beam\t500\t5500\t27\ttrue\t2\ttrue\ttrue",
    );
    apply(&mut s, json!([{"op":"stop_cast","interrupted":true}]));
    s.assert_lua("Stop[1], Stop[2]==Start[2], Stop[3], UnitCastingInfo('player')==nil, (UnitChannelInfo('target'))",
        "player\ttrue\t15\ttrue\tBeam",
    );
    apply(
        &mut s,
        json!([{"op":"stop_cast","unit":"target","is_channel":true}]),
    );
    s.assert_lua("UnitChannelInfo('target')==nil", "true");
    assert!(
        s.event_trace()
            .iter()
            .any(|e| e.event == "UNIT_SPELLCAST_CHANNEL_STOP" && e.args[0] == "target")
    );
}

#[test]
fn resources_action_slots_and_viewer_supply_addon_data() {
    let mut s = session();
    apply(
        &mut s,
        json!([
            {"op":"set_spell_overlay","spell_id":51,"active":true},
            {"op":"set_combo_points","points":4},{"op":"set_stagger","amount":12.5},
            {"op":"set_totem","slot":4,"name":"Earth","spell_id":64,"duration_sec":13,"icon":99},
            {"op":"set_action_slot","slot":8,"action_type":"spell","id":51,"sub_type":"spell"},
            {"op":"set_cooldown_viewer","cooldown_id":42,"spell_id":51,"category":2,"charges":2}
        ]),
    );
    for (lua, expected) in [
        (
            "C_SpellActivationOverlay.IsSpellOverlayed(51), GetComboPoints('player','target'), C_PaperDollInfo.GetStaggerPercentage('player'), GetActionInfo(8)",
            "true\t4\t12.5\tspell\t51\tspell",
        ),
        ("GetTotemInfo(4)", "true\tEarth\t0\t13\t99"),
        (
            "local v=C_CooldownViewer.GetCooldownViewerCooldownInfo(42); return C_CooldownViewer.GetCooldownViewerCategorySet(2)[1], v.spellID,v.charges,v.isKnown",
            "42\t51\ttrue\ttrue",
        ),
    ] {
        s.assert_lua(lua, expected);
    }
    apply(
        &mut s,
        json!([{"op":"set_spell_overlay","spell_id":51,"active":false},{"op":"set_totem","slot":4,"name":"","spell_id":0,"duration_sec":0}]),
    );
    s.assert_lua(
        "C_SpellActivationOverlay.IsSpellOverlayed(51), (GetTotemInfo(4))",
        "false\tfalse",
    );
    let bad: AdminAction = serde_json::from_value(
        json!({"op":"set_totem","slot":0,"name":"Bad","spell_id":1,"duration_sec":2}),
    )
    .unwrap();
    assert!(s.apply_actions(&[bad]).is_err());
}

#[test]
fn group_instance_encounter_challenge_and_zone_follow_roster_changes() {
    let mut s = session();
    apply(
        &mut s,
        json!([
            {"op":"set_group","is_raid":true,"leader":"raid1","members":[{"unit":"raid1","name":"Tank","class_file":"WARRIOR","role":"TANK","health":500,"max_health":600},{"unit":"raid2","name":"Healer","class_file":"PRIEST","role":"HEALER","online":false}]},
            {"op":"set_raid_target","unit":"raid1","marker":8},
            {"op":"set_encounter","active":true,"encounter_id":15,"encounter_name":"Stone","difficulty_id":16,"group_size":2},
            {"op":"set_challenge_mode","active":true,"map_id":39,"level":12},
            {"op":"set_instance","name":"Citadel","instance_type":"raid","difficulty_id":16,"map_id":888,"max_players":20},
            {"op":"set_zone","zone_name":"Coast","subzone_name":"Pier","map_id":39,"x":0.2,"y":0.75,"pvp_territory":"hostile"}
        ]),
    );
    for (lua, expected) in [
        (
            "IsInGroup(), IsInRaid(), GetNumGroupMembers(), UnitGroupRolesAssigned('raid2'), UnitIsConnected('raid2'), UnitInRaid('raid2'), GetRaidTargetIndex('raid1'), UnitHealth('raid1')",
            "true\ttrue\t2\tHEALER\tfalse\t2\t8\t500",
        ),
        (
            "local n,t,d,_,cap,_,_,map=GetInstanceInfo(); return n,t,d,cap,map,GetZoneText(),GetSubZoneText(),C_Map.GetBestMapForUnit('player')",
            "Citadel\traid\t16\t20\t888\tCoast\tPier\t39",
        ),
        (
            "local p=C_Map.GetPlayerMapPosition(39,'player');return p.x,p.y,IsEncounterInProgress(),C_ChallengeMode.IsChallengeModeActive(), C_MythicPlus.GetOwnedKeystoneLevel()",
            "0.2\t0.75\ttrue\ttrue\t12",
        ),
    ] {
        s.assert_lua(lua, expected);
    }
    apply(
        &mut s,
        json!([{"op":"set_raid_target","unit":"raid1","marker":null},{"op":"set_group","is_raid":false,"members":[]},{"op":"set_encounter","active":false,"success":true},{"op":"set_challenge_mode","active":false}]),
    );
    s.assert_lua("IsInGroup(),IsInRaid(),GetNumGroupMembers(),UnitExists('raid1'),IsEncounterInProgress(),C_ChallengeMode.IsChallengeModeActive()",
        "false\tfalse\t0\tfalse\tfalse\tfalse",
    );
}

#[test]
fn nameplate_events_deliver_the_registered_frame_until_removed() {
    let mut s = session();
    s.eval_addon_lua(r#"
        Creates, Adds = 0, 0
        RegisterEventCallback("NAME_PLATE_CREATED", function(_,plate) Creates=Creates+1; Plate=plate end)
        RegisterEventCallback("NAME_PLATE_UNIT_ADDED", function(_,u) Adds=Adds+1; Added=(Plate==C_NamePlate.GetNamePlateForUnit(u)) end)
        RegisterEventCallback("NAME_PLATE_UNIT_REMOVED", function(_,u) Removed=(Plate==C_NamePlate.GetNamePlateForUnit(u)) end)
    "#).unwrap();
    let spawn = json!({"op":"spawn_nameplate","unit":"nameplate1","name":"Moth"});
    apply(&mut s, json!([spawn, spawn]));
    s.assert_lua("Creates, Adds, Added, Plate:GetObjectType(), UnitName('nameplate1'), #C_NamePlate.GetNamePlates()",
        "1\t1\ttrue\tFrame\tMoth\t1",
    );
    apply(
        &mut s,
        json!([{"op":"remove_nameplate","unit":"nameplate1"}]),
    );
    s.assert_lua(
        "Removed, C_NamePlate.GetNamePlateForUnit('nameplate1')==nil, Plate:IsShown()",
        "true\ttrue\tfalse",
    );
    apply(&mut s, json!([spawn]));
    s.assert_lua("Creates, Adds, Added, Plate:IsShown()", "1\t2\ttrue\ttrue");
}

#[test]
fn bag_equipment_currency_merchant_auction_and_mail_round_trip() {
    let mut s = session();
    apply(
        &mut s,
        json!([
            {"op":"set_money","copper":23456},
            {"op":"set_bag_slot","bag":2,"slot":9,"item_id":17,"count":7,"item_link":"item:17","quality":2},
            {"op":"set_equipment_slot","slot":16,"item_id":21,"item_link":"item:21","quality":4,"durability":[12,20]},
            {"op":"set_currency","currency_id":62,"quantity":9,"name":"Marks","max_quantity":12},
            {"op":"set_merchant","open":true,"items":[{"itemID":512,"name":"Ore"}]},
            {"op":"add_owned_auction","auction_id":99,"item_id":1001,"quantity":3,"buyout_amount":4000},
            {"op":"add_mail_message","sender":"River","subject":"Supplies","body":"Hello","money":42,"days_left":3.5}
        ]),
    );
    for (lua, expected) in [
        (
            "GetMoney(), C_Container.GetContainerNumSlots(2), C_Container.GetContainerItemID(2,9), GetInventoryItemID('player',16), GetInventoryItemQuality('player',16), GetInventoryItemLink('player',16), GetInventoryItemDurability(16)",
            "23456\t9\t17\t21\t4\titem:21\t12\t20",
        ),
        (
            "local b=C_Container.GetContainerItemInfo(2,9);return b.stackCount,b.hyperlink,b.quality,C_Container.GetContainerItemLink(2,9)",
            "7\titem:17\t2\titem:17",
        ),
        (
            "local c=C_CurrencyInfo.GetCurrencyInfo(62);local a=C_AuctionHouse.GetOwnedAuctions()[1];return c.name,c.quantity,c.maxQuantity,GetMerchantItemID(1),a.auctionID,a.itemKey.itemID,a.quantity,a.buyoutAmount",
            "Marks\t9\t12\t512\t99\t1001\t3\t4000",
        ),
        (
            "local _,_,sender,title,money,_,days=GetInboxHeaderInfo(1);return GetInboxNumItems(),sender,title,money,days,(GetInboxText(1))",
            "1\tRiver\tSupplies\t42\t3.5\tHello",
        ),
    ] {
        s.assert_lua(lua, expected);
    }
    apply(
        &mut s,
        json!([{"op":"set_bag_slot","bag":2,"slot":9},{"op":"set_equipment_slot","slot":16},{"op":"set_merchant","open":false}]),
    );
    s.assert_lua("C_Container.GetContainerItemID(2,9)==nil,GetInventoryItemID('player',16)==nil,GetMerchantItemID(1)==nil",
        "true\ttrue\ttrue",
    );
}

#[test]
fn chat_control_secrecy_and_game_rules_are_visible_to_addons() {
    let mut s = session();
    s.eval_addon_lua(
        r#"
        RegisterEventCallback("CHAT_MSG_SAY", function(_,...) Chat={...} end)
        RegisterEventCallback("CHAT_MSG_ADDON", function(_,...) Addon={...} end)
    "#,
    )
    .unwrap();
    apply(
        &mut s,
        json!([
            {"op":"receive_chat_message","event":"SAY","message":"Hello","sender":"LycheeTester","language":"Common","channel_name":"Local"},
            {"op":"receive_addon_message","prefix":"SYNC","message":"hi","sender":"Other"},
            {"op":"set_loss_of_control","loc_type":"STUN","spell_id":7,"display_text":"Stunned","duration_sec":4.5,"priority":9},
            {"op":"set_secrecy","stats":true,"auras":true,"cooldowns":true,"hide_unit_guid":"Player-0000-00000001"},
            {"op":"set_game_rule","name":"BagsUIDisabled","integer":1,"number":2.5,"text":"blocked"}
        ]),
    );
    for (lua, expected) in [
        (
            "#Chat, Chat[1], Chat[2], Chat[3], Chat[4], Chat[9], type(Chat[11]), Chat[12], table.concat(Addon, '|')",
            "12\tHello\tLycheeTester\tCommon\tLocal\tLocal\tnumber\tPlayer-0000-00000001\tSYNC|hi|PARTY|Other",
        ),
        (
            "local d=C_LossOfControl.GetActiveLossOfControlData(1); return C_LossOfControl.GetActiveLossOfControlDataCount(),d.locType,d.spellID,d.displayText,d.duration,d.priority",
            "1\tSTUN\t7\tStunned\t4.5\t9",
        ),
        (
            "C_Secrets.ShouldAurasBeSecret(), C_Secrets.ShouldCooldownsBeSecret(), C_Secrets.ShouldUnitStatsBeSecret(), C_Secrets.ShouldUnitIdentityBeSecret('player'), C_GameRules.GetGameRuleAsInt(Enum.GameRule.BagsUIDisabled), C_GameRules.GetGameRuleAsString('BagsUIDisabled')",
            "true\ttrue\ttrue\ttrue\t1\tblocked",
        ),
    ] {
        s.assert_lua(lua, expected);
    }
    apply(
        &mut s,
        json!([{"op":"clear_loss_of_control"},{"op":"set_secrecy","auras":false}]),
    );
    s.assert_lua("C_LossOfControl.GetActiveLossOfControlDataCount(), C_Secrets.ShouldAurasBeSecret(), C_Secrets.ShouldCooldownsBeSecret()",
        "0\tfalse\ttrue",
    );
}

#[test]
fn probe_has_a_frozen_snapshot_and_no_addon_globals() {
    let mut s = session();
    s.assert_lua("A_Admin", "nil");
    s.eval_addon_lua("AddonPrivate=7; SetBinding('shift-F','JUMP'); PlaySound(88)")
        .unwrap();
    s.set_viewport(640, 480);
    s.set_fstack(true);
    apply(
        &mut s,
        json!([
            {"op":"step_clock","delta_us":1250000},{"op":"set_money","copper":230},{"op":"set_specialization","spec_index":3},
            {"op":"set_zone","zone_name":"Coast","subzone_name":"Bay"},{"op":"set_instance","name":"Cave","instance_type":"party","difficulty_id":2,"map_id":9},
            {"op":"set_group","is_raid":true,"members":[{"unit":"raid1","name":"Elm","class_file":"DRUID"}]},
            {"op":"set_encounter","active":true},{"op":"set_challenge_mode","active":true},{"op":"start_cast","name":"Heal","spell_id":15,"duration_sec":3},
            {"op":"spawn_nameplate","unit":"nameplate1","name":"Moth"},
            {"op":"set_unit_health","unit":"player","current":72,"max":501},{"op":"set_unit_power","unit":"player","power_type":0,"current":11,"max":50},
            {"op":"set_combat","in_combat":true}
        ]),
    );
    let before = s.status();
    let probe = |s: &mut EmulateSession, expr: &str| s.probe_restricted_lua(expr).unwrap();
    assert_eq!(
        probe(
            &mut s,
            "UnitHealth('player'),UnitHealthMax('player'),UnitPower('player'),UnitPowerMax('player'),UnitName('raid1'),select(2,UnitClass('raid1')),UnitLevel('raid1'), InCombatLockdown()"
        ),
        "72\t501\t11\t50\tElm\tDRUID\t80\ttrue"
    );
    assert_eq!(
        probe(
            &mut s,
            "GetMoney(),GetSpecialization(),GetZoneText(),GetSubZoneText(),IsInGroup(),IsInRaid(),GetNumGroupMembers(),GetCVar('sound_musicvolume'),GetBindingAction('shift-f')"
        ),
        "230\t3\tCoast\tBay\ttrue\ttrue\t1\t0.4\tJUMP"
    );
    assert_eq!(
        probe(
            &mut s,
            "A_Admin.clock_sec,A_Admin.viewport.width,A_Admin.viewport.height,A_Admin.ui_scale,A_Admin.encounter_active,A_Admin.challenge_active,A_Admin.nameplates[1],A_Admin.cast.spell_id,A_Admin.channel,A_Admin.instance_name,A_Admin.fstack_enabled,A_Admin.pending_sounds_count,A_Admin.lua_errors_count, type(A_Admin.api_stubs), AddonPrivate"
        ),
        "1.25\t640\t480\t1\ttrue\ttrue\tnameplate1\t15\tnil\tCave\ttrue\t1\t0\ttable\tnil"
    );
    assert_eq!(
        probe(
            &mut s,
            "A_Admin.generation,A_Admin.revision,A_Admin.frame_count"
        ),
        format!(
            "{}\t{}\t{}",
            before.generation, before.revision, before.frame_count
        )
    );
    assert!(
        s.probe_restricted_lua("(function() rawset(A_Admin.units.player, 'health', 1) end)()")
            .is_err()
    );
    assert_eq!(s.status().revision, before.revision);
    assert!(
        s.probe_restricted_lua("table.insert(A_Admin.nameplates, 'extra')")
            .is_err()
    );
    assert!(
        s.probe_restricted_lua("setmetatable(A_Admin.units.player, {})")
            .is_err()
    );
    s.assert_lua("UnitHealth('player'),A_Admin", "72\tnil");
}

#[test]
fn wtf_import_reads_both_scopes_without_writing_back_on_reload() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Game");
    fs::create_dir(&root).unwrap();
    fs::write(root.join(".build.info"), "fixture").unwrap();
    let account = root.join("_retail_/WTF/Account/One/SavedVariables");
    let character = root.join("_retail_/WTF/Account/One/Realm/Alt/SavedVariables");
    let addon = temp.path().join("MailDemo");
    for dir in [&account, &character, &addon] {
        fs::create_dir_all(dir).unwrap();
    }
    let a = account.join("MailDemo.lua");
    let c = character.join("MailDemo.lua");
    fs::write(&a, "AccountValue = 21").unwrap();
    fs::write(&c, "CharacterValue = 42").unwrap();
    fs::write(account.join("MailDemo.lua.bak"), "ignored").unwrap();
    fs::write(addon.join("MailDemo.toc"),"## Interface: 120107\n## SavedVariables: AccountValue\n## SavedVariablesPerCharacter: CharacterValue\n").unwrap();
    let mut images = SavedVariables::default();
    assert_eq!(
        images
            .load_from_wtf_readonly(&account, Some(&character))
            .unwrap(),
        2
    );
    assert_eq!(images.image("MailDemo", true), Some("CharacterValue = 42"));
    assert!(images.save_to_dir(&account).is_err());
    let mut s = session();
    assert_eq!(
        s.load_saved_variables_wtf_readonly(&account, Some(&character))
            .unwrap(),
        2
    );
    s.load_addon_dir(&addon, None).unwrap();
    s.assert_lua("AccountValue,CharacterValue", "21\t42");
    s.eval_addon_lua("AccountValue=55; CharacterValue=77; ReloadUI()")
        .unwrap();
    assert!(s.service_ui_reload().unwrap());
    s.assert_lua("AccountValue,CharacterValue", "55\t77");
    assert_eq!(fs::read_to_string(a).unwrap(), "AccountValue = 21");
    assert_eq!(fs::read_to_string(c).unwrap(), "CharacterValue = 42");
    fs::write(character.join("invalid..name.lua"), "x=1").unwrap();
    assert!(
        images
            .load_from_wtf_readonly(&account, Some(&character))
            .is_err()
    );
}

#[test]
#[cfg(any(windows, unix))]
fn wtf_import_rejects_linked_lua_entries_before_replacing_either_scope() {
    let temp = tempfile::tempdir().unwrap();
    let account = temp.path().join("account");
    let character = temp.path().join("character");
    fs::create_dir(&account).unwrap();
    fs::create_dir(&character).unwrap();
    fs::write(account.join("Sample.lua"), "Version = 2").unwrap();
    let link = character.join("Linked.lua");
    #[cfg(unix)]
    std::os::unix::fs::symlink(account.join("Sample.lua"), &link).unwrap();
    #[cfg(windows)]
    {
        // Junctions exercise the reparse-point check without elevated symlink privileges.
        assert!(
            std::process::Command::new("cmd")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(&link)
                .arg(&account)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let mut images = SavedVariables::default();
    images.import("Sample", false, "Version = 1".to_owned());
    let err = images
        .load_from_wtf_readonly(&account, Some(&character))
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(images.image("Sample", false), Some("Version = 1"));
}

#[test]
fn fstack_aliases_yield_to_addons_and_survive_reload() {
    let mut s = session();
    assert!(!s.fstack_enabled());
    assert!(s.run_slash_command(" /FsTaCk ", "").unwrap());
    assert!(s.fstack_enabled());
    s.eval_addon_lua("ReloadUI()").unwrap();
    assert!(s.service_ui_reload().unwrap());
    assert!(s.fstack_enabled());
    assert!(s.run_slash_command("/FrameStack", "").unwrap());
    assert!(!s.fstack_enabled());
    s.eval_addon_lua("SLASH_OVERRIDE1='/fstack'; SlashCmdList.OVERRIDE=function(a) Override=a end")
        .unwrap();
    assert!(s.run_slash_command("/fstack", "addon").unwrap());
    assert!(!s.fstack_enabled());
    s.assert_lua("Override", "addon");
    assert!(s.toggle_fstack());
    s.set_fstack(false);
    assert!(!s.fstack_enabled());
}

#[test]
fn stop_handles_reach_the_host_after_playback_and_gain_uses_live_cvars() {
    let mut s = session();
    assert_eq!(s.sound_gain("Music"), 0.4);
    assert_eq!(s.sound_gain("Ambience"), 0.6);
    s.eval_addon_lua("PlaySound(10); PlaySound(11)").unwrap();
    assert_eq!(s.take_pending_sounds().len(), 2);
    s.eval_addon_lua("StopSound(2); StopSound(1); SetCVar('Sound_MasterVolume','0.5'); SetCVar('Sound_SFXVolume','0.25')").unwrap();
    assert_eq!(s.take_stopped_sounds(), [2, 1]);
    assert!(s.take_stopped_sounds().is_empty());
    assert_eq!(s.sound_gain("sfx"), 0.125);
    assert_eq!(s.sound_gain("Master"), 0.5);
    s.eval_addon_lua("for i=1,70 do StopSound(i) end; SetCVar('Sound_EnableAllSound','0')")
        .unwrap();
    assert_eq!(s.take_stopped_sounds(), (7..=70).collect::<Vec<_>>());
    assert_eq!(s.sound_gain("SFX"), 0.0);
}
