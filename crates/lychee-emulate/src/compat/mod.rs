use crate::{RuntimeProfile, SourceFamily};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val};

pub(crate) fn is_core_addon(name: &str) -> bool {
    matches!(
        name,
        "Blizzard_SharedXMLBase"
            | "Blizzard_SharedXML"
            | "Blizzard_FrameXMLBase"
            | "Blizzard_FrameXML"
            | "Blizzard_UIParent"
            | "Blizzard_UIParentPanelManager"
            | "Blizzard_CharacterFrame"
            | "Blizzard_EditMode"
            | "Blizzard_ActionBar"
            | "Blizzard_MainMenuBarBagButtons"
            | "Blizzard_ChatFrame"
            | "Blizzard_UIPanels_Game"
            | "Blizzard_Minimap"
            // QuestMapFrame is parented by the map canvas before PLAYER_ENTERING_WORLD.
            | "Blizzard_WorldMap"
            | "Blizzard_Settings"
            | "Blizzard_Settings_Shared"
    )
}

pub(crate) fn install(lua: &mut Lua, profile: &RuntimeProfile) -> LuaResult<()> {
    // Blizzard_ProjectConstants and the family FrameXML constants publish these IDs.
    let project_id = match profile.source_family {
        SourceFamily::Mainline => 1,
        SourceFamily::Forever => 18,
        SourceFamily::Mists => 19,
        SourceFamily::WrathTitan => 11,
        SourceFamily::Anniversary => 5,
        SourceFamily::ClassicEra => 2,
    };
    lua.set_global_val("WOW_PROJECT_ID", Val::Num(project_id.into()))?;
    for (key, id) in [
        ("WOW_PROJECT_MAINLINE", 1),
        ("WOW_PROJECT_CLASSIC", 2),
        ("WOW_PROJECT_BURNING_CRUSADE_CLASSIC", 5),
        ("WOW_PROJECT_WRATH_CLASSIC", 11),
        ("WOW_PROJECT_CATACLYSM_CLASSIC", 14),
        ("WOW_PROJECT_CAMELOT", 18),
        ("WOW_PROJECT_MISTS_CLASSIC", 19),
    ] {
        lua.set_global_val(key, Val::Num(id.into()))?;
    }
    Ok(())
}
