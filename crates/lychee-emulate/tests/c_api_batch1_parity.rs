use lychee_emulate::{
    AlignmentLevel, BlizzardBootMode, BytecodeCachePolicy, EmulateSession, FallbackIntlProvider,
    FallbackTextMeasurer, NullDataProvider, RuntimeProfile, SessionConfig,
};
use std::{rc::Rc, sync::Arc};

#[path = "support/files.rs"]
mod files;
use files::Files;

fn session_for(channel: &str, interface: u32, files: Files) -> EmulateSession {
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
        Arc::new(files),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        Arc::new(FallbackIntlProvider),
        BlizzardBootMode::OfflineMinimal,
        BytecodeCachePolicy::Disabled,
    )
    .expect("session init")
}

#[test]
fn unit_1a_addons_cvar_texture_talents_and_spec_behavior() {
    let mut files = Files::default();
    files.add(
        "DemoAddon",
        "DemoAddon.toc",
        "## Interface: 120107\n## Title: Demo Title\n## Notes: Demo Notes\nmain.lua",
    );
    files.add("DemoAddon", "main.lua", "local _, ns = ...; ns.marker = 42");
    let mut s = session_for("retail", 120107, files);
    s.fire_startup_events().expect("startup");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_AddOns
            assert(C_AddOns.GetAddOnName(1) == "DemoAddon")
            assert(C_AddOns.GetAddOnTitle("DemoAddon") == "Demo Title")
            assert(C_AddOns.GetAddOnNotes("DemoAddon") == "Demo Notes")
            assert(C_AddOns.GetAddOnSecurity("DemoAddon") == "INSECURE")
            assert(C_AddOns.GetAddOnInterfaceVersion("DemoAddon") == 120107)
            assert(C_AddOns.DoesAddOnHaveLoadError("DemoAddon") == false)
            assert(C_AddOns.IsAddOnDefaultEnabled("DemoAddon") == true)
            local tbl = C_AddOns.GetAddOnLocalTable("DemoAddon")
            assert(type(tbl) == "table" and tbl.marker == 42)
            C_AddOns.DisableAllAddOns()
            assert(C_AddOns.GetAddOnEnableState("DemoAddon") == 0)
            C_AddOns.ResetDisabledAddOns()
            assert(C_AddOns.GetAddOnEnableState("DemoAddon") == 2)
            C_AddOns.SaveAddOns()
            C_AddOns.SetAddonVersionCheck(false)
            assert(C_AddOns.IsAddonVersionCheckEnabled() == false)
            C_AddOns.SetAddonVersionCheck(true)
            assert(C_AddOns.IsAddonVersionCheckEnabled() == true)

            -- C_CVar
            C_CVar.SetTempCVar("testTempKey", "abc")
            assert(C_CVar.GetCVar("testTempKey") == "abc")
            C_CVar.RemoveTempCVar("testTempKey")
            assert(C_CVar.GetCVar("testTempKey") == nil)
            C_CVar.SetTempCVar("testTempKey2", "1")
            C_CVar.ResetTestCVars()
            assert(C_CVar.GetCVar("testTempKey2") == nil)

            -- C_Texture
            local f = CreateFrame("Frame", "TexTestFrame", UIParent)
            local tex = f:CreateTexture()
            C_Texture.SetTitleIconTexture(tex, "WoW", 1)
            assert(C_Texture.IsTitleIconTextureReady("WoW", 1) == true)
            local cbOk, cbVal
            C_Texture.GetTitleIconTexture("WoW", 1, function(ok, v) cbOk, cbVal = ok, v end)
            assert(cbOk == true and type(cbVal) == "string")
            C_Texture.ClearTitleIconTexture(tex)
            C_Texture.SetURLTexture(tex, "https://example.invalid/a.png")
            assert(C_Texture.GetBestTitleIconVersion(tex, 1) == 1)
            assert(C_Texture.GetAtlasID("MissingAtlas") == 0)
            assert(type(C_Texture.GetAtlasElements()) == "table")
            assert(C_Texture.GetFilenameFromFileDataID(0) == "")

            -- C_SpecializationInfo & C_ClassTalents
            assert(C_SpecializationInfo.SetSpecialization(2) == true)
            assert(C_SpecializationInfo.GetSpecialization() == 2)
            C_SpecializationInfo.SetActiveSpecGroup(2)
            assert(C_SpecializationInfo.GetActiveSpecGroup() == 2)
            local pvpSlot = C_SpecializationInfo.GetPvpTalentSlotInfo(1)
            assert(type(pvpSlot) == "table" and pvpSlot.enabled == true and pvpSlot.level == 20)
            assert(C_SpecializationInfo.GetPvpTalentSlotInfo(9) == nil)
            local ti = C_SpecializationInfo.GetTalentInfo({tier = 1, column = 2})
            assert(type(ti) == "table" and ti.talentID == 12)
            assert(C_ClassTalents.ViewLoadout({}) == true)
            assert(C_ClassTalents.SaveConfig(9999) == false)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_1b_unit_auras_spell_and_spellbook_behavior() {
    use lychee_emulate::AdminAction;
    let mut s = session_for("retail", 120107, Files::default());
    s.fire_startup_events().expect("startup");
    s.apply_actions(&[
        AdminAction::SetKnownSpell {
            spell_id: 133,
            known: true,
            spell_bank: 0,
            override_spell_id: None,
        },
        AdminAction::SetSpellCooldown {
            spell_id: 133,
            start_time: Some(1.0),
            duration: 12.0,
        },
        AdminAction::ApplyAura {
            unit: "player".into(),
            spell_id: 642,
            name: "Divine Shield".into(),
            applications: 3,
            duration_sec: 10.0,
            is_helpful: true,
            secret_fields: vec![],
        },
    ])
    .expect("seed");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_UnitAuras
            local auras = C_UnitAuras.GetUnitAuras("player", "HELPFUL")
            assert(#auras == 1 and auras[1].spellId == 642)
            local aid = auras[1].auraInstanceID
            local ids = C_UnitAuras.GetUnitAuraInstanceIDs("player", "HELPFUL")
            assert(#ids == 1 and ids[1] == aid)
            assert(C_UnitAuras.IsAuraFilteredOutByInstanceID("player", aid, "HELPFUL") == false)
            assert(C_UnitAuras.IsAuraFilteredOutByInstanceID("player", aid, "HARMFUL") == true)
            assert(type(C_UnitAuras.GetAuraCasterGUID("player", aid)) == "string")
            assert(C_UnitAuras.GetAuraBaseDuration("player", aid, 642) == 10)
            assert(C_UnitAuras.GetAuraApplicationDisplayCount("player", aid, 2, 10) == "3")
            assert(C_UnitAuras.GetAuraApplicationDisplayCount("player", aid, 5, 10) == "")
            assert(C_UnitAuras.AuraIsBigDefensive(642) == true)
            assert(C_UnitAuras.GetAuraDuration("player", aid) ~= nil)
            assert(type(C_UnitAuras.GetAuraDispelTypeColor("player", aid)) == "table")
            C_UnitAuras.CancelAuraByInstanceID("player", aid)
            assert(#C_UnitAuras.GetUnitAuras("player", "HELPFUL") == 0)

            -- C_Spell & C_SpellBook
            assert(C_Spell.GetSpellQueueWindow() == 400)
            assert(C_Spell.IsAutoAttackSpell(6603) == true)
            assert(C_Spell.IsRangedAutoAttackSpell(75) == true)
            C_Spell.SetSpellAutoCastEnabled(133, true)
            local allowed, enabled = C_Spell.GetSpellAutoCast(133)
            assert(allowed == true and enabled == true)
            C_Spell.ToggleSpellAutoCast(133)
            local _, enabled2 = C_Spell.GetSpellAutoCast(133)
            assert(enabled2 == false)
            assert(type(C_Spell.GetSpellLossOfControlCooldownInfo(133)) == "table")
            assert(C_Spell.GetSpellLossOfControlCooldownDuration(133) ~= nil)

            local slot = C_SpellBook.FindSpellBookSlotForSpell(133)
            assert(slot == 1)
            local name = C_SpellBook.GetSpellBookItemName(1, 0)
            assert(type(name) == "string")
            local cd = C_SpellBook.GetSpellBookItemCooldown(1, 0)
            assert(type(cd) == "table" and cd.duration == 12)
            assert(C_SpellBook.GetSpellBookItemLevelLearned(1, 0) == 0)
            local lvlSpells = C_SpellBook.GetCurrentLevelSpells(0)
            assert(#lvlSpells == 1 and lvlSpells[1] == 133)
            assert(C_SpellBook.HasPetSpells() == nil)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_1c_container_currency_player_item_behavior() {
    use lychee_emulate::AdminAction;
    let mut s = session_for("retail", 120107, Files::default());
    s.fire_startup_events().expect("startup");
    s.apply_actions(&[
        AdminAction::SetBagSlot {
            bag: 0,
            slot: 1,
            item_id: Some(6948),
            count: 5,
            item_link: None,
            quality: Some(1),
        },
        AdminAction::SetCurrency {
            currency_id: 1553,
            quantity: 250,
            name: Some("Azerite".into()),
            max_quantity: Some(1000),
        },
    ])
    .expect("seed");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_Container
            assert(C_Container.PlayerHasHearthstone() == 6948)
            assert(C_Container.UseHearthstone() == true)
            local d, md = C_Container.GetContainerItemDurability(0, 1)
            assert(d == 100 and md == 100)
            C_Container.SplitContainerItem(0, 1, 2)
            assert(C_Container.GetContainerItemInfo(0, 1).stackCount == 3)

            -- C_CurrencyInfo
            assert(C_CurrencyInfo.GetCoinText(123456) == "12 Gold, 34 Silver, 56 Copper")
            assert(C_CurrencyInfo.GetCoinIcon(123456) == 133784)
            assert(C_CurrencyInfo.GetAzeriteCurrencyID() == 1553)
            assert(C_CurrencyInfo.GetCurrencyIDFromLink("|cffffffff|Hcurrency:1553|h[Azerite]|h|r") == 1553)
            C_CurrencyInfo.SetCurrencyBackpackByID(1553, true)
            assert(C_CurrencyInfo.GetBackpackCurrencyInfo(1).currencyTypesID == 1553)
            C_CurrencyInfo.SetCurrencyFilter(2)
            assert(C_CurrencyInfo.GetCurrencyFilter() == 2)

            -- C_PlayerInfo
            local clsName, clsFile, clsID = C_PlayerInfo.GetClass({guid = UnitGUID("player")})
            assert(type(clsFile) == "string" and clsID >= 1)
            assert(C_PlayerInfo.HasVisibleInvSlot(1) == true and C_PlayerInfo.HasVisibleInvSlot(99) == false)
            local chData = C_PlayerInfo.GetPlayerCharacterData()
            assert(type(chData) == "table" and type(chData.name) == "string")

            -- C_Item
            local loc = {bagID = 0, slotIndex = 1}
            assert(C_Item.GetItemID(loc) == 6948)
            assert(C_Item.GetStackCount(loc) == 3)
            local guid = C_Item.GetItemGUID(loc)
            assert(type(guid) == "string" and C_Item.GetItemIDByGUID(guid) == 6948)
            assert(C_Item.IsItemGUIDInInventory(guid) == true)
            C_Item.LockItem(loc)
            assert(C_Item.IsLocked(loc) == true)
            C_Item.UnlockItem(loc)
            assert(C_Item.IsLocked(loc) == false)
            assert(C_Item.GetItemInventorySlotKey(1) == "INVTYPE_HEAD")
            C_Item.EquipItemByName(6948, 16)
            assert(C_Item.IsEquippedItem(6948) == true)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_1d_action_bar_and_tooltip_info_behavior() {
    use lychee_emulate::AdminAction;
    let mut s = session_for("retail", 120107, Files::default());
    s.fire_startup_events().expect("startup");
    s.apply_actions(&[
        AdminAction::SetKnownSpell {
            spell_id: 133,
            known: true,
            spell_bank: 0,
            override_spell_id: None,
        },
        AdminAction::SetSpellCooldown {
            spell_id: 133,
            start_time: Some(2.0),
            duration: 15.0,
        },
        AdminAction::SetPetActionSlot {
            slot: 1,
            name: Some("Bite".into()),
            texture: None,
            is_token: false,
            is_active: false,
            auto_cast_allowed: true,
            auto_cast_enabled: false,
            spell_id: Some(17253),
        },
        AdminAction::SetAchievementEarned {
            achievement_id: 42,
            earned: true,
        },
    ])
    .expect("seed");
    let out = s
        .eval_addon_lua(
            r#"
            -- PutActionInSlot via PickupSpell + C_ActionBar
            C_Spell.PickupSpell(133)
            C_ActionBar.PutActionInSlot(1)
            assert(C_ActionBar.GetSpell(1) == 133)
            assert(C_ActionBar.HasSpellActionButtons(133) == true)
            assert(C_ActionBar.IsOnBarOrSpecialBar(133) == true)
            local cd = C_ActionBar.GetActionCooldown(1)
            assert(type(cd) == "table" and cd.duration == 15, "cd=" .. tostring(cd) .. " dur=" .. tostring(cd and cd.duration))
            assert(C_ActionBar.GetActionCooldownDuration(1) ~= nil, "cd_dur nil")
            assert(C_ActionBar.IsAutoCastPetAction(1) == true)
            assert(C_ActionBar.IsEnabledAutoCastPetAction(1) == false)
            C_ActionBar.ToggleAutoCastPetAction(1)
            assert(C_ActionBar.IsEnabledAutoCastPetAction(1) == true)
            assert(C_ActionBar.HasPetActionPetBarIndices(17253) == true)
            assert(C_ActionBar.GetBonusBarIndexForSlot(73) == 7)

            -- C_TooltipInfo
            local ach = C_TooltipInfo.GetAchievementByID(42)
            assert(type(ach) == "table" and ach.lines[2].leftText == "Completed")
            local sb = C_TooltipInfo.GetSpellBookItem(1, 0)
            assert(type(sb) == "table" and sb.id == 133)
            local pet = C_TooltipInfo.GetPetAction(1)
            assert(type(pet) == "table" and pet.lines[1].leftText == "Bite")
            local item = C_TooltipInfo.GetInventoryItemByID(6948)
            assert(type(item) == "table" and item.id == 6948)
            local mm = C_TooltipInfo.GetMinimapMouseover()
            assert(type(mm) == "table" and #mm.lines >= 1)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn unit_1e_map_chat_traits_party_quest_behavior() {
    use lychee_emulate::AdminAction;
    let mut s = session_for("retail", 120107, Files::default());
    s.fire_startup_events().expect("startup");
    s.apply_actions(&[
        AdminAction::SetQuestLogEntry {
            quest_id: 7,
            title: "Kobold Camp Cleanup".into(),
            level: 2,
            is_complete: true,
            is_story: false,
            is_bounty: false,
            is_task: false,
            is_on_map: true,
        },
        AdminAction::SetGroup {
            is_raid: false,
            leader: Some("player".into()),
            members: vec![lychee_emulate::world::GroupMemberSpec {
                unit: "party1".into(),
                name: "Thrall".into(),
                class_file: "SHAMAN".into(),
                level: 70,
                role: Some("HEALER".into()),
                online: true,
                health: Some(1000),
                max_health: Some(1000),
            }],
        },
    ])
    .expect("seed");
    let out = s
        .eval_addon_lua(
            r#"
            -- C_Map waypoint lifecycle + hyperlink round-trip
            assert(C_Map.SetUserWaypoint({ uiMapID = 84, position = { x = 0.5, y = 0.25 } }) == true)
            assert(C_Map.HasUserWaypoint() == true)
            local link = C_Map.GetUserWaypointHyperlink()
            assert(link:find("worldmap:84:5000:2500", 1, true) ~= nil)
            local parsed = C_Map.GetUserWaypointFromHyperlink(link)
            assert(parsed and parsed.uiMapID == 84 and math.abs(parsed.position.x - 0.5) < 0.001)
            local pos = C_Map.GetUserWaypointPositionForMap(84)
            assert(pos and math.abs(pos.y - 0.25) < 0.001)
            assert(C_Map.IsCityMap(84) == true)
            C_Map.ClearUserWaypoint()
            assert(C_Map.HasUserWaypoint() == false)

            -- C_ChatInfo
            local col = C_ChatInfo.GetColorForChatType("GUILD")
            assert(col and col.g == 1.0)
            local rep = C_ChatInfo.ReplaceIconAndGroupExpressions("Pull {skull}", false, false)
            assert(rep:find("UI-RaidTargetingIcon_8", 1, true) ~= nil)
            assert(C_ChatInfo.IsValidCombatFilterName("Raid") == true)
            assert(C_ChatInfo.IsValidCombatFilterName("") == false)
            assert(C_ChatInfo.PerformEmote("dance") == true)

            -- C_Traits staged purchase -> commit -> reset
            assert(C_Traits.CanEditConfig(1) == true)
            assert(C_Traits.PurchaseRank(1, 500) == true)
            assert(C_Traits.ConfigHasStagedChanges(1) == true)
            local purchases, refunds, swaps = C_Traits.GetStagedChanges(1)
            assert(#purchases == 1 and purchases[1] == 500 and #refunds == 0 and #swaps == 0)
            assert(C_Traits.CommitConfig(1) == true)
            assert(C_Traits.ConfigHasStagedChanges(1) == false)
            assert(C_Traits.CanRefundRank(1, 500) == true)
            assert(C_Traits.ResetTree(1, 1) == true)
            assert(C_Traits.ConfigHasStagedChanges(1) == true)
            assert(C_Traits.RollbackConfig(1) == true)
            assert(C_Traits.ConfigHasStagedChanges(1) == false)

            -- C_PartyInfo
            assert(C_PartyInfo.GetMinLevel() == 70)
            assert(C_PartyInfo.DoCountdown(5) == true)
            assert(C_PartyInfo.SetLootMethod(1) == true)
            C_PartyInfo.ConvertToRaid()
            assert(C_PartyInfo.SetEveryoneIsAssistant(true) == true)
            C_PartyInfo.DoReadyCheck()
            C_PartyInfo.ConfirmReadyCheck(true)
            C_PartyInfo.LeaveParty()

            -- C_QuestLog
            assert(C_QuestLog.GetQuestIDForLogIndex(1) == 7)
            assert(C_QuestLog.GetTitleForLogIndex(1) == "Kobold Camp Cleanup")
            assert(C_QuestLog.ReadyForTurnIn(7) == true)
            assert(C_QuestLog.AddWorldQuestWatch(9001, 1) == true)
            assert(C_QuestLog.GetNumWorldQuestWatches() == 1)
            assert(C_QuestLog.GetQuestIDForWorldQuestWatchIndex(1) == 9001)
            assert(C_QuestLog.RemoveWorldQuestWatch(9001) == true)
            C_QuestLog.SetSelectedQuest(7)
            assert(C_QuestLog.GetSelectedQuest() == 7)
            C_QuestLog.SetAbandonQuest()
            assert(C_QuestLog.GetAbandonQuest() == 7)
            C_QuestLog.AbandonQuest()
            assert(C_QuestLog.IsOnQuest(7) == false)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}
