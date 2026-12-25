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
