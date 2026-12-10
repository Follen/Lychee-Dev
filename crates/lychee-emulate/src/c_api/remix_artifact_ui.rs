// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_artifact_ui/supplement.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemixSelection {
    pub item: RemixItem,
    pub tree_id: Option<u32>,
    pub spec_index: Option<u32>,
    pub art: RemixArt,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemixItem {
    pub item_id: u32,
    pub alt_item_id: Option<u32>,
    pub artifact_appearance_id: u32,
    pub appearance_mod_id: u32,
    pub item_appearance_id: Option<u32>,
    pub alt_item_appearance_id: Option<u32>,
    pub alt_on_top: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemixArt {
    pub texture_kit: String,
    pub title_name: String,
    #[serde(rename = "uiModelSceneID")]
    pub ui_model_scene_id: u32,
    #[serde(rename = "spellVisualKitID")]
    pub spell_visual_kit_id: u32,
}

fn selection(state: &LuaState) -> LuaResult<Option<RemixSelection>> {
    Ok(sim(state)?.gameplay.remix_selection.clone())
}

fn optional_number(value: Option<u32>) -> Val {
    value.map_or(Val::Nil, |number| Val::Num(f64::from(number)))
}

c_ns_fns! { install, "C_RemixArtifactUI";
    "ClearRemixArtifactItem" => sim_set!(|h| h.gameplay.remix_selection = None),
    "GetCurrArtifactItemID" => lua_get!(|state| {
        optional_number(selection(state)?.map(|entry| entry.item.item_id))
    }),
    "GetCurrItemSpecIndex" => lua_get!(|state| {
        optional_number(selection(state)?.and_then(|entry| entry.spec_index))
    }),
    "GetCurrTraitTreeID" => lua_get!(|state| {
        optional_number(selection(state)?.and_then(|entry| entry.tree_id))
    }),
}
