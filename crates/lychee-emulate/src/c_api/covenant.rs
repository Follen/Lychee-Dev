use crate::c_api::source_family;
use crate::lua_api::{encoding::json_to_lua_value, frame::event, sim};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calling {
    #[serde(rename = "questID")]
    pub quest_id: u32,
    #[serde(rename = "factionID")]
    pub faction_id: u32,
    pub icon: u32,
    pub num_objectives: u32,
    pub turnin_requirement_text: Option<String>,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if source_family(s)?.is_mainline_family() {
        c_ns!(s, "C_CovenantCallings", {
            "AreCallingsUnlocked" => sim_get!(gameplay.covenant_callings.is_some()),
            "RequestCallings" => |s| {
                let rows = serde_json::json!(
                    sim(s)?
                        .gameplay
                        .covenant_callings
                        .as_deref()
                        .unwrap_or_default()
                );
                let payload = json_to_lua_value(s, rows);
                event(s, "COVENANT_CALLINGS_UPDATED", &[payload])?;
                Ok(0)
            },
        })?;
    }
    Ok(())
}
