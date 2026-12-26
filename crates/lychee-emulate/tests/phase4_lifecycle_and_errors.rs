use lychee_emulate::{
    ActionPlan, AdminAction, AlignmentLevel, BlizzardBootMode, BytecodeCachePolicy, EmulateSession,
    FallbackIntlProvider, FallbackTextMeasurer, NullDataProvider, RuntimeProfile, SessionConfig,
};
use std::{rc::Rc, sync::Arc};

#[path = "support/files.rs"]
mod files;
use files::Files;

fn new_session(channel: &str, interface: u32, files: Files) -> EmulateSession {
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
fn initial_actions_seed_class_and_spec_before_addon_load_and_survive_reload() {
    let mut files = Files::default();
    files.add("DruidOnly", "DruidOnly.toc", "init.lua");
    files.add(
        "DruidOnly",
        "init.lua",
        r#"
        local _, classFile = UnitClass("player")
        local spec = C_SpecializationInfo.GetSpecialization()
        _G.LOAD_SEEN = {
            classFile = classFile,
            spec = spec,
            name = UnitName("player"),
            level = UnitLevel("player"),
            adminExposed = (_G.A_Admin ~= nil),
            specChangedDuringLoad = false,
        }
        if classFile ~= "DRUID" then
            _G.DRUID_INIT_RAN = false
            return
        end
        _G.DRUID_INIT_RAN = true
        local f = CreateFrame("Frame")
        f:RegisterEvent("PLAYER_SPECIALIZATION_CHANGED")
        f:SetScript("OnEvent", function(_, ev)
            if ev == "PLAYER_SPECIALIZATION_CHANGED" then
                _G.SPEC_EVENTS = (_G.SPEC_EVENTS or 0) + 1
            end
        end)
        "#,
    );

    let plan = ActionPlan::parse_json(
        r#"{
            "initial": [
                {"op": "set_unit_identity", "unit": "player", "name": "River", "class_file": "DRUID", "level": 80},
                {"op": "set_specialization", "spec_index": 2}
            ],
            "actions": [
                {"op": "set_specialization", "spec_index": 3}
            ]
        }"#,
    )
    .expect("valid ActionPlan");
    plan.validate().expect("valid initial actions");

    let mut session = new_session("retail", 120_107, files);
    session
        .apply_initial_actions(&plan.initial)
        .expect("apply_initial_actions");
    session.fire_startup_events().expect("boot");

    let boot_check = session
        .eval_addon_lua(
            r#"return table.concat({
                tostring(DRUID_INIT_RAN),
                tostring(LOAD_SEEN.classFile),
                tostring(LOAD_SEEN.spec),
                tostring(LOAD_SEEN.name),
                tostring(LOAD_SEEN.level),
                tostring(LOAD_SEEN.adminExposed),
                tostring(SPEC_EVENTS or 0),
            }, "|")"#,
        )
        .expect("eval boot check");
    assert_eq!(boot_check, "true|DRUID|2|River|80|false|0");

    // Runtime action fires event and updates spec to 3.
    session.apply_actions(&plan.actions).expect("apply runtime");
    let runtime_check = session
        .eval_addon_lua(
            "return tostring(C_SpecializationInfo.GetSpecialization()) .. '|' .. tostring(SPEC_EVENTS)",
        )
        .expect("eval runtime");
    assert_eq!(runtime_check, "3|1");

    // ReloadUI preserves current world state (DRUID, spec 3, River) without firing spurious initial events.
    session.eval_addon_lua("ReloadUI()").expect("ReloadUI");
    assert!(session.service_ui_reload().expect("service_ui_reload"));

    let reload_check = session
        .eval_addon_lua(
            r#"return table.concat({
                tostring(DRUID_INIT_RAN),
                tostring(LOAD_SEEN.classFile),
                tostring(LOAD_SEEN.spec),
                tostring(LOAD_SEEN.name),
                tostring(SPEC_EVENTS or 0),
            }, "|")"#,
        )
        .expect("eval after reload");
    assert_eq!(reload_check, "true|DRUID|3|River|0");
}

#[test]
fn action_plan_rejects_runtime_only_ops_in_initial_and_accepts_legacy_arrays() {
    let bad = ActionPlan::parse_json(r#"{"initial":[{"op":"step_clock","delta_us":100}]}"#)
        .expect("parse json");
    let err = bad.validate().expect_err("runtime-only op must fail");
    assert!(err.contains("step_clock"), "got: {err}");

    let legacy = ActionPlan::parse_json(r#"[{"op":"set_combat","in_combat":true}]"#)
        .expect("legacy bare array still parses");
    assert!(legacy.initial.is_empty());
    assert_eq!(legacy.actions.len(), 1);
}

#[test]
fn callback_errors_and_minimal_ui_primitives_work_across_channels() {
    let mut session = new_session("retail", 120_107, Files::default());
    session.fire_startup_events().expect("boot");

    // Minimal UI primitives from Issue #46 work cleanly.
    let primitives = session
        .eval_addon_lua(
            r#"
            local c = CreateColor(1, 0.5, 0, 1)
            local cd = C_Spell.GetSpellCooldownDuration(116)
            local targeting = SpellIsTargeting()
            local baseCd, gcd = GetSpellBaseCooldown(116)
            local actor = C_ModelInfo.GetModelSceneActorInfoByID(42)
            local colors = C_UIColor.GetColors()
            local ring = C_Texture.GetAtlasInfo("Spinner_Ring")
            return table.concat({
                c:GenerateHexColor(),
                tostring(cd:GetRemainingDuration()),
                tostring(targeting),
                tostring(baseCd) .. "/" .. tostring(gcd),
                tostring(actor.scriptTag),
                type(colors),
                tostring(ring.width),
            }, "|")
            "#,
        )
        .expect("primitives eval");
    assert_eq!(primitives, "ffff8000|0|false|0/1500|actor_42|table|142");

    // Errors in OnUpdate, RegisterEventCallback, and secureexecuterange are all captured in lua_errors
    // while pcall still catches addon-handled errors without polluting lua_errors.
    session
        .eval_addon_lua(
            r#"
            local ok = pcall(function() error("handled_by_pcall") end)
            assert(not ok)
            local f = CreateFrame("Frame", "ErrProbeFrame", UIParent)
            f:SetScript("OnUpdate", function() error("boom_on_update") end)
            f:Show()
            RegisterEventCallback("PLAYER_TARGET_CHANGED", function() error("boom_event_cb") end)
            secureexecuterange({1, 2}, function(k) if k == 1 then error("boom_secure_range") end end)
            "#,
        )
        .expect("install callbacks");
    session.step_frames(1).expect("step OnUpdate");
    let _ = session.apply_actions(&[AdminAction::SetTarget {
        unit_guid: Some("Creature-1".into()),
    }]);

    let errors = session.lua_errors().join("\n");
    assert!(
        !errors.contains("handled_by_pcall"),
        "pcall leaked: {errors}"
    );
    assert!(
        errors.contains("boom_on_update"),
        "missing OnUpdate error: {errors}"
    );
    assert!(
        errors.contains("boom_event_cb"),
        "missing RegisterEventCallback error: {errors}"
    );
    assert!(
        errors.contains("boom_secure_range"),
        "missing secureexecuterange error: {errors}"
    );
}

#[test]
fn model_scene_create_actor_and_lifecycle() {
    let mut session = new_session("retail", 120107, Files::default());
    session.fire_startup_events().expect("startup");
    let out = session
        .eval_addon_lua(
            r#"
            local ms = CreateFrame("ModelScene", "TestModelScene", UIParent)
            local a1 = ms:CreateActor("player")
            assert(a1 ~= nil and a1:GetObjectType() == "ModelSceneActor")
            assert(ms:GetNumActors() == 1)
            assert(ms:GetActorAtIndex(1) == a1)
            assert(ms:GetActorByTag("player") == a1)
            assert(ms:GetPlayerActor() == a1)
            assert(a1:SetModelByFileID(12345) == true)
            assert(a1:GetModelFileID() == 12345)
            assert(a1:IsLoaded() == true)
            ms:SetPaused(true)
            assert(ms:GetPaused() == true)
            a1:ApplyFromModelSceneActorInfo()
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn font_string_measurement_strips_wow_markup_and_measures_inline_icons() {
    let mut session = new_session("forever", 16001, Files::default());
    session.fire_startup_events().expect("startup");
    let out = session
        .eval_addon_lua(
            r#"
            local header = CreateFrame("Frame", "MarkupHeader", UIParent)
            header:SetSize(800, 60)
            header:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 10, -10)

            local plain = header:CreateFontString(nil, "OVERLAY")
            plain:SetFont("Fonts\\ARHei.ttf", 17, "")
            plain:SetPoint("LEFT", header, "LEFT", 16, 0)
            plain:SetText("荔枝工具箱")

            local colored = header:CreateFontString(nil, "OVERLAY")
            colored:SetFont("Fonts\\ARHei.ttf", 17, "")
            colored:SetPoint("LEFT", header, "LEFT", 16, 0)
            colored:SetText("|cffE87983荔枝|r|cffFFFFFF工具箱|r")

            local named = header:CreateFontString(nil, "OVERLAY")
            named:SetFont("Fonts\\ARHei.ttf", 17, "")
            named:SetPoint("LEFT", header, "LEFT", 16, 0)
            named:SetText("|cnWHITE_FONT_COLOR:荔枝工具箱|r")

            local linked = header:CreateFontString(nil, "OVERLAY")
            linked:SetFont("Fonts\\ARHei.ttf", 17, "")
            linked:SetPoint("LEFT", header, "LEFT", 16, 0)
            linked:SetText("|Hitem:19019|h荔枝工具箱|h")

            local tabsPlain = CreateFrame("Frame", nil, header)
            tabsPlain:SetSize(100, 30)
            tabsPlain:SetPoint("LEFT", plain, "RIGHT", 28, 0)

            local tabsColored = CreateFrame("Frame", nil, header)
            tabsColored:SetSize(100, 30)
            tabsColored:SetPoint("LEFT", colored, "RIGHT", 28, 0)

            local eps = 0.01
            assert(math.abs(colored:GetWidth() - plain:GetWidth()) < eps,
                "colored GetWidth=" .. colored:GetWidth() .. " plain=" .. plain:GetWidth())
            assert(math.abs(colored:GetStringWidth() - plain:GetStringWidth()) < eps,
                "colored GetStringWidth=" .. colored:GetStringWidth() .. " plain=" .. plain:GetStringWidth())
            assert(math.abs(colored:GetUnboundedStringWidth() - plain:GetUnboundedStringWidth()) < eps)
            assert(math.abs(named:GetStringWidth() - plain:GetStringWidth()) < eps)
            assert(math.abs(linked:GetStringWidth() - plain:GetStringWidth()) < eps)
            assert(math.abs(tabsColored:GetLeft() - tabsPlain:GetLeft()) < eps,
                "tabsColored left=" .. tabsColored:GetLeft() .. " tabsPlain=" .. tabsPlain:GetLeft())

            local emptyMarkup = header:CreateFontString(nil, "OVERLAY")
            emptyMarkup:SetFont("Fonts\\ARHei.ttf", 17, "")
            emptyMarkup:SetText("|cffFFFFFF|r")
            assert(emptyMarkup:GetStringWidth() == 0, "empty markup width=" .. emptyMarkup:GetStringWidth())
            assert(emptyMarkup:GetNumLines() == 0, "empty markup lines=" .. emptyMarkup:GetNumLines())

            local multiline = header:CreateFontString(nil, "OVERLAY")
            multiline:SetFont("Fonts\\ARHei.ttf", 14, "")
            multiline:SetText("Line1|nLine2")
            assert(multiline:GetNumLines() == 2, "multiline lines=" .. multiline:GetNumLines())

            local baseAB = header:CreateFontString(nil, "OVERLAY")
            baseAB:SetFont("Fonts\\ARHei.ttf", 16, "")
            baseAB:SetText("AB")

            local withIcon = header:CreateFontString(nil, "OVERLAY")
            withIcon:SetFont("Fonts\\ARHei.ttf", 16, "")
            withIcon:SetText("A|TInterface\\Icons\\INV_Misc_QuestionMark:16:20|tB")
            local iconDelta = withIcon:GetStringWidth() - baseAB:GetStringWidth()
            assert(math.abs(iconDelta - 20) < eps, "icon delta=" .. iconDelta)

            local withPipe = header:CreateFontString(nil, "OVERLAY")
            withPipe:SetFont("Fonts\\ARHei.ttf", 16, "")
            withPipe:SetText("||")
            local singlePipe = header:CreateFontString(nil, "OVERLAY")
            singlePipe:SetFont("Fonts\\ARHei.ttf", 16, "")
            singlePipe:SetText("|")
            assert(math.abs(withPipe:GetStringWidth() - singlePipe:GetStringWidth()) < eps)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}

#[test]
fn spinner_atlas_fallback_is_case_insensitive() {
    let mut session = new_session("forever", 16001, Files::default());
    session.fire_startup_events().expect("startup");
    let out = session
        .eval_addon_lua(
            r#"
            local lower = C_Texture.GetAtlasInfo("spinner_shadow")
            local mixed = C_Texture.GetAtlasInfo("Spinner_Shadow")
            assert(lower ~= nil and lower.width == 201 and lower.height == 201)
            assert(mixed ~= nil and mixed.width == 201 and mixed.height == 201)
            assert(C_Texture.GetAtlasExists("spinner_shadow") == true)
            assert(C_Texture.GetAtlasExists("spinner_ring") == true)
            assert(C_Texture.GetAtlasExists("spinner_sparks") == true)
            return "ok"
            "#,
        )
        .expect("eval");
    assert_eq!(out, "ok");
}
