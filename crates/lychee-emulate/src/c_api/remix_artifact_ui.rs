// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_artifact_ui/supplement.rs, GPL-3.0-only).
use crate::lua_api::{sim, sim_mut};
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

fn clear_remix(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.remix_selection = None;
    Ok(0)
}

fn selection(state: &LuaState) -> LuaResult<Option<RemixSelection>> {
    Ok(sim(state)?.gameplay.remix_selection.clone())
}

fn optional_number(value: Option<u32>) -> Val {
    value.map_or(Val::Nil, |number| Val::Num(f64::from(number)))
}

fn remix_item_id(state: &mut LuaState) -> LuaResult<u32> {
    let item = selection(state)?.map(|entry| entry.item.item_id);
    state.push(optional_number(item));
    Ok(1)
}

fn remix_tree(state: &mut LuaState) -> LuaResult<u32> {
    let tree = selection(state)?.and_then(|entry| entry.tree_id);
    state.push(optional_number(tree));
    Ok(1)
}

fn remix_spec(state: &mut LuaState) -> LuaResult<u32> {
    let spec = selection(state)?.and_then(|entry| entry.spec_index);
    state.push(optional_number(spec));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_RemixArtifactUI",
        &[
            ("ClearRemixArtifactItem", clear_remix),
            ("GetCurrArtifactItemID", remix_item_id),
            ("GetCurrItemSpecIndex", remix_spec),
            ("GetCurrTraitTreeID", remix_tree),
        ],
    )
}
