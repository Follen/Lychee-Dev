use lychee_emulate::*;
use lychee_lua_vm::LuaResult;
use std::{cmp::Ordering, rc::Rc, sync::Arc};
#[path = "support/files.rs"]
mod files;
use files::Files;

fn environment_with(
    profile: RuntimeProfile,
    files: Files,
    intl: Arc<dyn IntlProvider>,
) -> LuaResult<WowLuaEnv> {
    WowLuaEnv::new(SimState::new(
        profile,
        Arc::new(files),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        intl,
    )?)
}

fn environment(files: Files) -> LuaResult<WowLuaEnv> {
    environment_with(
        RuntimeProfile::retail_default_zhcn(),
        files,
        Arc::new(FallbackIntlProvider),
    )
}

fn channel_profiles() -> impl Iterator<Item = (&'static str, RuntimeProfile)> {
    [
        ("retail", 120107),
        ("forever", 16001),
        ("classic", 50504),
        ("titan", 30403),
        ("anniversary", 20505),
        ("classic-era", 11508),
    ]
    .into_iter()
    .map(|(channel, interface)| {
        let profile = RuntimeProfile::from_channel_alias(
            channel,
            "",
            0,
            interface,
            "enUS",
            AlignmentLevel::InterfaceOnly,
        )
        .unwrap();
        (channel, profile)
    })
}

#[test]
fn ace_libraries_initialize_enable_save_and_dispatch() -> LuaResult<()> {
    let mut files = Files::default();
    // WoWUIDev/Ace3@8767719942600158bd696f759391a6e0af8ad2b6. See fixtures/ace3/LICENSE.txt.
    let libs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ace3");
    let members = [
        "LibStub",
        "CallbackHandler-1.0",
        "AceAddon-3.0",
        "AceEvent-3.0",
        "AceDB-3.0",
    ];
    let mut toc = String::new();
    for name in members {
        let path = format!("{name}/{name}.lua");
        files.add(
            "Ace3",
            &path,
            std::fs::read(libs.join(&path)).expect("vendored Ace3 test fixture"),
        );
        toc.push_str(&path);
        toc.push('\n');
    }
    files.add("Ace3", "Ace3.toc", toc);
    files.add(
        "Example",
        "Example_Mainline.toc",
        "## RequiredDep: Ace3\n## SavedVariables: ExampleDB\ninit.lua",
    );
    files.add(
        "Example",
        "init.lua",
        r#"
        local name=...
        Example=LibStub("AceAddon-3.0"):NewAddon(name,"AceEvent-3.0")
        function Example:OnInitialize()
            assert(not IsLoggedIn())
            self.db=LibStub("AceDB-3.0"):New("ExampleDB",{profile={count=0}},true)
            self.db.profile.count=self.db.profile.count+1
            self.initialized=true
        end
        function Example:OnEnable()
            assert(self.initialized and IsLoggedIn())
            self:RegisterMessage("EXAMPLE_CHANGE","OnChange"); self.enabled=true
        end
        function Example:OnChange(_,value) self.db.profile.count=value end
        SLASH_EXAMPLE1="/example"
        SlashCmdList.EXAMPLE=function(arg) Example:SendMessage("EXAMPLE_CHANGE",tonumber(arg)) end
    "#,
    );
    let mut env = environment(files)?;
    env.state.borrow_mut().saved_variables.import(
        "Example",
        false,
        "ExampleDB={profiles={Default={count=6}}}".into(),
    );
    env.boot()?;
    assert!(
        env.state.borrow().lua_errors.is_empty(),
        "{:?}",
        env.state.borrow().lua_errors
    );
    env.exec("assert(Example.name=='Example' and Example.initialized and Example.enabled and ExampleDB.profiles.Default.count==7)")?;
    assert!(env.dispatch_slash("/EXAMPLE 42")?);
    env.exec("assert(ExampleDB.profiles.Default.count==42)")?;
    env.capture_saved_variables("Example")?;
    assert!(
        env.state
            .borrow()
            .saved_variables
            .image("Example", false)
            .unwrap()
            .contains("42")
    );
    assert!(env.state.borrow().lua_errors.is_empty());
    Ok(())
}

struct RecordingIntl;
impl IntlProvider for RecordingIntl {
    fn format_number(&self, locale: &str, n: f64) -> Option<String> {
        Some(format!("{locale} {n}"))
    }
    fn format_percent(&self, locale: &str, n: f64) -> Option<String> {
        Some(format!("{locale} {n}%"))
    }
    fn compare_collation(&self, locale: &str, a: &str, b: &str) -> Option<Ordering> {
        assert_eq!(locale, "zhCN");
        Some(b.cmp(a))
    }
}
#[test]
fn catalog_adds_data_and_events_without_fabricating_functions() -> LuaResult<()> {
    let mut files = Files::default();
    let mut catalog = ApiCatalogOverlay::default();
    catalog
        .enums
        .entry("TestMode".into())
        .or_default()
        .insert("Live".into(), 47.into());
    catalog
        .constants
        .entry("Test".into())
        .or_default()
        .insert("Label".into(), "hello".into());
    catalog.global_functions.insert("secretwrap".into());
    catalog
        .global_functions
        .insert("UnimplementedGlobal".into());
    catalog.events.insert("TEST_CATALOG_EVENT".into());
    catalog
        .namespaces
        .insert("C_NotImplemented".into(), vec!["DoWork".into()]);
    catalog
        .namespaces
        .insert("C_AddOns".into(), vec!["MissingMethod".into()]);
    files.1 = Some(Arc::new(catalog));
    let mut env = environment_with(
        RuntimeProfile::retail_default_zhcn(),
        files,
        Arc::new(RecordingIntl),
    )?;
    assert!(env.api_gaps().contains(&"C_NotImplemented.DoWork".into()));
    env.exec(
        r#"
        assert(Enum.TestMode.Live==47 and Constants.Test.Label=="hello")
        assert(C_NotImplemented==nil and C_AddOns.MissingMethod==nil and UnimplementedGlobal==nil)
        assert(issecretvalue(secretwrap("cast")) and secretunwrap==nil)
        assert(C_Intl.GetCurrentLocale()=="zhCN")
        assert(C_Intl.FormatNumber(3.5,0)=="zhCN 3.5" and C_Intl.FormatNumber(0.5,2)=="zhCN 0.5%")
        assert(C_Intl.CompareStrings("a","b",2)==1)
        local f=CreateFrame("Frame");f:RegisterEvent("TEST_CATALOG_EVENT")
        assert(f:IsEventRegistered("TEST_CATALOG_EVENT"))
    "#,
    )
}
#[test]
fn lod_loads_reentrantly_and_reports_failures() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Demo", "Demo.toc", "main.lua");
    files.add(
        "Demo",
        "main.lua",
        r#"
        local f=CreateFrame("Frame")
        f:RegisterEvent("ADDON_LOADED")
        f:SetScript("OnEvent",function(_,_,name)
            if name=="Demo" then assert(C_AddOns.LoadAddOn("One")) end
            if name=="Parent" then error("post-load listener") end
        end)
    "#,
    );
    for (name, body) in [
        ("One", "assert(C_AddOns.LoadAddOn('Two')); one=two+1"),
        ("Two", "two=(two or 0)+1"),
        (
            "Broken",
            "assert(C_AddOns.LoadAddOn('Broken')); local _,done=C_AddOns.IsAddOnLoaded('Broken'); assert(not done); error('fixture failure')",
        ),
    ] {
        files.add(name, &format!("{name}.toc"), "## LoadOnDemand: 1\nmain.lua");
        files.add(name, "main.lua", body);
    }
    files.add("Parent", "Parent.toc", "## LoadOnDemand: 1\nmain.lua");
    files.add("Parent", "main.lua", "assert(C_AddOns.LoadAddOn('Parent'))");
    files.add(
        "Follower",
        "Follower.toc",
        "## LoadOnDemand: 1\n## LoadWith: Parent\nmain.lua",
    );
    files.add("Follower", "main.lua", "error('failed follower')");
    let mut env = environment(files)?;
    env.boot()?;
    env.exec(
        r#"
        assert(C_AddOns.LoadAddOn("Parent") and select(2,C_AddOns.IsAddOnLoaded("Parent")))
        assert(not C_AddOns.IsAddOnLoaded("Follower"))
        assert(one==2 and two==1 and C_AddOns.IsAddOnLoaded("One"))
        assert(C_AddOns.LoadAddOn("Two") and two==1)
        local ok,reason=C_AddOns.LoadAddOn("Absent"); assert(not ok and reason:find("MISSING"))
        ok,reason=C_AddOns.LoadAddOn("Broken"); assert(not ok and reason:find("fixture failure"))
        assert(not C_AddOns.IsAddOnLoaded("Broken") and not C_AddOns.IsAddOnLoaded("Absent"))
    "#,
    )?;
    let state = env.state.borrow();
    for diagnostic in ["failed follower", "post-load listener"] {
        assert!(state.lua_errors.iter().any(|e| e.contains(diagnostic)));
    }
    Ok(())
}

#[test]
fn game_modes_select_eager_modules_and_preserve_lod() -> LuaResult<()> {
    for mode in [
        BlizzardBootMode::FullGame,
        BlizzardBootMode::CoreClosure,
        BlizzardBootMode::OfflineMinimal,
    ] {
        let mut files = Files::default();
        for (name, flags) in [
            (
                "Blizzard_SharedXMLBase",
                "## RequiredDeps: Blizzard_Library",
            ),
            ("Blizzard_Library", "## LoadOnDemand: 1"),
            (
                "Blizzard_Extra",
                "## AllowLoad: Game\n## RequiredDeps: Blizzard_ExtraPartner",
            ),
            ("Blizzard_ExtraPartner", "## RequiredDeps: Blizzard_Extra"),
            ("Blizzard_Login", "## AllowLoad: Glue"),
            ("Blizzard_NotYet", "## LoadOnDemand: 1"),
        ] {
            files.add(name, &format!("{name}.toc"), flags);
        }
        files.add("Example", "Example.toc", "init.lua");
        files.add("Example", "init.lua", "addonName=(...)");
        let mut env = environment(files)?;
        assert_eq!(env.state.borrow().boot_mode, BlizzardBootMode::FullGame);
        env.state.borrow_mut().boot_mode = mode;
        env.boot()?;
        let sim = env.state.borrow();
        assert_eq!(
            sim.addons.is_loaded("Blizzard_SharedXMLBase"),
            mode != BlizzardBootMode::OfflineMinimal
        );
        assert_eq!(
            sim.addons.is_loaded("Blizzard_Library"),
            mode != BlizzardBootMode::OfflineMinimal
        );
        assert_eq!(
            sim.addons.is_loaded("Blizzard_Extra"),
            mode == BlizzardBootMode::FullGame
        );
        assert_eq!(
            sim.addons.is_loaded("Blizzard_ExtraPartner"),
            mode == BlizzardBootMode::FullGame
        );
        assert!(
            !sim.addons.is_loaded("Blizzard_Login") && !sim.addons.is_loaded("Blizzard_NotYet")
        );
        drop(sim);
        env.exec("assert(addonName=='Example' and A_Admin==nil)")?;
    }
    Ok(())
}

#[test]
fn stock_library_replays_once_in_its_own_environment() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Library",
        "Blizzard_Library.toc",
        "lib.lua\nframe.xml",
    );
    files.add(
        "Blizzard_Library",
        "lib.lua",
        "Library = { count = (Library and Library.count or 0) + 1 }",
    );
    files.add("Blizzard_Library","frame.xml",r#"<Ui><Frame name="LibraryWidget"><Scripts><OnLoad>xmlLoads=(xmlLoads or 0)+1</OnLoad></Scripts></Frame></Ui>"#);
    for (i, name) in ["Blizzard_SecureA", "Blizzard_SecureB"].iter().enumerate() {
        files.add(
            name,
            &format!("{name}.toc"),
            "## RequiredDeps: Blizzard_Library\n## UseSecureEnvironment: 1\ninit.lua",
        );
        files.add(
            name,
            "init.lua",
            format!(
                "assert(Library.count=={});Library.count=Library.count+1",
                i + 1
            ),
        );
    }
    let mut env = environment(files)?;
    env.boot()?;
    env.exec("assert(Library.count==1 and xmlLoads==1 and LibraryWidget)")
}

#[test]
fn imports_resolve_relative_to_the_calling_module() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Library", "Library.toc", "value.lua");
    files.add("Library", "value.lua", "return { answer = 42 }");
    files.add(
        "Demo",
        "Demo.toc",
        "## RequiredDeps: Library\nsub/value.lua\nsub/main.lua",
    );
    files.add("Demo", "sub/value.lua", "return 7");
    files.add(
        "Demo",
        "sub/main.lua",
        r#"
        function ReadModuleValues()
            assert(import(".value") == 7)
            assert(import("Library.value").answer == 42)
            assert(not pcall(import, "Other.value"))
        end
        ReadModuleValues()
    "#,
    );
    let mut env = environment(files)?;
    env.boot()?;
    env.exec("ReadModuleValues()")
}

#[test]
fn rust_families_and_cached_stubs() -> LuaResult<()> {
    use std::{fs, path::Path};
    fn check(dir: &Path) -> usize {
        let mut count = 0;
        for file in fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                count += check(&path);
                continue;
            }
            assert_ne!(
                path.extension().and_then(|v| v.to_str()),
                Some("lua"),
                "{}",
                path.display()
            );
            if path.extension().and_then(|v| v.to_str()) == Some("rs")
                && path.file_stem().unwrap() != "mod"
            {
                count += 1;
            }
        }
        count
    }
    assert!(check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c_api")) >= 12);
    let mut env = environment(Files::default())?;
    // Query the same dispatcher that addons call and inspect its captured native function.
    use lychee_lua_vm::{
        LuaApiMut, Val,
        vm::closure::{Closure, UpvalueState},
    };
    for (namespace, method) in [
        ("C_System", "GetFrameStack"),
        ("C_EquipmentSet", "GetEquipmentSetIDs"),
        ("C_TransmogCollection", "GetCustomSets"),
        ("C_TransmogSets", "GetAllSets"),
        ("C_ClassTalents", "GetActiveConfigID"),
        ("C_TaxiMap", "GetAllTaxiNodes"),
        ("C_FriendList", "GetNumFriends"),
        ("C_BattleNet", "GetFriendAccountInfo"),
        ("C_Ping", "GetDefaultPingOptions"),
        ("C_PetJournal", "GetOwnedPetIDs"),
        ("C_Calendar", "GetNumDayEvents"),
        ("C_WeeklyRewards", "HasInteraction"),
        ("C_MajorFactions", "GetMajorFactionIDs"),
        ("C_Reputation", "GetNumFactions"),
        ("C_PerksActivities", "GetTrackedPerksActivities"),
        ("C_DelvesUI", "GetActiveDelveTier"),
        ("C_ScenarioInfo", "GetScenarioInfo"),
        ("C_EncounterJournal", "GetInstanceInfo"),
    ] {
        let s = env.lua.state_mut();
        let ns = s.get_global_val(namespace);
        let key = Val::Str(s.gc.intern_string(method.as_bytes()));
        let Val::Function(f) = s.gettable(ns, key)? else {
            panic!("missing {namespace}.{method}")
        };
        let Some(Closure::Lua(wrapper)) = s.gc.closures.get(f) else {
            panic!("{namespace}.{method} has no dispatcher")
        };
        let idx = wrapper
            .proto
            .upvalue_names
            .iter()
            .position(|name| name == "original")
            .expect("dispatcher original");
        let capture =
            s.gc.upvalues
                .get(wrapper.upvalues[idx])
                .expect("live upvalue");
        let UpvalueState::Closed {
            value: Val::Function(original),
        } = capture.state
        else {
            panic!("{namespace}.{method} has no implementation")
        };
        assert!(
            s.gc.closures.get(original).is_some_and(Closure::is_rust),
            "{namespace}.{method} must call Rust"
        );
    }
    env.exec(r#"
        local spell,quality,class,club=C_Spell.GetSpellName,C_Item.GetItemQualityColor,C_ClassColor.GetClassColor,C_Club.GetInvitationCandidates
        function check_methods(stubbed)
            if stubbed then
                assert(spell(42)=='stub' and quality(1)=='stub' and class('MAGE')=='stub' and club('',5,0,true,'1')=='stub')
            else
                assert(spell(42)==nil and select(4,quality(1))=='ffffffff' and class('MAGE').b>0 and type(club('',5,0,true,'1'))=='table')
            end
        end
        check_methods(false)
    "#)?;
    for path in [
        "C_Spell.GetSpellName",
        "C_Item.GetItemQualityColor",
        "C_ClassColor.GetClassColor",
        "C_Club.GetInvitationCandidates",
    ] {
        env.apply_stub(AdminAction::StubApi {
            api: path.to_owned(),
            returns: vec!["stub".into()],
            sequence: vec![],
            match_args: None,
            provenance: DataProvenance::SyntheticSeed,
        })?;
    }
    env.exec("check_methods(true)")?;
    env.apply_stub(AdminAction::ClearApiStub { api: None })?;
    env.exec("check_methods(false)")
}

#[test]
fn modeled_query_families_preserve_state_and_absence() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        SetMerchantFilter(7)
        assert(GetMerchantFilter() == 7)
        ResetSetMerchantFilter()
        assert(GetMerchantFilter() == LE_LOOT_FILTER_CLASS)
        local button = CreateFrame("Button")
        button:LockHighlight()
        assert(button:IsHighlightLocked())
        button:UnlockHighlight()
        assert(not button:IsHighlightLocked())
        button:SetHighlightLocked(true)
        assert(button:IsHighlightLocked())
        local ids, levels = {9123}, {4}
        local actualIDs, actualLevels = C_PetJournal.GetPetAbilityList(92781, ids, levels)
        assert(actualIDs == ids and actualLevels == levels)
        assert(#ids == 0 and #levels == 0 and C_PetJournal.GetPetAbilityInfo(9123) == nil)
        assert(GetChatTypeIndex("SMART_WHISPER") == GetChatTypeIndex("WHISPER"))
        assert(C_ChatInfo.GetChatTypeName(GetChatTypeIndex("CHANNEL11")) == "CHANNEL11")
    "#,
    )
}

#[test]
fn classic_font_string_pool_reuses_regions() -> LuaResult<()> {
    let profile = RuntimeProfile::from_channel_alias(
        "classic-era",
        "1.15.8",
        70577,
        11508,
        "zhCN",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
    env.exec(
        r#"
        local frame=CreateFrame("Frame")
        local text=frame:CreateFontString()
        text:SetPoint("CENTER",frame)
        text:SetSize(100,20)
        text:SetText("old text")
        text:SetToDefaults()
        text:ClearText()
        text:SetNonSpaceWrap(true)
        assert(text:CanNonSpaceWrap() and text:GetNumPoints()==0)
        text:SetNonSpaceWrap(false)
        assert(not text:CanNonSpaceWrap())
    "#,
    )
}

#[test]
fn macro_storage_and_line_dispatch_share_the_client_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        local one = CreateMacro("One", 134400, "/first", false)
        local two = CreateMacro("Two", 134400, "/second", false)
        assert(GetMacroIndexByName("Two") == two)
        EditMacro(two, nil, nil, "/alpha\n/beta")
        PickupMacro(two)
        local lines = {}
        C_Macro.SetMacroExecuteLineCallback(function(line) table.insert(lines,line) end)
        C_Macro.RunMacroText(GetMacroBody(two))
        assert(#lines == 2 and lines[1] == "/alpha" and lines[2] == "/beta")
        DeleteMacro(one)
        assert(GetMacroIndexByName("Two") == one)
        local kind, id = GetCursorInfo()
        assert(kind == "macro" and id == one)
        assert(C_GuildBank.IsGuildBankEnabled())
        C_ClubFinder.SetRecruitmentSettings(1,true)
        assert(C_ClubFinder.GetClubRecruitmentSettings().playStyleDungeon)
        assert(not C_ClubFinder.GetPlayerApplicantSettings().playStyleDungeon)
        local view, deposit, change, num = GetGuildBankTabPermissions(1)
        assert(not view and not deposit and not change and num == 0)
    "#,
    )
}

#[test]
fn tts_settings_rolesets_and_voice_provider_round_trip() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        C_TTSSettings.SetSpeechRate(3)
        assert(C_TTSSettings.GetSpeechRate()==3)
        C_CVar.SetCVar("TTSUseCharacterSettings",1)
        assert(C_TTSSettings.GetSpeechRate()==0 and C_TTSSettings.GetChatTypeEnabled("RAID"))
        C_TTSSettings.SetSetting(4,true)
        C_TTSSettings.MarkCharacterSettingsSaved()
        assert(C_TTSSettings.GetCharacterSettingsSaved() and C_TTSSettings.GetSetting(4))
        C_CVar.SetCVar("TTSUseCharacterSettings",0)
        assert(not C_TTSSettings.GetSetting(4) and C_TTSSettings.GetSpeechRate()==3)
        local frame=CreateFrame("Frame")
        frame:SetRolesets("chat,chat")
        assert(#frame:GetRolesetNames()==1)
        C_Roleset.ApplyRolesetFilters({"chat"},{})
        assert(frame:IsShown() and not frame:IsVisible())
        frame:RemoveRoleset("chat")
        assert(frame:IsVisible() and frame:GetRolesetNames()[1]=="roleless")
        C_VoiceChat.SetActiveVoiceProvider(1)
        assert(C_VoiceChat.GetActiveVoiceProviderID()==1)
        assert(C_VoiceChat.RestoreActiveVoiceProvider() and C_VoiceChat.GetActiveVoiceProviderID()==0)
    "#)
}

#[test]
fn portraits_use_selected_quest_and_skip_nonquest_rows() -> LuaResult<()> {
    let mut environment = environment(Files::default())?;
    {
        let mut state = environment.state.borrow_mut();
        state.gameplay.titles.push("Explorer".into());
        let log = &mut state.gameplay.quest_log;
        log.entries.resize(2, Default::default());
        log.entries[1].quest_id = Some(123);
        log.selected = Some(123);
        let giver = log.portrait_givers.entry(123).or_default();
        giver.display_id = 71;
        giver.text = "Greetings".into();
        giver.name = "Innkeeper".into();
        giver.mount_display_id = 12;
    }
    environment.exec(r##"
        local portrait = C_QuestLog.GetQuestLogPortraitGiver
        assert(select("#",portrait(1)) == 0)
        local display,text,name,mount,scene = portrait(2)
        assert(display == 71 and text == "Greetings" and name == "Innkeeper" and mount == 12 and scene == nil)
        assert(portrait() == display and QuestLogShouldShowPortrait())
        assert(GetCurrentTitle() == -1 and IsTitleKnown(1) and GetTitleName(1) == "Explorer")
        SetCurrentTitle(1)
        assert(GetCurrentTitle() == 1)
        SetCurrentTitle(2)
        assert(GetCurrentTitle() == -1)
        local locales = GetAvailableLocaleInfo()
        assert(#locales == select("#",GetAvailableLocales()) and locales[1].localeName == "enUS")
    "##)
}

#[test]
fn club_finder_request_reports_pending_applications() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        local cf = C_ClubFinder
        local f = CreateFrame("Frame")
        f:RegisterEvent("CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED")
        f:SetScript("OnEvent", function(_, event, kind)
            observed = {event, kind, cf.PlayerReturnPendingGuildsList(), cf.PlayerReturnPendingCommunitiesList()}
        end)
        requestPending = cf.PlayerRequestPendingClubsList
        requestPending(3)
        assert(observed[1] == "CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED" and observed[2] == 3)
        assert(#observed[3] == 0 and #observed[4] == 0 and cf.UnknownMethod == nil)
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let pending = &mut state.gameplay.finder.pending;
        pending[0].push(Default::default());
        pending[0][0].guid = "guild-17".into();
        pending[0][0].name = "Explorers".into();
        pending[1].push(Default::default());
        pending[1][0].guid = "community-8".into();
    }
    env.exec(
        r#"
        requestPending(1)
        assert(observed[2] == 1 and #observed[3] == 1 and #observed[4] == 1)
        assert(observed[3][1].clubFinderGUID == 'guild-17' and observed[3][1].name == 'Explorers')
        assert(observed[4][1].clubFinderGUID == 'community-8')
        observed[3][1].name = 'edited'
        assert(C_ClubFinder.PlayerReturnPendingGuildsList()[1].name == 'Explorers')
    "#,
    )
}

#[test]
fn product_choices_use_supplied_entitlements_and_report_claims() -> LuaResult<()> {
    let profile = RuntimeProfile::from_channel_alias(
        "classic-era",
        "1.15.8",
        70577,
        11508,
        "zhCN",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
    env.exec(
        r#"
        pc = C_ProductChoice
        readChoices = pc.GetChoices
        assert(#readChoices() == 0 and pc.GetNumSuppressed() == 0 and #pc.GetProducts(17) == 0)
        assert(pc.UnknownMethod == nil and not pc.MakeSelection(17, 5))
        local f = CreateFrame("Frame")
        f:RegisterEvent("PRODUCT_CHOICE_UPDATE")
        f:SetScript("OnEvent", function() claimEvents = (claimEvents or 0) + 1 end)
    "#,
    )?;
    {
        let mut state = env.state.borrow_mut();
        let choices = &mut state.gameplay.product_choices.choices;
        choices.resize_with(2, Default::default);
        choices[0].id = 17;
        choices[0].products.push(Default::default());
        let product = &mut choices[0].products[0];
        product.id = 5;
        product.name = "Blue Gryphon".into();
        product.model_display_id = Some(647);
        choices[1].id = 21;
        choices[1].suppressed = true;
    }
    env.apply_stub(AdminAction::StubApi {
        api: "C_ProductChoice.GetChoices".into(),
        returns: vec!["overridden".into()],
        sequence: vec![],
        match_args: None,
        provenance: DataProvenance::SyntheticSeed,
    })?;
    env.exec("assert(readChoices() == 'overridden')")?;
    env.apply_stub(AdminAction::ClearApiStub { api: None })?;
    env.exec(
        r#"
        assert(#readChoices() == 1 and readChoices()[1] == 17 and pc.GetNumSuppressed() == 1)
        local product = pc.GetProducts(17)[1]
        assert(product.id == 5 and product.name == "Blue Gryphon" and product.modelDisplayID == 647)
        assert(not pc.MakeSelection(17, 8) and not claimEvents)
        assert(pc.MakeSelection(17, 5) and #readChoices() == 0 and claimEvents == 1)
        assert(not pc.MakeSelection(17, 5) and claimEvents == 1)
    "#,
    )?;
    assert_eq!(
        env.state.borrow().gameplay.product_choices.claimed.get(&17),
        Some(&5)
    );
    Ok(())
}

#[test]
fn mainline_startup_queries_follow_character_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        local f = CreateFrame("Frame")
        f:RegisterEvent("COVENANT_CALLINGS_UPDATED")
        f:SetScript("OnEvent", function(_, _, rows) callings = rows end)
        C_CovenantCallings.RequestCallings()
        assert(#callings == 0 and not C_CovenantCallings.AreCallingsUnlocked())
        assert(not C_ClientScene.IsSceneTypeActive() and not C_CharacterServicesPublic.ShouldSeeControlPopup())
        assert(not C_LobbyMatchmakerInfo.IsInQueue() and not C_LobbyMatchmakerInfo.GetQueueFromMainlineEnabled())
        assert(C_LobbyMatchmakerInfo.GetCurrQueueState() == 0 and C_LobbyMatchmakerInfo.Unknown == nil)
        assert(AbbreviateNumbers(0) == '0' and AbbreviateNumbers(12345) ~= '12345')
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        g.active_client_scenes.insert(1);
        g.show_service_popup = true;
        g.mainline_queue_enabled = true;
        let queue = g.lobby_queue.get_or_insert_with(Default::default);
        queue.playlist = 12;
        queue.status = 2;
        queue.start_time = 45.5;
        let callings = g.covenant_callings.insert(vec![Default::default()]);
        callings[0].quest_id = 345;
        g.guild.bank.enabled = Some(false);
    }
    env.exec(r#"
        C_CovenantCallings.RequestCallings()
        assert(C_CovenantCallings.AreCallingsUnlocked() and #callings == 1 and callings[1].questID == 345)
        assert(C_ClientScene.IsSceneTypeActive(1) and not C_ClientScene.IsSceneTypeActive(0))
        assert(C_CharacterServicesPublic.ShouldSeeControlPopup() and not C_GuildBank.IsGuildBankEnabled())
        assert(C_LobbyMatchmakerInfo.IsInQueue() and C_LobbyMatchmakerInfo.GetQueueFromMainlineEnabled())
        assert(C_LobbyMatchmakerInfo.GetCurrQueuePlaylistEntry() == 12)
        assert(C_LobbyMatchmakerInfo.GetCurrQueueState() == 2 and C_LobbyMatchmakerInfo.GetQueueStartTime() == 45.5)
    "#)
}

#[test]
fn group_finder_and_guild_preferences_publish_character_data() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        assert(not IsInGroup() and not IsInInstance())
        assert(C_LFGInfo.CanPlayerUseLFD() and #GetScenariosChoiceOrder()==0)
        assert(GetNumGuildChallenges()==0 and GetGuildChallengeInfo(2)==nil)
        assert(not C_GuildInfo.RequestPreferredPlaySettings())
        assert(#C_AccountServices.GetPreferredDatacenterLocalities()==0)
    "#,
    )?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        g.group.roles.insert("player".into(), "HEALER".into());
        g.group.roles.insert("party1".into(), "TANK".into());
        g.group.leader = Some("party1".into());
        let instance = g.instance.get_or_insert_with(Default::default);
        instance.kind = "arena".into();
        instance.id = 32;
        instance.rated_arena = true;
        g.group_finder.dungeon_denial = Some("Level too low".into());
        g.group_finder.scenarios.push(92);
        g.guild.name = Some("Explorers".into());
        g.guild.preferences.status = Some(1);
        g.guild.preferences.locale = 3;
        g.guild.challenges.entry(2).or_default().completed = 4;
        g.account.preferred_datacenters.push((12, "Oceania".into()));
    }
    env.exec(r#"
        assert(IsInGroup() and GetNumGroupMembers()==2 and UnitIsGroupLeader("party1"))
        assert(IsInInstance() and select(2,IsActiveBattlefieldArena()) and select(8,GetInstanceInfo())==32)
        local ok,reason=C_LFGInfo.CanPlayerUseLFD()
        assert(not ok and reason=="Level too low" and GetScenariosChoiceOrder()[1]==92)
        assert(GetNumGuildChallenges()==1 and select(2,GetGuildChallengeInfo(2))==4)
        local ids,names=C_AccountServices.GetPreferredDatacenterLocalities()
        assert(ids[1]==12 and names[1]=="Oceania")
        local f=CreateFrame("Frame")
        f:RegisterEvent("GUILD_PREFERRED_PLAY_SETTINGS_UPDATED")
        f:SetScript("OnEvent",function(_,_,status,id) guildResult=status*10+id end)
        assert(C_GuildInfo.RequestPreferredPlaySettings() and guildResult==13)
        local loaded,locale=C_GuildInfo.GetPreferredPlaySettings()
        assert(loaded and locale==3)
    "#)
}

#[test]
fn social_and_damage_snapshots_follow_supplied_records() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(not C_RecentAllies.IsSystemEnabled() and not C_RecentAllies.GetRecentAllyByGUID("P1"))
        assert(#C_SocialQueue.GetAllGroups()==0 and not C_SocialQueue.RequestToJoin("G"))
        assert(not C_BattleNet.IsFriendTagSupportedForCurrentGameType(4))
        assert(#C_DamageMeter.GetAvailableCombatSessions()==0 and C_DamageMeter.GetCurrentCombatSessionID()==nil)
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        g.recent_allies.enabled = true;
        g.recent_allies.category_filters.insert(3);
        g.recent_allies.entries.push(Default::default());
        g.recent_allies.entries[0].character_data.guid = "P1".into();
        g.battle_net.supported_friend_tags.insert(4);
        g.social_queue.groups.push(serde_json::json!({"guid":"G","info":{"canJoin":true,"numQueues":1},"members":[{"guid":"P1"}]}));
        g.damage_meter.available_sessions.push(Default::default());
        g.damage_meter.available_sessions[0].session_id = 51;
        g.damage_meter.session_ids_by_type.insert(1, 51);
    }
    env.exec(
        r#"
        assert(C_RecentAllies.IsInteractionCategoryFilterSupportedForCurrentGameType(3))
        assert(C_RecentAllies.GetRecentAllyByGUID("P1").characterData.guid=="P1")
        assert(C_BattleNet.IsFriendTagSupportedForCurrentGameType(4))
        assert(C_SocialQueue.GetAllGroups()[1]=="G" and C_SocialQueue.GetGroupForPlayer("P1")=="G")
        assert(C_SocialQueue.RequestToJoin("G"))
        assert(C_DamageMeter.GetAvailableCombatSessions()[1].sessionID==51)
        assert(C_DamageMeter.GetCurrentCombatSessionID()==51)
        C_DamageMeter.ResetAllCombatSessions()
        assert(#C_DamageMeter.GetAvailableCombatSessions()==0)
    "#,
    )?;
    assert_eq!(
        env.state.borrow().gameplay.social_queue.join_requests,
        ["G"]
    );
    Ok(())
}

#[test]
fn widget_sets_zone_abilities_trial_and_token_market_use_host_values() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(#C_ZoneAbility.GetActiveAbilities()==0)
        assert(#C_UIWidgetManager.GetAllWidgetsBySetID(7)==0 and C_UIWidgetManager.GetWidgetSetInfo(7)==nil)
        assert(not C_ClassTrial.IsClassTrialCharacter() and not C_CharacterServices.HasRequiredBoostForClassTrial())
        assert(not C_WowTokenPublic.GetCommerceSystemStatus() and C_WowTokenPublic.GetCurrentMarketPrice()==nil)
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        g.zone_abilities.push(Default::default());
        g.zone_abilities[0].spell_id = 90;
        let widgets = g.widget_sets.sets.entry(7).or_default();
        widgets.widgets.push(Default::default());
        widgets.widgets[0].id = 82;
        g.services.trial_logout = Some(180.);
        g.services.required_boost_available = true;
        g.wow_token.enabled = true;
        g.wow_token.price = Some(2000);
    }
    env.exec(r#"
        assert(C_ZoneAbility.GetActiveAbilities()[1].spellID==90)
        assert(C_UIWidgetManager.GetAllWidgetsBySetID(7)[1].widgetID==82)
        assert(C_ClassTrial.IsClassTrialCharacter() and C_ClassTrial.GetClassTrialLogoutTimeSeconds()==180)
        assert(C_CharacterServices.HasRequiredBoostForClassTrial())
        assert(C_WowTokenPublic.GetCommerceSystemStatus() and C_WowTokenPublic.GetCurrentMarketPrice()==2000)
    "#)
}

#[test]
fn private_anchors_radial_frame_and_timed_signals_dispatch_once() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(#C_UnitAurasPrivate.GetPrivateAuraAnchors()==0)
        local a,r = {},{}
        C_UnitAurasPrivate.SetPrivateAuraAnchorAddedCallback(function(row) a[#a+1]=row end)
        C_UnitAurasPrivate.SetPrivateAuraAnchorRemovedCallback(function(id) r[#r+1]=id end)
        local f=CreateFrame("Frame")
        local id=C_UnitAuras.AddPrivateAuraAnchor({parent=f,unitToken="player",auraIndex=1})
        assert(a[1].anchorID==id and C_UnitAurasPrivate.GetPrivateAuraAnchors("player")[1].parent==f)
        C_UnitAuras.RemovePrivateAuraAnchor(id)
        assert(r[1]==id and #C_UnitAurasPrivate.GetPrivateAuraAnchors()==0)
        local calls=0
        C_PingSecure.SetPingRadialWheelCreatedCallback(function(frame)
            calls=calls+1
            assert(frame:GetWidth()==10 and frame:GetHeight()==10)
        end)
        C_PingSecure.CreateFrame()
        C_PingSecure.CreateFrame()
        assert(calls==1)
        fired={}
        signals=C_Timer.NewTimedSignalMap(function(key) fired[#fired+1]=key end)
        assert(signals:GetSignalCount()==0)
        signals:SignalAfter(10,2)
        signals:SignalAfter(11,1)
        signals:CancelSignal(10)
        assert(signals:GetNextSignal()==11 and signals:GetSignalCount()==1)
    "#)?;
    env.advance_us(500_000)?;
    env.exec("assert(#fired==0)")?;
    env.advance_us(1_000_000)?;
    env.exec("assert(#fired==1 and fired[1]==11 and signals:GetSignalCount()==0)")
}

#[test]
fn locked_blizzard_xml_owns_its_handlers() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Blizzard_Locked", "Blizzard_Locked.toc", "Locked.xml");
    files.add("Blizzard_Locked","Locked.xml",r#"<Ui><ScopedModifier fullLockdown="true"><Button name="LockedButton"><ButtonText/><Scripts><OnLoad>LOCKED_LOADED = true</OnLoad></Scripts></Button></ScopedModifier></Ui>"#);
    files.add("Ordinary", "Ordinary.toc", "addon.lua");
    files.add(
        "Ordinary",
        "addon.lua",
        r#"assert(not pcall(function() LockedButton:SetScript("OnLoad",function() end) end))"#,
    );
    let mut env = environment(files)?;
    env.load_addon("Blizzard_Locked")?;
    env.load_addon("Ordinary")?;
    env.exec("assert(LOCKED_LOADED==true)")
}

#[test]
fn seconds_formatter_uses_its_curve_and_independent_configuration() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        local a,b=C_StringUtil.CreateSecondsFormatter(),C_StringUtil.CreateSecondsFormatter()
        assert(a:GetMinInterval()==0 and a:GetMaxInterval()==3 and b:GetDesiredUnitCount()==1)
        local curve=C_CurveUtil.CreateCurve()
        curve:SetType(0)
        curve:AddPoint(0,0)
        curve:AddPoint(100,2)
        a:SetMaxIntervalCurve(curve)
        assert(a:GetMaxInterval()==nil and a:EvaluateMaxInterval(100)==2)
        a:SetMaxInterval(0)
        assert(a:GetMaxIntervalCurve()==nil and a:GetMaxInterval()==0)
        assert(string.find(a:Format(91),"91",1,true))
        assert(b:Format(91)~=a:Format(91))
        a:Reset()
        assert(b:Format(91)==a:Format(91))
    "#,
    )
}
#[test]
fn account_services_character_status_and_subscribed_posts_follow_host_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(UnitIsConnected("player") and not UnitIsConnected("missing"))
        assert(UnitGetTotalAbsorbs("player")==0 and not IsInJailersTower() and not C_MawBuffs.HasAnyMawBuffs())
        assert(not C_PhotoSharing.IsAuthorized() and not C_RecruitAFriend.IsSystemSupported())
        assert(not IsAccountSecured() and not C_PlayerInfo.IsTutorialsTabAvailable())
        assert(C_PetBattles.GetSelectedAction()==nil)
        C_ClubFinder.RequestSubscribedClubPostingIDs()
        assert(C_ClubFinder.GetPostingIDFromClubFinderGUID("guid")==nil)
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        let player = g.unit_status.entry("player".into()).or_default();
        player.connected = false;
        player.absorbs = 26;
        player.incoming_heals.insert("party1".into(), 73);
        g.in_jailers_tower = true;
        g.maw_buffs.push(25);
        g.social_services.photo_enabled = true;
        g.social_services.photo_authorized = true;
        g.social_services.recruiting_supported = true;
        g.pet_battle_action = Some((2, Some(1)));
        g.account.secured = true;
        g.account.tutorials_tab = true;
        let club = g.clubs.clubs.entry("42".into()).or_default();
        club.id = "42".into();
        let posting = g.finder.postings.entry("42".into()).or_default();
        posting.id = 32;
        posting.listing.guid = "guid".into();
    }
    env.exec(r#"
        assert(not UnitIsConnected("player") and UnitGetTotalAbsorbs("player")==26 and UnitGetIncomingHeals("player")==73)
        assert(IsInJailersTower() and C_MawBuffs.HasAnyMawBuffs() and select(2,C_PetBattles.GetSelectedAction())==1)
        assert(IsAccountSecured() and C_PlayerInfo.IsTutorialsTabAvailable() and C_RecruitAFriend.IsSystemSupported())
        assert(C_PhotoSharing.IsAuthorized() and C_PhotoSharing.GetStatus()==2)
        C_PhotoSharing.ClearAuthorization()
        assert(not C_PhotoSharing.IsAuthorized() and C_PhotoSharing.GetStatus()==1)
        C_ClubFinder.RequestSubscribedClubPostingIDs()
        assert(C_ClubFinder.GetPostingIDFromClubFinderGUID("guid")==32)
    "#)
}

#[test]
fn housing_legacy_journal_and_combat_speech_keep_independent_character_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(not C_Housing.IsHousingServiceEnabled() and C_Housing.GetTrackedHouseGuid()==nil)
        assert(C_LegacySystem.GetCurrentLegacyPoints()==0 and #C_LegacySystem.GetLegacyRewardTrackLevels()==0)
        assert(not C_AdventureJournal.CanBeShown() and C_AdventureJournal.GetNumAvailableSuggestions()==0)
        assert(C_CombatAudioAlert.SpeakText("ready",1)==nil)
        assert(C_Traits.GetConfigIDByTreeID(72)==nil and C_Traits.GetTreeInfo(8,72)==nil)
        assert(not C_CatalogShop.IsShop2Enabled() and not C_StorePublic.IsEnabled())
        assert(not C_CatalogShop.HasNewProducts() and #C_CatalogShop.GetNewProducts()==0)
        assert(UnitHealthMax("party4")==0 and UnitPower("party4")==0)
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let g = &mut state.gameplay;
        g.housing.enabled = true;
        g.housing.access = true;
        g.housing.tracked_house = Some("House-4".into());
        g.housing.favor.insert("House-4".into(), (2, 15, 80));
        g.legacy.points = 6;
        g.legacy.levels.entry(2).or_default().milestone = true;
        g.adventure.available = true;
        g.adventure
            .suggestions
            .push(serde_json::json!({"id":9,"title":"A journey"}));
        g.combat_audio.enabled = true;
        let config = g.talents.configs.entry(8).or_default();
        config.id = 8;
        config.spec = 12;
        g.talents.tree_by_spec.insert(12, 72);
        g.talents
            .tree_info
            .insert((8, 72), serde_json::json!({"ID":72}));
        g.store.new_product_ids.push(91);
        g.store.shop2_enabled = Some(true);
        g.store.available = true;
        g.group.loot_method = Some(2);
        g.group.party_loot_master = Some(0);
        g.secrecy.stats = true;
    }
    env.exec(r#"
        assert(C_Housing.IsHousingServiceEnabled() and C_Housing.GetTrackedHouseGuid()=="House-4")
        assert(select(2,C_Housing.GetCurrentHouseLevelFavor("House-4"))==15)
        assert(C_LegacySystem.GetCurrentLegacyPoints()==6 and C_LegacySystem.GetLegacyRewardTrackLevels()[1].isMilestone)
        local rows={4,5,6}
        C_AdventureJournal.GetSuggestions(rows);assert(#rows==1 and rows[1].id==9)
        assert(C_CombatAudioAlert.SpeakText("ready",1)==1)
        assert(C_Traits.GetConfigIDByTreeID(72)==8 and C_Traits.GetTreeInfo(8,72).ID==72)
        assert(C_CatalogShop.IsShop2Enabled() and C_StorePublic.IsEnabled())
        assert(C_PartyInfo.GetLootMethod()==2 and select(2,C_PartyInfo.GetLootMethod())==0)
        assert(issecretvalue(UnitGetTotalAbsorbs("player")) and issecretvalue(UnitHealth("player")))
        assert(C_CatalogShop.HasNewProducts() and C_CatalogShop.GetNewProducts()[1]==91)
    "#)?;
    let state = env.state.borrow();
    assert_eq!(state.gameplay.combat_audio.utterances[0].text, "ready");
    Ok(())
}
#[test]
fn native_event_containers_support_cancellation_and_unregister() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        containerCalls=0
        container=C_FunctionContainers.CreateCallback(function(_,key)
            containerCalls=containerCalls+1; assert(key==3)
        end)
        RegisterEventCallback("CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED",container)
        C_ClubFinder.PlayerRequestPendingClubsList(3)
        assert(containerCalls==1)
        UnregisterEventCallback("CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED",container)
        C_ClubFinder.PlayerRequestPendingClubsList(3)
        assert(containerCalls==1)
        RegisterEventCallback("CLUB_FINDER_PLAYER_PENDING_LIST_RECIEVED",container)
        container:Cancel()
        C_ClubFinder.PlayerRequestPendingClubsList(3)
        assert(containerCalls==1)
    "#,
    )
}

#[test]
fn unit_frames_read_the_selected_difficulty_party_totem_and_honor_reward() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        assert(GetDungeonDifficultyID()==1 and GetDifficultyInfo(23)==nil)
        assert(UnitIsPlayer("player") and UnitIsHumanPlayer("player") and not UnitIsPlayer("party1"))
        assert(UnitIsFriend("player","player") and not UnitInPartyIsAI("player"))
        assert(not UnitInParty("player") and UnitInRaid("player")==nil)
        assert(C_PvP.GetHonorRewardInfo(10)==nil and not GetTotemInfo(1))
        assert(not C_PartyInfo.IsPartyWalkIn() and GetReadyCheckStatus("player")==nil)
        assert(#C_UnitAuras.GetHiddenGroupBuffs()==0)
        local f=CreateFrame("Frame");local label=f:CreateFontString()
        label:SetText("abcd");assert(label:SetAlphaGradient(1,3) and label:HasAlphaGradient())
        label:ClearAlphaGradient();assert(not label:HasAlphaGradient())
        f:SetPropagateMouseMotion(true);assert(f:CanPropagateMouseMotion())
        label:SetRoundLayoutToNearestPixel(true);assert(label:GetRoundLayoutToNearestPixel())
    "#)?;
    {
        let mut state = env.state.borrow_mut();
        let guid = state.world.units["player"].guid.clone();
        let g = &mut state.gameplay;
        g.selected_dungeon_difficulty = Some(23);
        let row = g.difficulties.entry(23).or_default();
        row.name = "Mythic".into();
        row.kind = "party".into();
        row.flags = 128;
        row.max_players = 5;
        g.group.roles.insert("player".into(), "HEALER".into());
        g.group.raid = true;
        g.group.raid_indices.insert("player".into(), 4);
        g.group.walk_in = true;
        g.group.ready_responses.insert("player".into(), true);
        g.group.ai_guids.insert(guid.clone());
        g.effective_levels.insert(guid.clone(), 42);
        g.honor.levels.insert(guid, 9);
        g.honor.rewards.entry(8).or_default().badge = 99;
        let totem = g.totems[0].get_or_insert_with(Default::default);
        totem.duration = 10.;
        totem.icon = 34;
        totem.name = "Water".into();
    }
    env.exec(r#"
        assert(GetDungeonDifficultyID()==23 and GetDifficultyInfo(23)=="Mythic" and select(6,GetDifficultyInfo(23)))
        assert(UnitEffectiveLevel("player")==42 and UnitInRaid("player")==4 and UnitInParty("player"))
        assert(UnitInPartyIsAI("player") and not UnitIsHumanPlayer("player") and UnitGroupRolesAssignedEnum("player")==1)
        assert(C_PartyInfo.IsPartyWalkIn() and GetReadyCheckStatus("player")=="ready")
        assert(C_PvP.GetHonorRewardInfo(UnitHonorLevel("player")).badgeFileDataID==99)
        local present,name,_,duration,icon=GetTotemInfo(1)
        assert(present and name=="Water" and duration==10 and icon==34)
        DestroyTotem(1);assert(not GetTotemInfo(1))
        local buffs={51,63};C_UnitAuras.SetHiddenGroupBuffs(buffs);buffs[1]=8
        assert(C_UnitAuras.GetHiddenGroupBuffs()[1]==51)
    "#)
}

#[test]
fn secure_copy_preserves_identity_cycles_and_frame_ownership() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        local shared={n=4};local source={a=shared,b=shared};source[1]=source
        local copy=securecopy(source);assert(copy~=source and copy.a~=shared and copy.a==copy.b and copy[1]==copy)
        copy.a.n=7;assert(source.a.n==4)
        local f=CreateFrame("Frame")
        assert(not pcall(securecopy,{f}))
        assert(securecopy({f},{permitScriptObjects=true})[1]==f)
        assert(not pcall(securecopy,source,{maxTraversalDepth=1}))
    "#)
}

#[test]
fn blizzard_file_environment_and_scoped_xml_methods_follow_their_partitions() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Partition",
        "Blizzard_Partition.toc",
        "defs.lua [LoadIntoEnvironment secure]\nwidgets.xml [LoadIntoEnvironment global]",
    );
    files.add(
        "Blizzard_Partition",
        "defs.lua",
        r#"
        PrivateFixtureMixin={Read=function(self)return self.privateCount end,
            OnLoad=function(self)self.privateCount=self.privateCount+1 end}
        InboundFixtureMixin={
            Value=function(self)return self:Read() end,
            Inspect=function(self, child)
                local internal=CreateFrame("Frame",nil,self)
                return child==GetForbiddenObjectTable(child),child:GetParent()==self,internal:GetParent()==self,internal
            end
        }
    "#,
    );
    files.add("Blizzard_Partition","widgets.xml",r#"<Ui><ScopedModifier useForbiddenObjectTable="true"><Frame name="PartitionFixture">
        <Mixins><Mixin key="InboundFixtureMixin" source="secure" targetPartition="public" inboundPartition="forbidden" secureDelegates="true"/><Mixin key="PrivateFixtureMixin" source="secure"/></Mixins>
        <KeyValues><KeyValue key="privateCount" value="41" type="number"/></KeyValues><Scripts><OnLoad method="OnLoad"/></Scripts>
    </Frame></ScopedModifier></Ui>"#);
    files.add("Ordinary", "Ordinary.toc", "addon.lua");
    files.add("Ordinary","addon.lua",r#"
        assert(PrivateFixtureMixin==nil and PartitionFixture.Read==nil and PartitionFixture.privateCount==nil)
        assert(PartitionFixture:Value()==42)
        local child=CreateFrame("Frame",nil,PartitionFixture)
        local projected, parentMatches, related, returned=PartitionFixture:Inspect(child)
        assert(projected and parentMatches and related and returned:GetParent()==PartitionFixture)
        assert(returned:GetObjectTable()==returned)
        assert(not pcall(GetForbiddenObjectTable,PartitionFixture))
    "#);
    let mut env = environment(files)?;
    env.load_addon("Blizzard_Partition")?;
    env.load_addon("Ordinary")
}

#[test]
fn map_pins_unit_bars_and_world_loot_follow_their_host_records() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"
        pins=CreateFrame("UnitPositionFrame","TestMapUnits")
        blob=CreateFrame("QuestPOIFrame","TestQuestBlob")
        assert(pins:GetPlayerPingScale()==1 and select('#',pins:GetMouseOverUnits())==0)
        assert(blob:GetMapID()==0 and blob:UpdateMouseOverTooltip(0.5,0.5)==nil)
        assert(GetUnitPowerBarInfo("player")==nil and not WorldLootObjectExists("loot1"))
        assert(not GetLFGProposal() and C_LFGList.GetNumApplications()==0)
        assert(not UnitHasIncomingResurrection("player") and UnitPhaseReason("player")==nil)
        blob:SetMapID(27);blob:SetFillTexture("fill");blob:SetBorderAlpha(192);blob:DrawBlob(44,true)
        pins:SetUiMapID(27);pins:AddUnit("player","map-pin",16,16);pins:FinalizeUnits()
        pins:SetPlayerPingTexture(0,"center",32,32);pins:SetPlayerPingScale(1.5);pins:StartPlayerPing(3,1)
    "#)?;
    {
        let mut h = env.state.borrow_mut();
        let blob = h.widgets.get_id_by_name("TestQuestBlob").unwrap();
        let pins = h.widgets.get_id_by_name("TestMapUnits").unwrap();
        let g = &mut h.gameplay;
        let p = &mut g.unit_position_frames.get_mut(&pins).unwrap();
        assert!(p.is_finalized && p.player_ping_active);
        assert_eq!(p.units[0].unit, "player");
        assert_eq!(p.player_ping_textures[&0].width, 32.);
        p.mouse_over_units.push("player".into());
        let b = g.quest_blobs.get_mut(&blob).unwrap();
        assert_eq!(b.fill_texture.as_deref(), Some("fill"));
        assert_eq!(b.border_alpha, Some(192.));
        b.polygons
            .insert(44, vec![(0., 0.), (1., 0.), (1., 1.), (0., 1.)]);
        let bar = g.unit_power_bars.bars.entry(8).or_default();
        bar.show_on_raid = true;
        bar.name = Some("Encounter power".into());
        g.unit_power_bars.units.insert("player".into(), 8);
        let loot = g
            .world_loot_objects
            .objects
            .entry("loot-guid".into())
            .or_default();
        loot.unit_token = "loot1".into();
        loot.is_upgrade = true;
        loot.in_range = true;
        g.group_finder
            .proposal
            .get_or_insert_with(Default::default)
            .name = "Dungeon".into();
        g.group_finder.applications.insert(19, true);
        let player = g.unit_status.entry("player".into()).or_default();
        player.phase_reason = Some(2);
        player.incoming_resurrection = true;
    }
    env.exec(r#"
        assert(blob:GetMapID()==27 and blob:UpdateMouseOverTooltip(0.5,0.5)==44)
        blob:DrawNone();assert(blob:UpdateMouseOverTooltip(0.5,0.5)==nil)
        assert(pins:GetUiMapID()==27 and pins:GetPlayerPingScale()==1.5 and pins:GetMouseOverUnits()=="player")
        pins:StopPlayerPing();pins:ClearUnits();assert(select('#',pins:GetMouseOverUnits())==0)
        assert(GetUnitPowerBarInfo("player").showOnRaid and GetUnitPowerBarInfoByID(8).ID==8)
        assert(GetUnitPowerBarStrings("player")=="Encounter power")
        assert(WorldLootObjectExists("loot1") and C_WorldLootObject.GetWorldLootObjectInfoByGUID("loot-guid").isUpgrade)
        assert(C_WorldLootObject.IsWorldLootObjectInRange("loot1"));C_WorldLootObject.OnWorldLootObjectClick("loot1",true)
        assert(GetLFGProposal() and select(5,GetLFGProposal())=="Dungeon" and C_LFGList.GetNumApplications()==1)
        assert(UnitHasIncomingResurrection("player") and UnitPhaseReason("player")==2)
    "#)?;
    assert_eq!(
        env.state.borrow().gameplay.world_loot_objects.clicks,
        vec![("loot1".to_owned(), true)]
    );
    Ok(())
}

#[test]
fn update_modes_distinguish_hidden_one_shot_and_rearmed_frames() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        ticks=0; frame=CreateFrame("Frame",nil,UIParent);frame:Hide()
        frame:SetScript("OnUpdate",function(self) ticks=ticks+1 end)
        frame:SetOnUpdateMode(2)
    "#,
    )?;
    env.advance_us(1000)?;
    env.exec("assert(ticks==0 and frame:GetOnUpdateMode()==2);frame:Show()")?;
    env.advance_us(1000)?;
    env.advance_us(1000)?;
    env.exec(r#"
        assert(ticks==1 and frame:GetOnUpdateMode()==0)
        frame:Hide();frame:SetOnUpdateMode(3)
        frame:SetScript("OnUpdate",function(self) ticks=ticks+1;if ticks==2 then self:SetOnUpdateMode(3) end end)
    "#)?;
    env.advance_us(1000)?;
    env.advance_us(1000)?;
    env.advance_us(1000)?;
    env.exec("assert(ticks==3 and frame:GetOnUpdateMode()==0)")
}

#[test]
fn lod_bootstrap_runs_once_and_shares_private_state_with_the_payload() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Lazy",
        "Blizzard_Lazy.toc",
        "## LoadOnDemand: 1\nentry.lua [Bootstrap]\npayload.lua",
    );
    files.add("Blizzard_Lazy","entry.lua","local name,private=...;bootstrapRuns=(bootstrapRuns or 0)+1;private.name=name;function LoadFixture() return C_AddOns.LoadAddOn(name) end");
    files.add(
        "Blizzard_Lazy",
        "payload.lua",
        "local _,private=...;fixturePayload=private.name",
    );
    let mut env = environment(files)?;
    env.state.borrow_mut().boot_mode = BlizzardBootMode::FullGame;
    env.boot()?;
    env.exec("assert(bootstrapRuns==1 and fixturePayload==nil and not C_AddOns.IsAddOnLoaded('Blizzard_Lazy'));assert(LoadFixture());assert(bootstrapRuns==1 and fixturePayload=='Blizzard_Lazy')")
}

#[test]
fn rosters_enchants_and_time_limits_follow_world_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"assert(not GetWeaponEnchantInfo() and #C_Item.GetWeaponEnchantInfo(0)==0)
        assert(C_StableInfo.GetNumStablePets()==0 and C_PetBattles.GetHealth(1,1)==0)
        assert(not CanPartyLFGBackfill() and select('#',GetWorldElapsedTimers())==0)
        assert(GetMirrorTimerInfo(1)=="UNKNOWN" and GetNumSavedInstances()==0)
        assert(C_NamePlate.GetNamePlateSize()==0)"#,
    )?;
    {
        let mut h = env.state.borrow_mut();
        let g = &mut h.gameplay;
        g.weapon_enchants[0].push(Default::default());
        let e = &mut g.weapon_enchants[0][0];
        e.enchant_type = 2;
        e.enchant_id = 56;
        e.charges = 3;
        g.stable.stabled.entry(8).or_default().name = "Fox".into();
        let pet = g.battle_roster.entry((1, 1)).or_default();
        pet.health = 640;
        pet.max_health = 900;
        g.group_finder.backfill = Some(("Vault".into(), 22, 2));
        g.instance_timers.elapsed.entry(7).or_default().name = "Timed run".into();
        g.instance_timers.saved.push(Default::default());
        g.instance_timers.saved[0].name = "Raid".into();
        g.instance_timers.abandon_vote = Some((0., 8.));
    }
    env.advance_us(2_000_000)?;
    env.exec(r#"assert(select(4,GetWeaponEnchantInfo())==56 and C_Item.GetWeaponEnchantInfo(0)[1].charges==3)
        local f=CreateFrame("Frame");local seen=0;f:RegisterEvent("UNIT_INVENTORY_CHANGED");f:SetScript("OnEvent",function(_,_,u) if u=="player" then seen=seen+1 end end)
        C_Spell.CancelItemTempEnchantment(0,2);assert(seen==1 and not GetWeaponEnchantInfo())
        assert(C_StableInfo.GetStabledPetList()[1].name=="Fox" and C_PetBattles.GetHealth(1,1)==640 and C_PetBattles.GetMaxHealth(1,1)==900)
        assert(CanPartyLFGBackfill() and GetPartyLFGBackfillInfo()=="Vault")
        local name,seconds=GetWorldElapsedTime(7);assert(GetWorldElapsedTimers()==7 and name=="Timed run" and seconds==2)
        local duration,left=C_PartyInfo.GetInstanceAbandonVoteTime();assert(duration==8 and left==6 and GetSavedInstanceInfo(1)=="Raid")
        C_NamePlate.SetNamePlateSize(88,18);local w,h=C_NamePlate.GetNamePlateSize();assert(w==88 and h==18)"#)
}

#[test]
fn settings_style_private_attribute_delegate_preserves_the_callers_access() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_PrivateDelegate",
        "Blizzard_PrivateDelegate.toc",
        "main.lua",
    );
    files.add("Blizzard_PrivateDelegate","main.lua",r#"
        local frame=CreateFrame("Frame","SealedFixture")
        local count=0
        frame:SetScript("OnAttributeChanged",function(_,name,value) if name=="setting" then count=count+value end end)
        function SetFixtureOption(value) frame:SetAttribute("setting",value);return count end
        frame:SetForbidden()
    "#);
    files.add("OptionsFixture", "OptionsFixture.toc", "main.lua");
    files.add(
        "OptionsFixture",
        "main.lua",
        r#"
        assert(SetFixtureOption(3)==3)
        assert(not pcall(SealedFixture.SetAttribute,SealedFixture,"setting",9))
        assert(not pcall(SealedFixture.SetAttributeNoHandler,SealedFixture,"setting",9))
        assert(SetFixtureOption(1)==4)
    "#,
    );
    let mut env = environment(files)?;
    env.load_addon("Blizzard_PrivateDelegate")?;
    env.load_addon("OptionsFixture")
}

#[test]
fn solo_roles_character_stats_and_quest_icons_follow_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec("assert(not C_LFGListRoles.GetRoles().tank and not C_LFGListRoles.GetSavedRoles().healer);assert(QuestMapUpdateAllQuests()==0 and UnitStat('player',1)==0)")?;
    {
        let mut h = env.state.borrow_mut();
        let guid = h.world.units.get("player").unwrap().guid.clone();
        h.gameplay.unit_stats.insert((guid, 1), (18, 20, 2, 0));
        h.gameplay
            .available_unit_roles
            .insert("player".into(), [true, false, true]);
        h.gameplay.group_finder.saved_list_roles = [false, true, false];
        h.gameplay.quest_log.entries.push(Default::default());
        let e = &mut h.gameplay.quest_log.entries[0];
        e.quest_id = Some(41);
        e.has_local_poi = true;
    }
    env.exec(r#"assert(C_LFGListRoles.GetSavedRoles().healer and not C_LFGListRoles.GetRoles().healer)
        local f=CreateFrame("Frame");local events=0;f:RegisterEvent("LFG_LIST_ROLE_UPDATE");f:SetScript("OnEvent",function() events=events+1 end)
        assert(C_LFGListRoles.SetRoles({tank=true,healer=true,dps=false},true))
        assert(events==1 and C_LFGListRoles.GetRoles().tank and not C_LFGListRoles.GetSavedRoles().healer)
        assert(QuestMapUpdateAllQuests()==1);QuestPOIUpdateIcons();assert(select(2,UnitStat("player",1))==20)"#)?;
    assert_eq!(
        env.state.borrow().gameplay.quest_log.visible_poi_quests,
        [41]
    );
    env.state.borrow_mut().gameplay.secrecy.stats = true;
    env.exec(
        "assert(issecretvalue(UnitStat('player',1)) and issecretvalue(UnitResistance('player',1)))",
    )
}

#[test]
fn event_lists_loot_preferences_and_pet_matchmaking_follow_host_updates() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"assert(not C_EventScheduler.CanShowEvents() and not C_EventScheduler.HasSavedReminders())
        assert(not C_Housing.IsInsideHouseOrPlot() and GetLootSpecialization()==0)
        assert(not C_PetBattles.GetPVPMatchmakingInfo() and not C_PetBattles.CanAcceptQueuedPVPMatch())
        assert(C_CombatLog.GetEntryCount()==0 and not C_CombatLog.SeekToNewestEntry())
        assert(strcmputf8i("Abc","aBC")==0)"#)?;
    {
        let mut h = env.state.borrow_mut();
        let g = &mut h.gameplay;
        g.event_schedule = Some(EventSchedule {
            ongoing: vec![serde_json::json!({"eventKey":"harvest"})],
            scheduled: vec![],
        });
        g.housing.on_plot = true;
        g.combat_log
            .entries
            .push(vec![0.into(), "SPELL_CAST_START".into()]);
        g.combat_log
            .entries
            .push(vec![2.into(), "SPELL_DAMAGE".into()]);
    }
    env.exec(r#"assert(C_EventScheduler.CanShowEvents() and C_EventScheduler.GetOngoingEvents()[1].eventKey=="harvest")
        C_EventScheduler.SetReminder("harvest");assert(C_EventScheduler.HasSavedReminders());C_EventScheduler.ClearReminder("harvest")
        local f=CreateFrame("Frame");local updates=0;f:RegisterEvent("EVENT_SCHEDULER_UPDATE");f:SetScript("OnEvent",function() updates=updates+1 end)
        C_EventScheduler.RequestEvents();assert(updates==1)
        assert(C_Housing.IsInsideHouseOrPlot() and not C_Housing.IsInsideHouse());SetLootSpecialization(71);assert(GetLootSpecialization()==71)
        assert(C_CombatLog.GetEntryCount()==2 and C_CombatLog.SeekToNewestEntry());assert(select(2,C_CombatLog.GetCurrentEntryInfo())=="SPELL_DAMAGE")
        C_CombatLog.AddEventFilter("SPELL_CAST_START");assert(C_CombatLog.SeekToNewestEntry() and select(2,C_CombatLog.GetCurrentEventInfo())=="SPELL_CAST_START")
        C_CombatLog.ClearEventFilters();C_CombatLog.ClearEntries();assert(C_CombatLog.GetEntryCount()==0)
        C_PetBattles.StartPVPMatchmaking();assert(C_PetBattles.GetPVPMatchmakingInfo()=="queued")"#)?;
    {
        let mut h = env.state.borrow_mut();
        h.gameplay.pet_matchmaking.status = PetBattleQueueState::Proposal;
        h.gameplay.pet_matchmaking.can_accept = true;
    }
    env.exec(r#"assert(C_PetBattles.CanAcceptQueuedPVPMatch());C_PetBattles.AcceptQueuedPVPMatch();assert(C_PetBattles.GetPVPMatchmakingInfo()=="entry")
      C_PetBattles.StopPVPMatchmaking();assert(not C_PetBattles.GetPVPMatchmakingInfo())"#)
}

#[test]
fn conditional_state_drivers_and_script_support_follow_widget_and_player_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(r#"local f=CreateFrame("Frame");local b=CreateFrame("Button");local g=f:CreateAnimationGroup();local a=g:CreateAnimation("Alpha")
      assert(not f:HasScript("OnClick") and b:HasScript("OnClick") and b:GetScript("OnClick")==nil)
      assert(not b:HasScript("OnFinished") and a:HasScript("OnFinished") and not a:HasScript("OnEvent") and g:HasScript("OnLoop"))
      assert(SecureCmdOptionParse("[combat][mod:shift] hide;show")=="show")
      local value,unit=SecureCmdOptionParse("[@target,exists][@player,exists] selected;fallback");assert(value=="selected" and unit=="player")
      assert(SecureCmdOptionParse("[unknown] ignored")==nil)"#)?;
    env.state.borrow_mut().world.in_combat = true;
    env.exec(r#"assert(SecureCmdOptionParse("[combat][mod:shift] hide;show")=="hide");assert(SecureCmdOptionParse("[nocombat] show;hide")=="hide")"#)
}

#[test]
fn file_asset_distinguishes_mounted_media_from_shipped_and_unknown_files() -> LuaResult<()> {
    struct Assets;
    impl DataProvider for Assets {
        fn asset_file_id(&self, path: &str) -> Option<u32> {
            match path.to_ascii_lowercase().as_str() {
                "interface/icons/engineering.blp" => Some(136243),
                "interface/removed.blp" => Some(44),
                _ => None,
            }
        }
        fn has_asset_file_id(&self, id: u32) -> bool {
            id == 136243
        }
        fn global_string(&self, _: &str) -> DataLookup<Arc<str>> {
            DataLookup::NotFound
        }
        fn global_color(&self, _: &str) -> DataLookup<u32> {
            DataLookup::NotFound
        }
        fn atlas_by_name(&self, _: &str) -> DataLookup<AtlasEntry> {
            DataLookup::NotFound
        }
        fn spell_name(&self, _: u32) -> DataLookup<Arc<str>> {
            DataLookup::NotFound
        }
        fn spell_aura_secrecy_mask(&self, _: u32) -> DataLookup<u32> {
            DataLookup::NotFound
        }
        fn cvar_meta(&self, _: &str) -> DataLookup<CVarMetaRecord> {
            DataLookup::NotFound
        }
    }
    let mut files = Files::default();
    files.add("EllesmereUI", "media/eg-logo.tga", [1, 2, 3]);
    let mut env = environment(files)?;
    env.state.borrow_mut().data_provider = Arc::new(Assets);
    env.exec(r#"
        local a = C_UIFileAsset
        local logo = [[Interface\AddOns\EllesmereUI\media\eg-logo.tga]]
        assert(a.IsKnownFile(logo) and a.IsLooseFile(logo:upper()) and a.GetFileID(logo) == nil)
        for _,missing in ipairs({"Interface/Unknown",logo..".missing","Interface/AddOns/EllesmereUI/../media/eg-logo.tga"}) do
            assert(not a.IsKnownFile(missing) and not a.IsLooseFile(missing) and a.GetFileID(missing) == nil)
        end
        local shipped = "Interface/Icons/Engineering.blp"
        assert(a.GetFileID(shipped) == 136243 and a.GetFileID(136243) == 136243)
        assert(a.IsKnownFile(136243) and a.IsKnownFile(shipped) and not a.IsLooseFile(shipped))
        assert(a.IsKnownFile("Interface/Icons/Engineering.tga"))
        assert(a.GetFileID("Interface/Removed.blp") == 44 and not a.IsKnownFile("Interface/Removed.blp"))
        assert(not a.IsKnownFile(44) and not a.IsLooseFile(136243) and a.GetFileID(-1) == nil)
        assert(not pcall(a.GetFileID, {}))
    "#)
}

#[test]
fn retail_input_profiles_and_nameplate_insets_round_trip() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.state
        .borrow_mut()
        .gameplay
        .binding_contexts
        .insert("HOUSEEDIT".into(), 3);
    env.exec(r#"
        local click = C_ClickBindings
        local profile = click.GetProfileInfo()
        assert(click.GetBindingType("LeftButton", 0) == 3)
        profile[1].button = "MiddleButton"
        assert(click.GetBindingType("MiddleButton", 0) == 0)
        click.SetProfileByInfo(profile)
        assert(click.GetEffectiveInteractionButton("MiddleButton", 0) == "LeftButton")
        click.ResetCurrentProfile()
        assert(click.GetBindingType("MiddleButton", 0) == 0)
        local keys = C_KeyBindings
        assert(keys.GetBindingContextForAction("HOUSEEDIT") == 3 and keys.GetBindingContextForAction("UNKNOWN") == nil)
        keys.ActivateBindingContext(3)
        assert(keys.IsBindingContextActive(3))
        keys.DeactivateBindingContext(3)
        assert(not keys.IsBindingContextActive(3))
        local plates = C_NamePlateManager
        plates.SetNamePlateHitTestInsets(1,1280,-1280,0,2560)
        local l,r,t,b = plates.GetNamePlateHitTestInsets(1)
        assert(l==1 and r==-1 and t==0 and b==2 and plates.GetNamePlateHitTestInsets(0)==0)
        assert(C_Cursor.GetCursorItem()==nil)
        local f = CreateFrame("Frame")
        assert(not f:HasAccessConstraints() and not f:HasAnyForbiddenAspects())
        f:AddAccessRestrictions(1)
        assert(f:HasAccessConstraints())
    "#)
}

#[test]
fn retail_world_queries_follow_simulated_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    {
        let mut state = env.state.borrow_mut();
        let game = &mut state.gameplay;
        game.toy_fanfare.insert(19);
        game.housing.editor_mode = 2;
        game.display_season_expansion = Some(11);
        game.active_player_interactions.insert(5);
        game.current_combat_text = vec![event::EventArg::Number(73.)];
        let cooldown = game.cooldown_viewer_cooldowns.entry(15).or_default();
        cooldown.cooldown_id = 15;
        cooldown.category = 2;
        cooldown.spell_id = Some(101);
    }
    env.exec(r#"
        assert(C_SwingTimer == nil)
        assert(C_HouseEditor.IsHouseEditorActive() and C_HouseEditor.GetActiveHouseEditorMode()==2)
        assert(C_InstanceEncounter.IsEncounterInProgress()==IsEncounterInProgress())
        assert(C_SeasonInfo.GetCurrentDisplaySeasonExpansion()==11)
        assert(C_PlayerInteractionManager.IsInteractingWithNpcOfType(5) and not C_PlayerInteractionManager.IsInteractingWithNpcOfType(6))
        C_CombatText.SetActiveUnit("player")
        assert(C_CombatText.GetActiveUnit()=="player" and C_CombatText.GetCurrentEventInfo()==73)
        assert(C_ToyBoxInfo.NeedsFanfare(19))
        C_ToyBoxInfo.ClearFanfare(19)
        assert(not C_ToyBoxInfo.NeedsFanfare(19))
        local cd=C_CooldownViewer
        assert(#cd.GetCooldownViewerCategorySet(2)==0 and cd.GetCooldownViewerCategorySet(2,true)[1]==15)
        assert(cd.GetCooldownViewerCooldownInfo(15).spellID==101 and cd.GetCooldownViewerCooldownInfo(16)==nil)
        cd.SetLayoutData("layout")
        assert(cd.GetLayoutData()=="layout")
    "#)
}

#[test]
fn protected_attribute_callbacks_use_the_registered_handler_owner() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Delegate",
        "Blizzard_Delegate.toc",
        "widget.xml\nsetup.lua\nprotected.xml",
    );
    files.add(
        "Blizzard_Delegate",
        "widget.xml",
        r#"<Ui><Frame name="TestDelegate" protected="true"/></Ui>"#,
    );
    files.add(
        "Blizzard_Delegate",
        "setup.lua",
        r#"
        function DeclaredCallback() declaredWasSecure=issecure() end
        TestDelegate:SetScript("OnAttributeChanged",function(_,key)
            if key=="probe" then handlerWasSecure=issecure() end
        end)
    "#,
    );
    files.add("Blizzard_Delegate", "protected.xml", r#"<Ui><Frame name="DeclaredProtected" virtual="true" protected="true"><Scripts><OnAttributeChanged function="DeclaredCallback"/></Scripts></Frame></Ui>"#);
    files.add("Observer", "Observer.toc", "observe.lua");
    files.add(
        "Observer",
        "observe.lua",
        r#"
        assert(C_AddOns.DoesAddOnExist("Observer") and not C_AddOns.DoesAddOnExist("Missing"))
        assert(select(2,TestDelegate:IsProtected()))
        local named=CreateFrame("Frame",nil,nil,"DeclaredProtected")
        named:SetAttribute("probe",true)
        assert(declaredWasSecure)
        local compiled=assert(loadstring_untainted("return issecure()"))
        assert(not securecallfunction(compiled))
        local function observe(v) return v, "ignored" end
        assert(select('#',mapvalues(observe))==0)
        local n1,n2,n3,n4=mapvalues(observe,nil,false,123,nil)
        assert(n1==nil and n2==false and n3==123 and n4==nil and select('#',mapvalues(observe,nil,nil))==2)
        local a,b,c,d=scrub(1,{},false,"t")
        assert(a==1 and b==nil and c==false and d=="t")
        TestDelegate:HookScript("OnAttributeChanged",function() hookWasSecure=issecure() end)
        TestDelegate:SetAttribute("probe",true)
        assert(handlerWasSecure and not hookWasSecure and not issecure())
        TestDelegate:SetScript("OnAttributeChanged",function() replacementWasSecure=issecure() end)
        TestDelegate:SetAttribute("probe",false)
        assert(not replacementWasSecure)
    "#,
    );
    let mut env = environment(files)?;
    env.load_addon("Blizzard_Delegate")?;
    env.load_addon("Observer")
}

#[test]
fn declared_frame_aspects_remain_effective_inside_an_addon() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("AspectConsumer", "AspectConsumer.toc", "main.lua");
    files.add(
        "AspectConsumer",
        "main.lua",
        r#"
        local tex=CreateFrame("Frame"):CreateTexture()
        tex:AddForbiddenAspects(512,1024)
        assert(not pcall(tex.SetParent,tex,UIParent))
        tex:AddSecretAspect(32)
        assert(tex:HasAnySecretAspect() and tex:HasSecretAspect(32))
        assert(issecretvalue(tex:IsShown()))
        local text=UIParent:CreateFontString()
        text:SetText("private")
        text:AddSecretAspect(8)
        assert(issecretvalue(text:GetText()))
    "#,
    );
    let mut env = environment(files)?;
    env.load_addon("AspectConsumer")
}

#[test]
fn aura_layout_restriction_preserves_trusted_handlers_and_suppresses_addon_hooks() -> LuaResult<()>
{
    let mut files = Files::default();
    files.add(
        "Blizzard_Layout",
        "Blizzard_Layout.toc",
        "templates.xml\nsetup.lua",
    );
    files.add("Blizzard_Layout", "templates.xml", r#"<Ui><Frame name="LayoutRestricted" virtual="true"><ForbiddenAspects><ForbiddenAspect aspect="UntrustedLayoutScriptExecution"/></ForbiddenAspects></Frame></Ui>"#);
    files.add(
        "Blizzard_Layout",
        "setup.lua",
        r#"
        AuraSource=CreateFrame("Frame")
        LayoutChild=CreateFrame("Frame",nil,AuraSource)
        LayoutChild:SetScript("OnSizeChanged",function() trustedResize=true end)
        AnchorDependent=CreateFrame("Frame")
        AnchorDependent:SetPoint("CENTER",LayoutChild)
        AuraSource:AddForbiddenAspects(8)
    "#,
    );
    files.add("LayoutConsumer", "LayoutConsumer.toc", "consumer.lua");
    files.add("LayoutConsumer", "consumer.lua", r#"
        for _,f in ipairs({AuraSource,LayoutChild,AnchorDependent,CreateFrame("Frame",nil,AuraSource)}) do
            assert(f:GetForbiddenAspects()==9 and f:HasAnyForbiddenAspects(8) and not f:HasAnyForbiddenAspects(2))
            assert(f:GetInheritableForbiddenAspects(0)==8 and f:GetInheritableForbiddenAspects(1)==8)
        end
        local outsider=CreateFrame("Frame")
        assert(not pcall(outsider.SetPoint,outsider,"CENTER",AuraSource))
        assert(not pcall(outsider.SetParent,outsider,AuraSource))
        local optIn=CreateFrame("Frame",nil,nil,"LayoutRestricted")
        optIn:SetPoint("CENTER",AuraSource)
        optIn:SetParent(AuraSource)
        LayoutChild:HookScript("OnSizeChanged",function() untrustedResize=true end)
        LayoutChild:SetScript("OnShow",function() unrelatedHandler=true end)
        LayoutChild:Hide()
        LayoutChild:Show()
    "#);
    let mut env = environment(files)?;
    env.load_addon("Blizzard_Layout")?;
    env.load_addon("LayoutConsumer")?;
    env.exec("LayoutChild:SetSize(100,20)")?;
    env.advance_us(16_667)?;
    env.exec("assert(trustedResize and not untrustedResize and unrelatedHandler)")
}

#[test]
fn friends_minimap_and_texture_read_host_state() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    {
        let mut host = env.state.borrow_mut();
        host.gameplay.garrison_landing_page.selected = Some(3);
        host.gameplay
            .garrison_landing_page
            .minimap_records
            .insert(3, true);
        host.gameplay
            .unit_status
            .entry("player".to_owned())
            .or_default()
            .dnd = true;
    }
    env.exec(r#"
        assert(UnitIsDND("player") and not UnitIsAFK("player"))
        assert(C_Garrison.IsLandingPageMinimapButtonVisible(C_Garrison.GetLandingPageGarrisonType()))
        assert(not C_Garrison.IsLandingPageMinimapButtonVisible(0))
        assert(CreateFrame("Frame"):CreateTexture():IsForbidden()==false)
    "#)?;
    env.state.borrow_mut().gameplay.voice.messaging_lockdown = true;
    env.exec("assert(issecretvalue(UnitIsDND('player')) and issecretvalue(UnitIsAFK('player')))")
}

#[test]
fn timer_errors_are_recorded_individually_and_other_timers_run() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        C_Timer.After(0, function() error("first timer failed") end)
        C_Timer.After(0, function() otherTimerRan=true end)
        C_Timer.After(0, function() error("last timer failed") end)
    "#,
    )?;
    env.boot()?;
    env.exec("assert(otherTimerRan)")?;
    let state = env.state.borrow();
    assert_eq!(state.lua_errors.len(), 2);
    assert!(state.lua_errors[0].contains("first timer failed"));
    assert!(state.lua_errors[1].contains("last timer failed"));
    Ok(())
}

#[test]
fn failing_login_listener_is_reported_and_later_listeners_run() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec(
        r#"
        for i=1,2 do
            local f=CreateFrame("Frame","LoginListener"..i)
            f:RegisterEvent("PLAYER_LOGIN")
            f:SetScript("OnEvent",function()
                if i==1 then error("login listener test") end
                otherListenerRan=true
            end)
        end
    "#,
    )?;
    env.boot()?;
    env.exec("assert(otherListenerRan)")?;
    let state = env.state.borrow();
    assert_eq!(state.lua_errors.len(), 1);
    assert!(state.lua_errors[0].contains("login listener test"));
    Ok(())
}

#[test]
fn retail_housing_queries_read_the_selected_plot_and_item() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    {
        let mut host = env.state.borrow_mut();
        host.equipment
            .entry("player".into())
            .or_default()
            .insert(5, 410);
        let house = &mut host.gameplay.housing;
        house.item_dye_colors.insert(410, vec![31, 10]);
        house.inside_owned_plot = true;
        house.outdoor_budget.spent = Some(12);
        house.outdoor_budget.maximum = Some(52);
        house.room_budget.maximum = Some(21);
        house.occupied_floors = Some((-1, 2));
    }
    env.exec(r#"
        assert(C_HousingDecor.GetSpentPlacementBudget()==12 and C_HousingDecor.GetMaxPlacementBudget()==52)
        assert(C_HousingLayout.GetRoomPlacementBudget()==21 and C_HousingLayout.GetSpentPlacementBudget()==nil)
        assert(C_HousingLayout.GetLowestOccupiedFloorIndex()==-1 and C_HousingLayout.GetHighestOccupiedFloorIndex()==2)
        assert(C_HousingCatalog.GetCatalogEntryInfoByRecordID(1,410)==nil)
        assert(C_HousingCatalog.GetCatalogEntryInfo({recordID=410,entryType=1})==nil)
        assert(not C_HousingBasicMode.IsPlacingNewDecor())
        C_HousingBasicMode.StartPlacingNewDecor({recordID=410, entryType=1, variantIdentifier=0})
        assert(not C_HousingBasicMode.IsPlacingNewDecor())
        assert(C_DyeColor.GetDyeColorsForItem("item:410")[1]==31)
        assert(C_DyeColor.GetDyeColorsForItemLocation({equipmentSlotIndex=5})[2]==10)
        assert(#C_DyeColor.GetDyeColorsForItem(99)==0)
        assert(not C_DeathRecap.HasRecapEvents() and C_DeathRecap.GetMostRecentDeathRecap()==nil)
        assert(#C_DeathRecap.GetKillingBlows()==0)
        C_Log.LogMessage("Housing test")
    "#)?;
    assert!(
        env.state
            .borrow()
            .prints
            .iter()
            .any(|s| s == "Housing test")
    );
    Ok(())
}

#[test]
fn retail_inventory_durability_threat_colors_and_cvar_info() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    {
        let mut state = env.state.borrow_mut();
        state
            .equipment
            .entry("player".into())
            .or_default()
            .insert(1, 123);
        state
            .gameplay
            .inventory
            .equipped_durability
            .insert((1, 123), (23, 70));
    }
    env.exec(r#"
        local cur,max=GetInventoryItemDurability(1)
        assert(cur==23 and max==70 and GetInventoryItemDurability(2)==nil)
        local b=C_DurationUtil.CreateDurationTextBinding()
        local display={SetText=function(self,v) self.text=v end}
        b:SetFontString(display)
        b:SetFormatter({FormatNumber=function(self,v) return tostring(v) end})
        b:SetDuration(12)
        b:SetEnabled(true)
        assert(display.text=="12" and b:IsEnabled())
        local duration=C_DurationUtil.CreateDuration()
        duration:SetTimeFromEnd(12,8,2)
        assert(duration:GetStartTime()==8 and duration:GetEndTime()==12 and duration:GetTotalDuration()==4)
        local options=C_AuraContainerUtil.ProcessCustomAuraButtonApplicationBarOptions({maxApplications=5,irrelevant=2})
        assert(options.maxApplications==5 and options.minApplications==0 and options.irrelevant==nil)
        assert(not pcall(C_AuraContainerUtil.ProcessCustomAuraButtonApplicationBarOptions,{}))
        local cool=CreateFrame("Cooldown")
        cool:SetCooldownFromDurationObject(duration)
        local start,span=cool:GetCooldownTimes()
        assert(start==8000 and span==4000)
        local zero=C_DurationUtil.CreateDuration()
        cool:SetCooldownFromDurationObject(zero,false)
        assert(cool:GetCooldownTimes()==8000)
        cool:SetCooldownFromDurationObject(zero)
        assert(cool:GetCooldownTimes()==0)
        local copy=duration:Copy()
        duration:Reset()
        assert(duration:IsZero() and copy:GetStartTime()==8)
        assert(UnitCastingDuration("player")==nil and UnitChannelDuration("player")==nil)
        assert(date("!%Y-%m-%d",0)=="1970-01-01")
        local bar=CreateFrame("StatusBar")
        assert(bar:GetOrientation()=="HORIZONTAL")
        bar:SetOrientation("VERTICAL")
        assert(bar:GetOrientation()=="VERTICAL" and not pcall(bar.SetOrientation,bar,"DIAGONAL"))
        assert(canaccessvalue(1) and canaccessallvalues(nil,false))
        local r,g,b=GetThreatStatusColor(3)
        assert(r==1 and g==0 and b==0 and GetThreatStatusColor(4)==nil)
        C_CVar.RegisterCVar("TestMetadata","initial")
        C_CVar.SetCVar("TestMetadata","updated")
        local cur,def,a,b,c,d,e=C_CVar.GetCVarInfo("TESTMETADATA")
        assert(cur=="updated" and def=="initial" and a==false and b==false and c==false and d==false and e==false)
        assert(select('#',C_CVar.GetCVarInfo("UnavailableMetadata"))==0)
    "#)
}

#[test]
fn swing_range_tracks_the_selected_forever_target() -> LuaResult<()> {
    let profile = RuntimeProfile::from_channel_alias(
        "forever",
        "1.16.1",
        70707,
        16001,
        "zhCN",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
    env.exec("C_SwingTimer.EnableRangeCheck(1,true);assert(C_SwingTimer.IsTargetWithinSwingRange(1)==nil)")?;
    {
        let mut state = env.state.borrow_mut();
        assert!(state.gameplay.swing_range.enabled[1]);
        state.gameplay.swing_range.observations[1] = Some(("Creature-1".into(), true));
        state.world.target_guid = Some("Creature-1".into());
    }
    env.exec("assert(C_SwingTimer.IsTargetWithinSwingRange(1));assert(not pcall(C_SwingTimer.IsTargetWithinSwingRange,4))")
}
#[test]
fn upstream_namespace_behavior_matches_six_products() -> LuaResult<()> {
    const RETAIL: &[&str] = &["retail"];
    const FOREVER: &[&str] = &["forever"];
    const MODERN: &[&str] = &["retail", "forever"];
    const ALL: &[&str] = &[
        "retail",
        "forever",
        "classic",
        "titan",
        "anniversary",
        "classic-era",
    ];
    const NO_WRATH: &[&str] = &["retail", "forever", "classic", "anniversary", "classic-era"];
    const LEGACY: &[&str] = &["forever", "classic", "titan", "anniversary", "classic-era"];
    const MARKET: &[&str] = &["retail", "forever", "classic"];
    let cases = [
        (
            "C_AccountInfo",
            ALL,
            "assert(api.GetIDFromBattleNetAccountGUID('BNetAccount-1-2A')==42)",
        ),
        ("C_AccountStore", ALL, "assert(api.BeginPurchase(24))"),
        (
            "C_AchievementTelemetry",
            NO_WRATH,
            "api.LinkAchievementInClub(19)",
        ),
        (
            "C_AlliedRaces",
            MODERN,
            "assert(api.GetRaceInfoByID(44).maleName=='Explorer' and api.GetRaceInfoByID(999)==nil)",
        ),
        (
            "C_AnimaDiversion",
            MODERN,
            "assert(api.GetTextureKit()=='anima')",
        ),
        (
            "C_ArdenwealdGardening",
            MODERN,
            "assert(api.GetGardenData().ready==2)",
        ),
        (
            "C_ArrowCalloutManager",
            MODERN,
            "assert(api.ShowCallout({calloutID=7}) and api.IsCalloutActive(7)); api.HideCallout(7); assert(not api.IsCalloutActive(7))",
        ),
        ("C_ArtifactRelicForgeUI", MODERN, "assert(api.IsAtForge())"),
        (
            "C_AzeriteEmpoweredItem",
            MODERN,
            "assert(api.GetAzeriteEmpoweredItemRespecCost()==123)",
        ),
        (
            "C_AzeriteEssence",
            MODERN,
            "api.SetPendingActivationEssence(6); assert(api.GetPendingActivationEssence()==6)",
        ),
        (
            "C_BarberShop",
            ALL,
            "api.SetCameraZoomLevel(2); api.ZoomCamera(1); assert(api.GetCurrentCameraZoom()==3)",
        ),
        ("C_BlackMarket", MARKET, "assert(api.IsViewOnly())"),
        ("C_BlizzCon2026", FOREVER, "assert(api.IsActive())"),
        (
            "C_Browser",
            MODERN,
            "assert(select('#',api.CloseFullscreenBrowser())==0)",
        ),
        (
            "C_CinematicList",
            MODERN,
            "assert(api.GetUICinematicList()[1].title=='Homecoming')",
        ),
        (
            "C_CombatLogInternal",
            FOREVER,
            "assert(api.GetCurrentEventInfo()=='record')",
        ),
        (
            "C_ConfigurationWarnings",
            NO_WRATH,
            "assert(api.GetConfigurationWarnings()[1]==4); api.SetConfigurationWarningSeen(4); assert(api.GetConfigurationWarningSeen(4) and #api.GetConfigurationWarnings()==0)",
        ),
        ("C_CovenantPreview", MODERN, "api.CloseFromUI()"),
        ("C_Debug", LEGACY, "api.PrintToDebugWindow('diagnostic')"),
        (
            "C_DistrictUtils",
            FOREVER,
            "assert(api.GetAvailableSuperDistricts()[1].displayName=='West')",
        ),
        ("C_EncounterEvents", MODERN, "assert(api.HasEventInfo(12))"),
        (
            "C_EncounterWarnings",
            MODERN,
            "api.SetWarningsShown(true); assert(api.GetWarningsShown())",
        ),
        (
            "C_EventToastManager",
            MODERN,
            "assert(api.GetNextToastToDisplay().title=='Toast'); api.RemoveCurrentToast(); assert(api.GetNextToastToDisplay()==nil)",
        ),
        (
            "C_Flyout",
            FOREVER,
            "assert(api.GetNumFlyouts()==1 and api.GetFlyoutID(1)==9)",
        ),
        (
            "C_GenericWidgetDisplay",
            MODERN,
            "api.Acknowledge(); api.Close()",
        ),
        (
            "C_Guild",
            ALL,
            "assert(api.IsInGuild() and api.GetGuildInfo('player')=='Explorers')",
        ),
        (
            "C_HeirloomInfo",
            MODERN,
            "api.SetAllCollectionFilters(false); assert(not api.AreAllCollectionFiltersChecked()); api.SetDefaultFilters(); assert(api.AreAllCollectionFiltersChecked())",
        ),
        (
            "C_HouseExterior",
            MODERN,
            "api.SetExteriorDecorHidden(true); assert(api.IsExteriorDecorHidden())",
        ),
        (
            "C_HousingBlueprint",
            MODERN,
            "local code=api.ExportBlueprint('42'); assert(api.IsShareCodeValid(code))",
        ),
        (
            "C_HousingCustomizeMode",
            MODERN,
            "assert(api.IsHouseExteriorDoorHovered())",
        ),
        (
            "C_HousingExpertMode",
            MODERN,
            "api.SetPrecisionSubmode(2); assert(api.GetPrecisionSubmode()==2)",
        ),
        (
            "C_HousingInspectMode",
            MODERN,
            "api.EnterInspectMode(); assert(api.IsInInspectMode()); api.ExitInspectMode(); assert(not api.IsInInspectMode())",
        ),
        (
            "C_HousingNeighborhood",
            MODERN,
            "assert(api.GetNeighborhoodName()=='West')",
        ),
        ("C_InstanceLeaver", MODERN, "assert(api.IsPlayerLeaver())"),
        (
            "C_ItemInteraction",
            MODERN,
            "assert(api.GetItemInteractionSpellId()==123)",
        ),
        (
            "C_LegendaryCrafting",
            MODERN,
            "assert(api.GetRuneforgeModifiers()[1]==9)",
        ),
        ("C_LevelLink", MODERN, "assert(api.IsSpellLocked(123))"),
        (
            "C_LimitedInput",
            MODERN,
            "assert(api.LimitedInputAllowed(1) and not api.LimitedInputAllowed(2))",
        ),
        (
            "C_Login",
            ALL,
            "assert(api.IsLoginReady()); local value=api.GetState(); assert(value==7 or value.auroraState==7)",
        ),
        ("C_LootFrame", FOREVER, "api.TryAutoLoot()"),
        (
            "C_LoreText",
            MODERN,
            "local f=CreateFrame('Frame'); local seen; f:RegisterEvent('LORE_TEXT_UPDATED_CAMPAIGN'); f:SetScript('OnEvent',function(_,_,id,rows) seen=id==21 and #rows==0 end); api.RequestLoreTextForCampaignID(21); assert(seen)",
        ),
        (
            "C_MacOptions",
            NO_WRATH,
            "api.SetOSShortcutsDisabled(true); assert(api.AreOSShortcutsDisabled())",
        ),
        (
            "C_NameUtil",
            FOREVER,
            "assert(api.ReplaceSurnameSeparatorWithLinkSeparator('A B C')=='A-B C')",
        ),
        (
            "C_NeighborhoodInitiative",
            MODERN,
            "api.AddTrackedInitiativeTask(27); assert(api.GetTrackedInitiativeTasks().trackedIDs[1]==27)",
        ),
        (
            "C_PerksProgram",
            MODERN,
            "assert(api.GetCurrencyAmount()==123)",
        ),
        (
            "C_QuestChoice",
            &["classic", "classic-era", "anniversary", "titan"],
            "assert(api.GetQuestChoiceInfo()==9); api.CloseQuestChoice(); assert(api.GetQuestChoiceInfo()==nil)",
        ),
        (
            "C_QuestHub",
            MODERN,
            "assert(api.IsQuestCurrentlyRelatedToHub(21,7))",
        ),
        (
            "C_RealmList",
            FOREVER,
            "assert(api.ShouldShowRealmsAsCheatButton())",
        ),
        (
            "C_Reincarnation",
            FOREVER,
            "api.StartReincarnation('Player-9','Li','Mage',8); assert(api.IsReincarnating() and select(4,api.GetReincarnatingCharacter())==8)",
        ),
        (
            "C_RemixArtifactUI",
            MODERN,
            "assert(api.GetCurrArtifactItemID()==76); api.ClearRemixArtifactItem(); assert(api.GetCurrArtifactItemID()==nil)",
        ),
        (
            "C_ReportSystem",
            ALL,
            "local token=api.InitiateReportPlayer('chat'); assert(token==1); api.SendReportPlayer(token,'example')",
        ),
        (
            "C_ScrappingMachineUI",
            MODERN,
            "assert(api.GetScrapSpellID()==345)",
        ),
        (
            "C_SocialContractGlue",
            NO_WRATH,
            "api.TryUpdateSocialContract()",
        ),
        ("C_SpectatingUI", MODERN, "assert(api.IsSpectating())"),
        (
            "C_SpellDiminish",
            MODERN,
            "assert(api.IsSystemSupported()==retail)",
        ),
        (
            "C_TalkingHead",
            RETAIL,
            "api.SetConversationsDeferred(true); assert(api.GetConversationsDeferred())",
        ),
        (
            "C_TimerunningUI",
            FOREVER,
            "assert(api.GetActiveTimerunningSeasonID()==7)",
        ),
        ("C_TradeInfo", ALL, "api.SetTradeMoney(47)"),
        (
            "C_Trainer",
            FOREVER,
            "api.SetCategorizeTrainerUI(true); assert(api.GetCategorizeTrainerUI())",
        ),
        (
            "C_Trophy",
            RETAIL,
            "assert(api.MonumentGetSelectedTrophyID()==42)",
        ),
        (
            "C_WarbandScene",
            MODERN,
            "local id=api.GetRandomEntryID(); assert(api.HasWarbandScene(id) and api.GetWarbandSceneEntry(id).name=='Random Campsite')",
        ),
        (
            "C_Weather",
            MODERN,
            "assert(api.GetCurrentWeather().intensity==0.75)",
        ),
        (
            "C_WowTokenUI",
            ALL,
            "assert(type(api.StartTokenSell)=='function'); if api.ShouldDisplayInAuctionHouse then assert(api.ShouldDisplayInAuctionHouse()) end",
        ),
    ];
    for (channel, profile) in channel_profiles() {
        let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
        {
            let mut state = env.state.borrow_mut();
            state.bags.insert(0, vec![None]);
            let g = &mut state.gameplay;
            g.account_store_begin_purchase_succeeds = true;
            g.allied_races.entry(44).or_default().male_name = "Explorer".into();
            g.ui_cinematics.resize_with(1, Default::default);
            g.ui_cinematics[0].title = Some("Homecoming".into());
            g.configuration_warnings.resize_with(1, Default::default);
            g.configuration_warnings[0].warning = 4;
            g.remix_selection = serde_json::from_value(serde_json::json!({
                "item": {"itemId":76,"artifactAppearanceId":1,"appearanceModId":2,"altOnTop":false},
                "treeId":3,"specIndex":1,
                "art":{"textureKit":"kit","titleName":"theme","uiModelSceneID":5,"spellVisualKitID":6}
            })).unwrap();
            g.anima_diversion.texture_kit = "anima".into();
            g.gardenweald.ready = 2;
            g.relic_forge_at_forge = true;
            g.azerite_empowered.respec_cost = 123;
            g.black_market.interaction_open = true;
            g.black_market.view_only = true;
            g.blizzcon.active = true;
            g.combat_log.entries.push(vec!["record".into()]);
            g.combat_log.current = Some(0);
            g.active_player_interactions.insert(46);
            g.available_super_district_ids.push(9);
            g.super_district_info_by_id
                .entry(9)
                .or_default()
                .display_name = "West".into();
            g.encounter_events.entry(12).or_default();
            g.event_toasts
                .queue
                .push_back(serde_json::json!({"title":"Toast"}));
            g.spell_flyout_order.push(9);
            g.generic_widget_display.active = Some(4);
            g.guild.name = Some("Explorers".into());
            g.housing.exterior_door_hovered = true;
            g.housing.location.current_neighborhood_name = "West".into();
            g.mythic_plus_leaver = true;
            g.item_interaction
                .get_or_insert_default()
                .interaction_spell_id = Some(123);
            g.runeforge_availability.modifier_items.push(9);
            g.level_link_locked_spells.insert(123);
            g.limited_input_allowed[1] = true;
            g.glue_login.aurora_state = 7;
            g.pending_loot = Some(vec![Some((7, 2))]);
            g.campaign_lore.entry(21).or_default();
            g.perks_program.currency_amount = 123;
            g.quest_choice.get_or_insert_default().id = 9;
            g.quest_hub_related_quests.entry(7).or_default().insert(21);
            g.glue_login.realms_cheat_button_visible = true;
            g.scrapping_selection.spell_id = 345;
            g.spectating = true;
            g.active_timerunning_season_id = 7;
            g.trade_offer.get_or_insert_default();
            g.monument.saved_id = Some(42);
            g.weather.intensity = 0.75;
            g.wow_token.auction_house_feature_enabled = true;
        }
        for (name, channels, probe) in cases {
            let script = if channels.contains(&channel) {
                format!(
                    "local retail={}; local api={name}; assert(type(api)=='table' and api.UnimplementedStageThreeMethod==nil); {probe}",
                    channel == "retail"
                )
            } else {
                format!("assert({name}==nil)")
            };
            env.exec(&script)
                .unwrap_or_else(|error| panic!("{channel} {name}: {error}"));
        }
        let s = env.state.borrow();
        let g = &s.gameplay;
        assert_eq!(g.last_account_store_purchase_request, Some(24));
        assert_eq!(g.trade_offer.as_ref().unwrap().money, 47);
        assert!(g.pending_reports.is_empty());
        if MODERN.contains(&channel) {
            assert!(!g.active_player_interactions.contains(&46));
            assert_eq!(g.generic_widget_display.last_acknowledged, Some(4));
            assert_eq!(g.generic_widget_display.last_closed, Some(4));
        }
        if NO_WRATH.contains(&channel) {
            assert_eq!(g.achievement_telemetry.len(), 1);
            assert!(g.social_contract_accepted);
        }
        if LEGACY.contains(&channel) {
            assert_eq!(
                g.console_output.last().map(String::as_str),
                Some("diagnostic")
            );
        }
        if channel == "forever" {
            assert_eq!(s.bags[&0][0], Some((7, 2)));
            assert!(g.pending_loot.is_none());
        }
    }
    Ok(())
}

#[test]
fn final_upstream_namespaces_obey_profile_and_stub_contracts() -> LuaResult<()> {
    use lychee_emulate::SourceFamily::{Forever, Mainline, WrathTitan};
    for (channel, profile) in channel_profiles() {
        let family = profile.source_family;
        let modern = family.is_mainline_family();
        let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
        {
            let mut sim = env.state.borrow_mut();
            sim.bags.insert(0, vec![Some((127, 1))]);
            let g = &mut sim.gameplay;
            g.auction_replicate_items.push(Default::default());
            g.character_create_background_model = 32;
            g.chromie_campaigns.push(Default::default());
            g.chromie_campaigns[0].id = 19;
            g.chromie_time_eligible = true;
            g.contribution_collectors=serde_json::from_value(serde_json::json!({
                "collectors":[],"contributions":{},"active_contributions":[17],"last_contribution_request":null
            })).unwrap();
            g.heirlooms.push(Default::default());
            g.heirlooms[0].item_id = 127;
            g.invasions.insert(3, 177);
            g.islands_queue.weekly_quest_id = Some(321);
            g.loot_rolls.insert(17, 35.);
            g.item_set_catalog.sets.push(Default::default());
            g.item_set_catalog.sets[0].set_id = 39;
            g.new_bag_items.insert((0, 1), 127);
            g.profession_spec_inputs.tab_states.insert(8, 3);
            g.completed_encounters.push(Default::default());
            g.completed_encounters[0].map_id = 2;
            g.completed_encounters[0].completed_encounter_ids.push(19);
            g.show_trade_warning = true;
            g.soulbind_view = serde_json::from_value(serde_json::json!({"activeId":31})).unwrap();
            g.shared_character_services.has_free_promotional_upgrade = true;
        }
        env.exec("C_FriendList.AddFriend('Lea')")?;
        for (ns, method, present, probe) in [
            (
                "C_AuctionHouse",
                "GetNumReplicateItems",
                true,
                "assert(f()==1)",
            ),
            (
                "C_BehavioralMessaging",
                "SendNotificationReceipt",
                modern,
                "f(8,2,3)",
            ),
            (
                "C_CharacterCreation",
                "GetCreateBackgroundModel",
                modern,
                "assert(f()==32)",
            ),
            (
                "C_ChromieTime",
                "GetChromieTimeExpansionOption",
                modern,
                "C_ChromieTime.SelectChromieTimeOption(19); assert(f(19).alreadyOn)",
            ),
            (
                "C_ContributionCollector",
                "GetActive",
                modern,
                "assert(f()==17)",
            ),
            (
                "C_CreatureInfo",
                "GetCreatureTypeInfo",
                true,
                "assert(f(7).name=='Humanoid')",
            ),
            (
                "C_Heirloom",
                "IsItemHeirloom",
                true,
                "assert(f(127) and not f(1))",
            ),
            (
                "C_InvasionInfo",
                "GetInvasionForUiMapID",
                modern,
                "assert(f(3)==177 and f(0)==nil)",
            ),
            (
                "C_IslandsQueue",
                "GetIslandsWeeklyQuestID",
                modern,
                "assert(f()==321)",
            ),
            ("C_ItemUpgrade", "ClearItemUpgrade", true, "f()"),
            (
                "C_Loot",
                "GetLootRollDuration",
                modern,
                "assert(f(17)==35 and f(1)==nil)",
            ),
            (
                "C_LootJournal",
                "GetItemSets",
                modern,
                "assert(f()[1].setID==39)",
            ),
            (
                "C_NewItems",
                "IsNewItem",
                true,
                "assert(f(0,1)); C_NewItems.RemoveNewItem(0,1); assert(not f(0,1))",
            ),
            (
                "C_ProfSpecs",
                "GetStateForTab",
                modern,
                "assert(f(8,1)==3 and f(9,1)==0)",
            ),
            (
                "C_RaidLocks",
                "IsEncounterComplete",
                modern,
                "assert(f(2,19) and not f(2,20))",
            ),
            (
                "C_SecureTransfer",
                "ShouldShowTradeOfferWarning",
                modern,
                "assert(f()==true)",
            ),
            (
                "C_SharedCharacterServices",
                "HasFreePromotionalUpgrade",
                family == Mainline,
                "assert(f())",
            ),
            (
                "C_Social",
                "GetFriendInfo",
                true,
                "assert(f(1).name=='Lea' and f(0)==nil)",
            ),
            (
                "C_Soulbinds",
                "GetActiveSoulbindID",
                true,
                "assert(f()==31)",
            ),
            (
                "C_Tutorial",
                "HasSeenTutorial",
                true,
                "C_Tutorial.AcknowledgeTutorial(12); assert(f(12))",
            ),
            (
                "C_VideoOptions",
                "GetCurrentGameWindowSize",
                modern,
                "assert(f().x==1920); C_VideoOptions.SetGameWindowSize(800,600); assert(f().y==600)",
            ),
        ] {
            if !present {
                env.exec(&format!("assert({ns}==nil)"))
                    .unwrap_or_else(|e| panic!("{channel} {ns}: {e}"));
                continue;
            }
            let path = format!("{ns}.{method}");
            env.exec(&format!(
                "stageFourProbe={path}; local f=stageFourProbe; {probe}"
            ))
            .unwrap_or_else(|e| panic!("{channel} {path}: {e}"));
            let result = env.apply_stub(AdminAction::StubApi {
                api: path.clone(),
                returns: vec!["intercepted".into()],
                sequence: vec![],
                match_args: None,
                provenance: DataProvenance::SyntheticSeed,
            });
            if ns == "C_SecureTransfer" {
                assert!(result.is_err());
                env.exec("assert(stageFourProbe()==true)")?;
            } else {
                result?;
                env.exec("assert(stageFourProbe()=='intercepted')")?;
                env.apply_stub(AdminAction::ClearApiStub { api: Some(path) })?;
            }
        }
        assert_eq!(
            env.state
                .borrow()
                .gameplay
                .behavioral_messaging_receipts
                .len(),
            usize::from(modern)
        );
        env.exec(&format!("assert((C_ItemUpgrade.CanUpgradeItem ~= nil)=={});assert((C_Tutorial.SendTutorialStartButtonTelem ~= nil)=={})",family!=WrathTitan,family==Forever))?;
    }
    Ok(())
}

#[test]
fn cached_upstream_methods_intercept_and_clear_independently() -> LuaResult<()> {
    let mut env = environment(Files::default())?;
    env.exec("readWeather=C_Weather.GetCurrentWeather; checkBlueprint=C_HousingBlueprint.IsShareCodeValid")?;
    for path in [
        "C_Weather.GetCurrentWeather",
        "C_HousingBlueprint.IsShareCodeValid",
    ] {
        env.apply_stub(AdminAction::StubApi {
            api: path.into(),
            returns: vec!["override".into()],
            sequence: vec![],
            match_args: None,
            provenance: DataProvenance::SyntheticSeed,
        })?;
    }
    env.exec("assert(readWeather()=='override' and checkBlueprint('')=='override')")?;
    env.apply_stub(AdminAction::ClearApiStub {
        api: Some("C_Weather.GetCurrentWeather".into()),
    })?;
    env.exec("assert(type(readWeather())=='table' and checkBlueprint('')=='override')")?;
    env.apply_stub(AdminAction::ClearApiStub { api: None })?;
    env.exec("assert(checkBlueprint('')==false)")
}

// Runtime union of the namespaces registered by Rust in Osso/wow-ui-sim@41075c91.
#[test]
fn pinned_rust_namespaces_have_callable_members_across_the_six_products() -> LuaResult<()> {
    use lychee_lua_vm::{LuaApiMut, Val};
    use std::collections::BTreeSet;
    let pinned: BTreeSet<_> = include_str!("fixtures/upstream-rust-namespaces.txt")
        .lines()
        .collect();
    assert_eq!(pinned.len(), 248);
    let mut found = BTreeSet::new();
    for (channel, profile) in channel_profiles() {
        let mut files = Files::default();
        files.add(
            "Blizzard_ParityFixture",
            "Blizzard_ParityFixture.toc",
            "probe.lua [LoadIntoEnvironment secure]",
        );
        files.add(
            "Blizzard_ParityFixture",
            "probe.lua",
            r#"
            assert(type(C_CombatLogSecure.GetEntryCount()) == 'number')
            assert(type(C_StoreSecure.GetCurrentRealmCategory()) == 'number')
            assert(type(C_SecureTransfer.ShouldShowTradeOfferWarning()) == 'boolean')
        "#,
        );
        let mut env = environment_with(profile, files, Arc::new(FallbackIntlProvider))?;
        if channel == "retail" {
            env.load_addon("Blizzard_ParityFixture")?;
            assert!(env.state.borrow().lua_errors.is_empty());
            found.extend(["C_CombatLogSecure", "C_StoreSecure", "C_SecureTransfer"]);
        }
        env.exec(
            r#"function hasNativeNamespaceMember(ns)
            local t=rawget(_G,ns)
            if type(t)~="table" then return false end
            for k,v in next,t do if type(v)=="function" then return true end end
            return false
        end"#,
        )?;
        for &ns in &pinned {
            env.exec(&format!(
                "nativeNamespacePresent=hasNativeNamespaceMember('{ns}')"
            ))?;
            if env.lua.state_mut().get_global_val("nativeNamespacePresent") == Val::Bool(true) {
                found.insert(ns);
            }
        }
    }
    assert_eq!(
        pinned.difference(&found).collect::<Vec<_>>(),
        Vec::<&&str>::new()
    );
    Ok(())
}

#[test]
fn native_namespace_tree_contains_no_lua_files() {
    let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/c_api")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                assert!(
                    !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lua")),
                    "{}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn six_product_widget_inheritance_clear_point_and_cvar_info() -> LuaResult<()> {
    for (channel, profile) in channel_profiles() {
        let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
        env.exec(
            r#"
            assert(type(C_CVar.GetCVarInfo) == "function", "C_CVar.GetCVarInfo missing")
            local f = CreateFrame("Frame", nil, UIParent)
            f:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 10, -10)
            f:SetPoint("TOPRIGHT", UIParent, "TOPRIGHT", -10, -10)
            assert(f:GetNumPoints() == 2, "expected 2 points")
            f:ClearPoint("TOPRIGHT")
            assert(f:GetNumPoints() == 1 and f:GetPoint(1) == "TOPLEFT", "ClearPoint failed: " .. tostring(f:GetNumPoints()) .. "," .. tostring(f:GetPoint(1)))
            f:SetScript("OnShow", function() end)
            f:ClearScripts()
            assert(f:GetScript("OnShow") == nil, "ClearScripts failed")
            _G.__unitCbFired = 0
            f:RegisterUnitEventCallback("UNIT_HEALTH", function() _G.__unitCbFired = _G.__unitCbFired + 1 end, "player")
            f:ClearScripts()
            f:RegisterUnitEventCallback("UNIT_HEALTH", function() _G.__unitCbFired = _G.__unitCbFired + 1 end, "player")
            assert(type(f.RegisterUnitEventCallback) == "function", "RegisterUnitEventCallback missing")
            f:SetHyperlinkPropagateToParent(true)
            assert(f:DoesHyperlinkPropagateToParent() == true, "DoesHyperlinkPropagateToParent failed")

            local fs = f:CreateFontString(nil, "OVERLAY")
            local tex = f:CreateTexture(nil, "ARTWORK")
            for _, r in ipairs({ fs, tex }) do
                for _, m in ipairs({
                    "AdjustPointsOffset", "ClearPoint", "ClearPointsOffset", "ClearScripts",
                    "CollapsesLayout", "SetCollapsesLayout", "EnableMouse", "EnableMouseMotion",
                    "CanPropagateMouseClicks", "CanPropagateMouseMotion", "GetDebugName",
                    "GetSourceLocation", "IsAnchoringSecret",
                }) do
                    assert(type(r[m]) == "function", "missing Region method " .. m)
                end
            end

            local eb = CreateFrame("EditBox", nil, UIParent)
            eb:SetText("line1\nline2")
            assert(eb:GetNumLines() == 2, "EditBox:GetNumLines expected 2, got " .. tostring(eb:GetNumLines()))
            eb:SetIndentedWordWrap(true)
            assert(eb:GetIndentedWordWrap() == true, "EditBox:GetIndentedWordWrap expected true, got " .. tostring(eb:GetIndentedWordWrap()))
            "#,
        )?;
        env.state
            .borrow_mut()
            .events
            .push(lychee_emulate::event::Event {
                name: "UNIT_HEALTH".into(),
                args: vec![lychee_emulate::event::EventArg::String("player".into())],
            });
        env.advance_us(1)?;
        env.exec(r#"assert(_G.__unitCbFired == 1, "expected RegisterUnitEventCallback to fire after ClearScripts, got " .. tostring(_G.__unitCbFired))"#)?;
        if matches!(channel, "retail" | "forever") {
            env.exec(
                r#"
                local f = CreateFrame("Frame", nil, UIParent)
                for _, m in ipairs({
                    "AddAccessRestrictions", "CanBeAccessedInContext",
                    "HasAnyAccessRestrictions", "HasAccessConstraints",
                    "HasAnyForbiddenAspects", "IsRolesetFiltered",
                }) do
                    assert(type(f[m]) == "function", "missing 12.x Frame method " .. m)
                end
                "#,
            )?;
        }
    }
    Ok(())
}

#[test]
fn six_product_shared_cvars_and_hot_path_c_apis() -> LuaResult<()> {
    for (channel, profile) in channel_profiles() {
        let mut env = environment_with(profile, Files::default(), Arc::new(FallbackIntlProvider))?;
        env.exec(
            r#"
            for _, name in ipairs({
                "useUiScale", "uiscale", "colorblindMode", "WeatherDensity",
                "ActionButtonUseKeyDown", "lockActionBars", "countdownForCooldowns",
                "UberTooltips", "chatMouseScroll", "Sound_EnableSFX", "Sound_MasterVolume",
                "nameplateGlobalScale", "nameplateMotionSpeed", "scriptErrors",
                "timeMgrUseMilitaryTime", "showTutorials", "questPOI",
            }) do
                local v, def = C_CVar.GetCVarInfo(name)
                assert(v ~= nil and def ~= nil, "missing shared CVar " .. name)
                assert(C_CVar.GetCVar(name) == v, "C_CVar.GetCVar mismatch for " .. name)
            end

            assert(C_Spell.GetSpellCooldown(99999999) == nil, "unknown spell cooldown must be nil")
            assert(C_Spell.GetSpellCharges(133) == nil)
            assert(C_Spell.GetSpellDescription(133) == "")
            assert(type(C_Spell.GetSpellPowerCost(133)) == "table")
            assert(C_Spell.GetSpellCastCount(133) == 0)
            assert(C_Spell.GetOverrideSpell(133) == 133 and C_Spell.GetBaseSpell(133) == 133)
            local usable, oom = C_Spell.IsSpellUsable(133)
            assert(usable == false and oom == false)
            assert(C_SpellBook.GetNumSpellBookSkillLines() == 0)
            assert(C_SpellBook.FindSpellOverrideByID(133) == 133)

            local acd = C_ActionBar.GetActionCooldown(1)
            assert(type(acd) == "table" and acd.duration == 0 and acd.modRate == 1)
            assert(C_ActionBar.GetActionDisplayCount(1) == "")

            assert(C_Item.DoesItemExist({ bagID = 0, slotIndex = 1 }) == false)
            assert(C_Item.DoesItemExistByID(6948) == false)
            assert(C_Item.IsLocked({ bagID = 0, slotIndex = 1 }) == false)
            assert(C_Item.GetItemMaxStackSizeByID(6948) == 1)
            assert(type(C_Item.GetItemStats("item:6948")) == "table")
            local start, dur, enable = C_Item.GetItemCooldown("item:6948")
            assert(start == 0 and dur == 0 and (enable == true or enable == 1))

            assert(C_UnitAuras.GetBuffDataByIndex("player", 1) == nil)
            assert(C_UnitAuras.GetDebuffDataByIndex("player", 1) == nil)

            assert(C_QuestLog.IsOnQuest(42) == false)
            assert(C_QuestLog.GetNumQuestWatches() == 0)
            assert(C_QuestLog.AddQuestWatch(42) == true)
            assert(C_QuestLog.GetNumQuestWatches() == 1 and C_QuestLog.GetQuestIDForQuestWatchIndex(1) == 42)
            assert(C_QuestLog.RemoveQuestWatch(42) == true and C_QuestLog.GetNumQuestWatches() == 0)
            assert(type(C_QuestLog.GetQuestObjectives(42)) == "table")

            assert(C_Map.HasUserWaypoint() == false and C_Map.GetUserWaypoint() == nil)
            local w, h = C_Map.GetMapWorldSize(1)
            assert(w == 0 and h == 0)
            local minX, maxX, minY, maxY = C_Map.GetMapRectOnMap(1, 1)
            assert(minX == 0 and maxX == 1 and minY == 0 and maxY == 1)

            assert(C_PvP.IsRatedArena() == false)
            assert(C_PvP.IsRatedBattleground() == false)
            assert(C_PvP.IsRatedSoloRBG() == false)

            assert(type(SendChatMessage) == "function")
            assert(type(C_ChatInfo.SendChatMessage) == "function")
            assert(type(C_ChatInfo.SendAddonMessageLogged) == "function")
            assert(C_Item.GetItemClassInfo(2) == "Weapon" and GetItemClassInfo(4) == "Armor")
            "#,
        )?;
        if matches!(channel, "retail" | "forever") {
            env.exec(
                r#"
                local layouts = C_EditMode.GetLayouts()
                assert(type(layouts) == "table" and type(layouts.layouts) == "table")
                assert(type(C_Traits.GetTreeNodes(1)) == "table")
                assert(type(C_TooltipInfo.GetUnit) == "function")
                assert(type(C_TooltipInfo.GetSpellByID) == "function")
                assert(type(C_TooltipInfo.GetHyperlink) == "function")
                "#,
            )?;
        }
    }
    Ok(())
}
