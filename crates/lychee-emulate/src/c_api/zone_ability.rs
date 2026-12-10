use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneAbility {
    #[serde(rename = "zoneAbilityID")]
    pub zone_ability_id: u32,
    pub ui_priority: i32,
    #[serde(rename = "spellID")]
    pub spell_id: u32,
    pub texture_kit: Option<String>,
    pub tutorial_text: Option<String>,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_ZoneAbility",
        &[
            ("GetActiveAbilities", |s| {
                let rows = serde_json::json!(sim(s)?.gameplay.zone_abilities);
                json_to_lua_value(s, rows).into_stack(s)
            }),
            ("GetZoneAbilityIcon", |s| {
                let id = u32::from_stack(s, 1)?;
                let icon = match sim(s)?.data_provider.spell_icon(id) {
                    DataLookup::Found { value, .. } => Some(value),
                    _ => None,
                };
                icon.into_stack(s)
            }),
        ],
    )
}
