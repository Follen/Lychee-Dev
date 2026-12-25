use lychee_emulate::{
    AlignmentLevel, FallbackIntlProvider, FallbackTextMeasurer, NullDataProvider, RuntimeProfile,
    SimState, WowLuaEnv,
};
use lychee_lua_vm::{
    LuaApiMut, LuaResult, Val,
    vm::{closure::Closure, state::LuaState},
};
use std::{collections::BTreeSet, rc::Rc, sync::Arc};

#[path = "support/files.rs"]
mod files;
use files::Files;

const PROFILES: [(&str, u32); 6] = [
    ("retail", 120_107),
    ("forever", 16_001),
    ("classic", 50_504),
    ("titan", 30_403),
    ("anniversary", 20_505),
    ("classic-era", 11_508),
];

fn environment(channel: &str, interface: u32, files: Files) -> LuaResult<WowLuaEnv> {
    let profile = RuntimeProfile::from_channel_alias(
        channel,
        "",
        0,
        interface,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    WowLuaEnv::new(SimState::new(
        profile,
        Arc::new(files),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        Arc::new(FallbackIntlProvider),
    )?)
}

fn has_native_member(state: &mut LuaState, namespace: &str) -> bool {
    let Val::Table(api) = state.get_global_val(namespace) else {
        return false;
    };
    state
        .gc
        .tables
        .get(api)
        .unwrap()
        .hash_entries()
        .into_iter()
        .any(|(key, value)| {
            let (Val::Str(key), Val::Function(function)) = (key, value) else {
                return false;
            };
            let name = state.gc.string_arena.get(key).unwrap().data();
            let named_native = |value| match value {
                Val::Function(f) => state
                    .gc
                    .closures
                    .get(f)
                    .and_then(Closure::as_rust)
                    .is_some_and(|native| native.name.as_bytes() == name),
                _ => false,
            };
            // The optional stub dispatcher captures the original native method alongside its own dispatch function.
            match state.gc.closures.get(function) {
                Some(Closure::Lua(wrapper)) => wrapper.upvalues.iter().any(|upvalue| {
                    named_native(state.gc.upvalues.get(*upvalue).unwrap().get(&state.stack))
                }),
                _ => named_native(value),
            }
        })
}

#[test]
fn deferred_namespace_reflection_and_secure_identity() -> LuaResult<()> {
    use lychee_emulate::lua_api::methods::{registry_get, table_get_static};
    let mut env = environment("retail", 120_107, Files::default())?;
    let state = env.lua.state_mut();
    let secure = registry_get(state, "addon.secure");
    let public = Val::Table(state.global);
    let Val::Table(shell) = table_get_static(state, public, "C_ChromieTime") else {
        panic!("missing namespace")
    };
    assert_eq!(
        state.gc.tables.get(shell).unwrap().deferred_fields_name(),
        Some("C_ChromieTime")
    );
    state.set_global_val("ProbeSecure", secure)?;
    env.exec(
        r#"
        local ns = rawget(_G, "C_ChromieTime")
        local seen = false
        for k,v in pairs(_G) do
            if k == "C_ChromieTime" then assert(rawequal(ns, v)); seen = true end
        end
        assert(seen)
        local saved = rawget(ns, "CloseUI")
        assert(type(saved) == "function")
        rawset(ns, "CloseUI", nil)
        local secure = rawget(ProbeSecure, "C_ChromieTime")
        assert(not rawequal(secure, ns))
        assert(rawequal(rawget(secure, "CloseUI"), saved))
        assert(ns.CloseUI == nil)
        local count = 0
        for k,v in pairs(secure) do count = count + 1 end
        assert(count == 4)
        collectgarbage()
        assert(rawequal(secure.CloseUI, saved))
    "#,
    )
}

#[test]
fn all_246_ordinary_namespaces_have_native_members_across_six_profiles() -> LuaResult<()> {
    let mut ordinary: BTreeSet<_> = include_str!("fixtures/upstream-rust-namespaces.txt")
        .lines()
        .collect();
    assert_eq!(ordinary.len(), 248);
    for protected in ["C_CombatLogSecure", "C_StoreSecure"] {
        assert!(ordinary.remove(protected));
    }
    let mut found = BTreeSet::new();
    for (channel, interface) in PROFILES {
        let mut env = environment(channel, interface, Files::default())?;
        let present: Vec<_> = ordinary
            .iter()
            .copied()
            .filter(|ns| has_native_member(env.lua.state_mut(), ns))
            .collect();
        println!("{channel}: {}/246", present.len());
        found.extend(present);
    }
    assert_eq!(
        ordinary.difference(&found).collect::<Vec<_>>(),
        Vec::<&&str>::new()
    );
    Ok(())
}

#[test]
fn protected_namespaces_enforce_addon_access_on_each_profile() -> LuaResult<()> {
    for (channel, interface) in PROFILES {
        let mut files = Files::default();
        files.add(
            "Blizzard_Parity",
            "Blizzard_Parity.toc",
            "check.lua [LoadIntoEnvironment secure]",
        );
        files.add(
            "Blizzard_Parity",
            "check.lua",
            r#"
            assert(issecure())
            assert(C_CombatLogSecure.GetEntryCount() == 0)
            assert(C_StoreSecure.GetCurrentRealmCategory() == 7)
            C_Tutorial.AcknowledgeTutorial(31)
        "#,
        );
        files.add("ParityAddon", "ParityAddon.toc", "check.lua");
        files.add(
            "ParityAddon",
            "check.lua",
            r#"
            assert(not issecure() and rawget(_G, "C_CombatLogSecure") == nil)
            assert(select('#', C_StoreSecure.GetCurrentRealmCategory()) == 0)
            C_Tutorial.AcknowledgeTutorial(32)
        "#,
        );
        let mut env = environment(channel, interface, files)?;
        env.state.borrow_mut().gameplay.services.realm_category = 7;
        for addon in ["Blizzard_Parity", "ParityAddon"] {
            env.load_addon(addon)
                .unwrap_or_else(|e| panic!("{channel} {addon}: {e}"));
        }
        assert!(
            env.state.borrow().lua_errors.is_empty(),
            "{channel}: {:?}",
            env.state.borrow().lua_errors
        );
        env.exec("assert(C_Tutorial.HasSeenTutorial(31) and C_Tutorial.HasSeenTutorial(32))")?;
    }
    Ok(())
}

#[test]
fn all_21_namespaces_return_typed_results_on_supported_profiles() -> LuaResult<()> {
    for (channel, interface) in PROFILES {
        let mut env = environment(channel, interface, Files::default())?;
        let modern = matches!(channel, "retail" | "forever");
        {
            let mut state = env.state.borrow_mut();
            state.gameplay.invasions.insert(17, 31);
            state.gameplay.loot_rolls.insert(7, 42.0);
            state
                .gameplay
                .profession_spec_inputs
                .tab_states
                .insert(6, 2);
        }
        for (ns, present, probe) in [
            (
                "C_AuctionHouse",
                true,
                "assert(api.MakeItemKey(17).itemID == 17)",
            ),
            (
                "C_BehavioralMessaging",
                modern,
                "assert(select('#', api.SendNotificationReceipt(17, 2, 3)) == 0)",
            ),
            (
                "C_CharacterCreation",
                modern,
                "api.SetCharacterCreateType(2); assert(api.GetCharacterCreateType() == 2)",
            ),
            (
                "C_ChromieTime",
                modern,
                "assert(type(api.GetChromieTimeExpansionOptions()) == 'table')",
            ),
            (
                "C_ContributionCollector",
                modern,
                "assert(#api.GetContributionCollectorsForMap(12) == 0)",
            ),
            (
                "C_CreatureInfo",
                true,
                "assert(api.GetClassInfo(1).classFile == 'WARRIOR')",
            ),
            (
                "C_Heirloom",
                true,
                "api.SetCollectedHeirloomFilter(false); assert(api.GetCollectedHeirloomFilter() == false)",
            ),
            (
                "C_InvasionInfo",
                modern,
                "assert(api.GetInvasionForUiMapID(17) == 31)",
            ),
            (
                "C_IslandsQueue",
                modern,
                "assert(type(api.GetIslandDifficultyInfo()) == 'table')",
            ),
            (
                "C_ItemUpgrade",
                true,
                "assert(select('#', api.ClearItemUpgrade()) == 0)",
            ),
            (
                "C_Loot",
                modern,
                "assert(api.GetLootRollDuration(7) == 42 and api.GetLootRollDuration(8) == nil)",
            ),
            (
                "C_LootJournal",
                modern,
                "assert(type(api.GetItemSets()) == 'table')",
            ),
            ("C_NewItems", true, "assert(api.IsNewItem(0, 1) == false)"),
            (
                "C_ProfSpecs",
                modern,
                "assert(api.GetStateForTab(6, 1) == 2)",
            ),
            (
                "C_RaidLocks",
                modern,
                "assert(api.IsEncounterComplete(2, 17) == false)",
            ),
            (
                "C_SecureTransfer",
                modern,
                "assert(type(api.ShouldShowTradeOfferWarning()) == 'boolean')",
            ),
            (
                "C_SharedCharacterServices",
                channel == "retail",
                "assert(type(api.GetUpgradeDistributions()) == 'table')",
            ),
            (
                "C_Social",
                true,
                "C_FriendList.AddFriend('Lea'); assert(api.GetFriends()[1].name == 'Lea')",
            ),
            (
                "C_Soulbinds",
                true,
                "assert(type(api.GetActiveSoulbindID()) == 'number')",
            ),
            (
                "C_Tutorial",
                true,
                "api.SetTutorialFlag(11, true); assert(api.HasSeenTutorial(11)); api.SetTutorialFlag(11, false); assert(not api.HasSeenTutorial(11))",
            ),
            (
                "C_VideoOptions",
                modern,
                "local a=api.GetGxAdapterInfo()[1]; assert(type(a.name)=='string' and type(a.isExternal)=='boolean' and type(a.isLowPower)=='boolean')",
            ),
        ] {
            let probe = if present {
                format!("assert(type(api) == 'table'); {probe}")
            } else {
                String::from("assert(api == nil)")
            };
            env.exec(&format!("local api = rawget(_G, '{ns}'); {probe}"))
                .unwrap_or_else(|e| panic!("{channel} {ns}: {e}"));
        }
        if modern {
            let state = env.state.borrow();
            let receipts = &state.gameplay.behavioral_messaging_receipts;
            assert_eq!(receipts.len(), 1);
            assert_eq!(
                (
                    receipts[0].db_id,
                    receipts[0].open_time_seconds,
                    receipts[0].read_time_seconds
                ),
                (17, 2., 3.)
            );
        }
    }
    Ok(())
}

#[test]
fn window_size_and_auction_favorites_round_trip() -> LuaResult<()> {
    for (channel, interface) in PROFILES[..2].iter().copied() {
        let mut env = environment(channel, interface, Files::default())?;
        env.exec(
            r#"
            local video = C_VideoOptions
            local default = video.GetDefaultGameWindowSize()
            assert(default.x > 0 and default.y > 0)
            local sizes = video.GetGameWindowSizes()
            assert(#sizes > 0 and sizes[1].x > 0 and sizes[1].y > 0)
            video.SetGameWindowSize(1280, 720)
            local size = video.GetCurrentGameWindowSize()
            local width, height = GetPhysicalScreenSize()
            assert(size.x == 1280 and size.y == 720 and width == size.x and height == size.y)
            assert(not pcall(video.SetGameWindowSize, 1e-100, 720))
            assert(video.GetCurrentGameWindowSize().x == 1280)
            local ah = C_AuctionHouse
            local key = ah.MakeItemKey(19019, 80, 1, 0)
            local other = ah.MakeItemKey(19019, 80, 2, 0)
            assert(not ah.HasFavorites())
            ah.SetFavoriteItem(key, true)
            assert(ah.HasFavorites() and ah.IsFavoriteItem(key) and not ah.IsFavoriteItem(other))
            ah.SetFavoriteItem(key, false)
            assert(not ah.HasFavorites() and not ah.IsFavoriteItem(key))
        "#,
        )?;
    }
    Ok(())
}

#[test]
fn looted_items_are_marked_and_cleared_per_bag_slot() -> LuaResult<()> {
    let mut env = environment("forever", 16_001, Files::default())?;
    {
        let mut state = env.state.borrow_mut();
        state.bags.insert(0, vec![None, None]);
        state.gameplay.pending_loot = Some(vec![Some((101, 3)), Some((102, 2))]);
        state.gameplay.legacy_loot_mode = true;
        state.gameplay.group.loot_method = Some(3);
    }
    env.exec(
        r#"
        assert(C_Loot.IsLegacyLootModeEnabled() and C_PartyInfo.GetLootMethod() == 3)
        C_LootFrame.TryAutoLoot()
        assert(C_Container.GetContainerItemID(0, 1) == 101)
        assert(C_Container.GetContainerItemID(0, 2) == 102)
        assert(C_NewItems.IsNewItem(0, 1) and C_NewItems.IsNewItem(0, 2))
        C_NewItems.RemoveNewItem(0, 1)
        assert(not C_NewItems.IsNewItem(0, 1) and C_NewItems.IsNewItem(0, 2))
        C_NewItems.ClearAll()
        assert(not C_NewItems.IsNewItem(0, 2))
    "#,
    )
}

#[test]
fn race_info_round_trips_player_race_ids_and_factions() -> LuaResult<()> {
    let mut env = environment("retail", 120_107, Files::default())?;
    for (index, expected_faction) in [
        (0, "Alliance"),
        (8, "Horde"),
        (9, "Alliance"),
        (10, "Alliance"),
        (11, "Horde"),
        (12, "Neutral"),
        (13, "Alliance"),
        (14, "Horde"),
    ] {
        env.state.borrow_mut().gameplay.player_race_index = index;
        env.exec(&format!(
            r#"
            local name, file, id = UnitRace('player')
            local race = C_CreatureInfo.GetRaceInfo(id)
            assert(race.raceID == id and race.raceName == name and race.clientFileString == file)
            assert(C_CreatureInfo.GetFactionInfo(id).groupTag == '{expected_faction}')
        "#
        ))
        .unwrap_or_else(|e| panic!("player race index {index}: {e}"));
    }
    env.exec(
        r#"
        local api = C_CreatureInfo
        assert(api.GetRaceInfo(99999) == nil and api.GetFactionInfo(99999) == nil)
        assert(api.GetClassInfo(99999) == nil)
        for _, id in ipairs(api.GetCreatureTypeIDs()) do
            assert(api.GetCreatureTypeInfo(id).id == id)
        end
        for _, race in ipairs({{25, 'Alliance'}, {26, 'Horde'}, {70, 'Horde'}, {85, 'Alliance'}}) do
            assert(api.GetRaceInfo(race[1]).raceID == race[1])
            assert(api.GetFactionInfo(race[1]).groupTag == race[2])
        end
    "#,
    )
}

#[test]
fn classic_calendar_deferred_lookup_preserves_all_day_event_queries() -> LuaResult<()> {
    for (channel, interface) in [("classic", 50_504), ("classic-era", 11_508)] {
        for first in ["GetNumPendingInvites", "GetEventIndexInfo"] {
            let mut env = environment(channel, interface, Files::default())?;
            assert!(
                !env.state
                    .borrow()
                    .profile
                    .source_family
                    .is_mainline_family(),
                "{channel} must exercise the non-Mainline deferred C_Calendar path"
            );
            env.exec(&format!(
                r#"
                assert(type(C_Calendar['{first}']) == 'function')
                for _, name in ipairs({{
                    'GetNumPendingInvites',
                    'GetEventIndexInfo',
                    'GetNumDayEvents',
                    'GetDayEvent',
                }}) do
                    assert(type(C_Calendar[name]) == 'function', 'missing ' .. name)
                end
                assert(type(C_Calendar.GetNumPendingInvites()) == 'number')
                assert(type(C_Calendar.GetNumDayEvents(0, 1)) == 'number')
                assert(C_Calendar.GetDayEvent(0, 1, 1) == nil)
                assert(C_Calendar.GetEventIndexInfo(1, 0, 1) == nil)
            "#
            ))
            .unwrap_or_else(|e| panic!("{channel} first lookup {first}: {e}"));
        }
    }
    Ok(())
}
