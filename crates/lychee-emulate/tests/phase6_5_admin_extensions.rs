//! Phase 6.5 regression suite: upstream wow-ui-sim A_Admin parity + local extensions.

use lychee_emulate::world::ShapeshiftFormSpec;
use lychee_emulate::{
    ActionPlan, AdminAction, AlignmentLevel, EmulateSession, RuntimeProfile, SessionConfig,
};

fn new_retail_session() -> EmulateSession {
    let profile = RuntimeProfile::from_channel_alias(
        "retail",
        "12.1.7.71586",
        71586,
        120107,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("retail profile");
    EmulateSession::new(
        SessionConfig {
            profile,
            ..Default::default()
        },
        None,
        None,
    )
    .expect("session created")
}

#[test]
fn phase6_5_admin_actions_initial_runtime_reload_and_probe_parity() {
    let mut session = new_retail_session();

    // Seed initial world state BEFORE startup events (verifying initial eligibility).
    let plan = ActionPlan {
        initial: vec![
            AdminAction::SetUnitIdentity {
                unit: "player".into(),
                name: "River".into(),
                class_file: "DRUID".into(),
                level: 80,
                guid: Some("Player-1-0001".into()),
                race_index: None,
                sex: None,
                effective_level: None,
            },
            AdminAction::SetUnitIdentity {
                unit: "party1".into(),
                name: "FocusBuddy".into(),
                class_file: "PRIEST".into(),
                level: 80,
                guid: Some("Player-1-0002".into()),
                race_index: None,
                sex: None,
                effective_level: None,
            },
            AdminAction::SetMovementState {
                moving: Some(true),
                speed: Some(14.0),
                mounted: Some(true),
                flying: Some(true),
                swimming: Some(false),
                falling: Some(false),
                stealthed: Some(true),
            },
            AdminAction::SetShapeshiftForm {
                active_index: 2,
                forms: Some(vec![
                    ShapeshiftFormSpec {
                        name: "Bear Form".into(),
                        texture: "132276".into(),
                        spell_id: 5487,
                        is_castable: true,
                    },
                    ShapeshiftFormSpec {
                        name: "Cat Form".into(),
                        texture: "132115".into(),
                        spell_id: 768,
                        is_castable: true,
                    },
                ]),
            },
            AdminAction::SetFocus {
                unit_guid: Some("Player-1-0002".into()),
            },
            AdminAction::SetMouseover {
                unit_guid: Some("Player-1-0002".into()),
            },
            AdminAction::SetKnownSpell {
                spell_id: 108853,
                known: true,
                spell_bank: 0,
                override_spell_id: None,
            },
            AdminAction::SetSpellCooldown {
                spell_id: 108853,
                start_time: Some(10.0),
                duration: 12.0,
            },
            AdminAction::SetSpellCharges {
                spell_id: 108853,
                current_charges: 2,
                max_charges: 3,
                cooldown_start_time: Some(10.0),
                cooldown_duration: 12.0,
                charge_mod_rate: 1.0,
            },
            AdminAction::SetCombatStats {
                unit: "player".into(),
                armor: Some(1850),
                defense_base: Some(400),
                defense_bonus: Some(40),
                dodge: Some(14.5),
                parry: Some(8.25),
                block: Some(5.0),
                hit: Some(6.0),
                spell_hit: Some(9.0),
                crit: Some(25.0),
                haste: Some(18.0),
                attack_power: Some(2400.0),
                bonus_healing: Some(900.0),
            },
            AdminAction::SetQuestLogEntry {
                quest_id: 80001,
                title: "Defend Dornogal".into(),
                level: 80,
                is_complete: false,
                is_story: true,
                is_bounty: false,
                is_task: false,
                is_on_map: true,
            },
            AdminAction::SetReputationFaction {
                faction_id: 2590,
                name: "Council of Dornogal".into(),
                reaction: 6,
                standing: 4500,
                bottom: 0,
                top: 12000,
                is_watched: true,
                is_account_wide: true,
            },
            AdminAction::SetMajorFactionRenown {
                faction_id: 2590,
                name: "Council of Dornogal".into(),
                renown_level: 12,
                max_level: 25,
                reputation_earned: 1500,
                level_threshold: 2500,
                is_unlocked: true,
            },
            AdminAction::SetPetActionSlot {
                slot: 1,
                name: Some("Growl".into()),
                texture: Some("132270".into()),
                is_token: false,
                is_active: true,
                auto_cast_allowed: true,
                auto_cast_enabled: true,
                spell_id: Some(2649),
            },
            AdminAction::SetGuildInfo {
                name: Some("Lychee Raiders".into()),
                motd: Some("Pull at 20:00".into()),
                faction: Some(1),
            },
            AdminAction::SetGuildBankTab {
                tab: 1,
                name: "Flasks".into(),
                icon: "134830".into(),
                is_viewable: true,
                can_deposit: true,
                withdrawal_limit: 5,
                remaining_withdrawals: 5,
            },
            AdminAction::SetGuildBankItem {
                tab: 1,
                slot: 1,
                item_id: 212283,
                count: 20,
            },
            AdminAction::AddAuctionBrowseResult {
                auction_id: Some(99),
                item_id: 212283,
                item_level: 80,
                min_price: 5500,
                total_quantity: 42,
                contains_owner_item: false,
            },
            AdminAction::SetPlayerInteraction {
                interaction_type: 17,
                open: true,
            },
            AdminAction::SetWeeklyVaultActivity {
                id: 10,
                activity_type: 1,
                index: 1,
                threshold: 1,
                progress: 1,
                level: 10,
                has_rewards: Some(true),
                can_claim: Some(true),
            },
            AdminAction::SetAchievementEarned {
                achievement_id: 19574,
                earned: true,
            },
            AdminAction::SetMacro {
                name: "Kick".into(),
                icon: "134400".into(),
                body: "/cast Skull Bash".into(),
            },
            AdminAction::SetKeyBinding {
                key: "SHIFT-1".into(),
                command: Some("ACTIONBUTTON1".into()),
            },
        ],
        actions: vec![],
    };

    plan.validate()
        .expect("all 21 new actions are initial-eligible");
    session
        .apply_initial_actions(&plan.initial)
        .expect("apply initial actions");
    session.fire_startup_events().expect("startup events");

    let verify_script = r#"
        -- A_Admin must NEVER leak into addon _G.
        assert(_G.A_Admin == nil, "A_Admin leaked to addon _G")

        -- Movement & stealth
        assert(IsMounted() == true)
        assert(IsFlying() == true)
        assert(IsSwimming() == false)
        assert(IsFalling() == false)
        assert(IsStealthed() == true)
        local curSpeed = GetUnitSpeed("player")
        assert(curSpeed == 14)

        -- Shapeshift form
        assert(GetShapeshiftForm() == 2)
        local _, active, _, spellID = GetShapeshiftFormInfo(2)
        assert(active == true and spellID == 768)

        -- Focus & mouseover
        assert(UnitName("focus") == "FocusBuddy")
        assert(UnitName("mouseover") == "FocusBuddy")

        -- Known spell, cooldown, charges
        assert(C_SpellBook.IsSpellKnown(108853) == true)
        local cd = C_Spell.GetSpellCooldown(108853)
        assert(cd.startTime == 10 and cd.duration == 12)
        local ch = C_Spell.GetSpellCharges(108853)
        assert(ch.currentCharges == 2 and ch.maxCharges == 3 and ch.cooldownDuration == 12)

        -- Combat stats
        assert(GetDodgeChance() == 14.5)
        assert(GetParryChance() == 8.25)
        assert(GetBlockChance() == 5.0)
        assert(GetHitModifier() == 6.0)
        local defBase, defBonus = UnitDefense("player")
        assert(defBase == 400 and defBonus == 40)

        -- Quest, Reputation, Major Faction Renown
        assert(C_QuestLog.GetNumQuestLogEntries() == 1)
        local rep = C_Reputation.GetFactionDataByID(2590)
        assert(rep ~= nil and rep.name == "Council of Dornogal" and rep.currentStanding == 4500)
        local mf = C_MajorFactions.GetMajorFactionData(2590)
        assert(mf ~= nil and mf.renownLevel == 12)

        -- Pet bar, Guild, Guild bank, Auction browse, Interaction, Vault, Achievements, Macro, Binding
        local petName = GetPetActionInfo(1)
        assert(petName == "Growl")
        assert(C_Guild.GetGuildInfo("player") == "Lychee Raiders")
        local tabName = GetGuildBankTabInfo(1)
        assert(tabName == "Flasks")
        assert(#C_AuctionHouse.GetBrowseResults() == 1)
        assert(C_PlayerInteractionManager.IsInteractingWithNpcOfType(17) == true)
        assert(C_WeeklyRewards.HasAvailableRewards() == true)
        local _, _, _, earned = GetAchievementInfo(19574)
        assert(earned == true)
        local mName, _, mBody = GetMacroInfo(1)
        assert(mName == "Kick" and mBody == "/cast Skull Bash")
        assert(GetBindingAction("SHIFT-1") == "ACTIONBUTTON1")
        return "all_ok"
    "#;

    let res = session
        .eval_addon_lua(verify_script)
        .expect("verify initial state");
    assert_eq!(res, "all_ok");

    // Verify read-only A_Admin probe exposes the new fields cleanly.
    let probe = session
        .probe_restricted_lua(
            "A_Admin.movement.mounted and A_Admin.shapeshift_form == 2 and A_Admin.quest_count == 1 and A_Admin.reputation_count == 1 and A_Admin.major_factions_count == 1 and A_Admin.guild_name == 'Lychee Raiders' and A_Admin.macros_count == 1 and A_Admin.achievements_earned_count == 1 and A_Admin.weekly_activities_count == 1 and UnitName('focus') == 'FocusBuddy'",
        )
        .expect("admin probe");
    assert_eq!(probe, "true");

    // Verify atomic ReloadUI preserves ALL world-seed state cleanly without leaking VM refs.
    session.reload_atomic().expect("atomic reload");
    let after_reload = session
        .eval_addon_lua(verify_script)
        .expect("verify post-reload state");
    assert_eq!(after_reload, "all_ok");
}

#[test]
fn phase6_5_ptr2_and_forever_ptr_state_writers_end_to_end() {
    // 1. PTR2 (12.2.0): incoming resurrection, predicted cast cost, maw buffs, experience preset.
    let ptr2_profile = RuntimeProfile::from_channel_alias(
        "ptr2",
        "12.2.0.71601",
        71601,
        120200,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("ptr2 profile");
    let mut ptr2 = EmulateSession::new(
        SessionConfig {
            profile: ptr2_profile,
            ..Default::default()
        },
        None,
        None,
    )
    .expect("ptr2 session");
    ptr2.apply_initial_actions(&[
        AdminAction::SetUnitPower {
            unit: "player".into(),
            power_type: 0,
            current: 1000,
            max: 1000,
        },
        AdminAction::SetIncomingResurrection {
            unit: "player".into(),
            active: true,
        },
        AdminAction::SetPredictedCastCost { cost: 250.0 },
        AdminAction::SetMawBuffs {
            spell_ids: vec![300101, 300102],
        },
        AdminAction::SetForeverExperiencePreset { preset: Some(2) },
    ])
    .expect("ptr2 initial");
    ptr2.fire_startup_events().expect("ptr2 startup");
    ptr2.apply_actions(&[AdminAction::StartCast {
        unit: "player".into(),
        spell_id: 116,
        name: "Frostbolt".into(),
        duration_sec: 2.0,
        icon: "135846".into(),
        is_channel: false,
        empower_stages: 0,
    }])
    .expect("start cast");

    let ptr2_out = ptr2
        .eval_addon_lua(
            r#"
            assert(UnitHasIncomingResurrection("player") == true)
            assert(UnitPredictedPowerCost("player") == 250)
            assert(UnitPowerAfterPredictedCost("player") == 750)
            assert(C_MawBuffs.HasAnyMawBuffs() == true)
            assert(C_MawBuffs.GetMawBuff(1).spellID == 300101)
            assert(C_TooltipInfo.GetMawBuff(2).id == 300102)
            assert(C_GameRules.GetForeverExperiencePreset() == 2)
            return "ptr2_ok"
            "#,
        )
        .expect("ptr2 eval");
    assert_eq!(ptr2_out, "ptr2_ok");

    let ptr2_probe = ptr2
        .probe_restricted_lua(
            "#A_Admin.maw_buffs == 2 and A_Admin.predicted_cast_cost == 250 and A_Admin.forever_experience_preset == 2",
        )
        .expect("ptr2 probe");
    assert_eq!(ptr2_probe, "true");

    // Reload preserves initial state.
    ptr2.reload_atomic().expect("ptr2 reload");
    assert_eq!(
        ptr2.eval_addon_lua(
            "assert(UnitHasIncomingResurrection('player') == true and C_MawBuffs.HasAnyMawBuffs() == true and C_GameRules.GetForeverExperiencePreset() == 2); return 'ok'"
        )
        .expect("ptr2 after reload"),
        "ok"
    );

    // 2. Forever-PTR (1.60.2): dueler, masked names, self-found units, maw buffs.
    let fptr_profile = RuntimeProfile::from_channel_alias(
        "forever-ptr",
        "1.60.2.71567",
        71567,
        16002,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .expect("forever-ptr profile");
    let mut fptr = EmulateSession::new(
        SessionConfig {
            profile: fptr_profile,
            ..Default::default()
        },
        None,
        None,
    )
    .expect("fptr session");
    fptr.apply_initial_actions(&[
        AdminAction::SetDueler {
            guid: Some("Player-1-0099".into()),
            real_level: Some(60),
        },
        AdminAction::SetMaskedNames { enabled: true },
        AdminAction::SetUnitSelfFound {
            unit: "player".into(),
            self_found: true,
        },
    ])
    .expect("fptr initial");
    fptr.fire_startup_events().expect("fptr startup");

    let fptr_out = fptr
        .eval_addon_lua(
            r#"
            local guid, lvl = C_DuelInfo.GetDuelerInfo()
            assert(guid == "Player-1-0099" and lvl == 60)
            local num = C_NameUtil.GetMaskedNameNumber("Player-1-0099")
            assert(type(num) == "number" and num >= 1)
            assert(C_PlayerInfo.IsUnitSelfFound("player") == true)
            assert(C_PlayerInfo.IsUnitSelfFound("target") == false)
            return "fptr_ok"
            "#,
        )
        .expect("fptr eval");
    assert_eq!(fptr_out, "fptr_ok");

    let fptr_probe = fptr
        .probe_restricted_lua(
            "A_Admin.masked_names_enabled == true and A_Admin.dueler[1] == 'Player-1-0099' and A_Admin.dueler[2] == 60",
        )
        .expect("fptr probe");
    assert_eq!(fptr_probe, "true");
}
