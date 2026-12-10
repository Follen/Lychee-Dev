use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, frame::event, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct Entitlements {
    pub choices: Vec<Choice>,
    pub claimed: BTreeMap<u32, u32>,
}

#[derive(Debug, Default)]
pub struct Choice {
    pub id: u32,
    pub suppressed: bool,
    pub products: Vec<Product>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Product {
    pub id: u32,
    pub name: String,
    pub subtitle: Option<String>,
    pub texture_name: Option<String>,
    #[serde(rename = "modelDisplayID")]
    pub model_display_id: Option<u32>,
    #[serde(rename = "modelSceneID")]
    pub model_scene_id: Option<u32>,
    pub already_has: bool,
    pub disabled: bool,
}

fn choices(s: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = sim(s)?
        .gameplay
        .product_choices
        .choices
        .iter()
        .filter(|c| !c.suppressed)
        .map(|c| c.id)
        .collect();
    json_to_lua_value(s, ids.into()).into_stack(s)
}
fn products(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let state = sim(s)?;
    let products = state
        .gameplay
        .product_choices
        .choices
        .iter()
        .find(|c| c.id == id && !c.suppressed)
        .map(|c| c.products.as_slice())
        .unwrap_or_default();
    let rows = serde_json::json!(products);
    drop(state);
    json_to_lua_value(s, rows).into_stack(s)
}
fn select(s: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(s, 1)?;
    let product = u32::from_stack(s, 2)?;
    let mut state = sim_mut(s)?;
    let entitlements = &mut state.gameplay.product_choices;
    let index = entitlements.choices.iter().position(|c| {
        c.id == id && !c.suppressed && c.products.iter().any(|p| p.id == product && !p.disabled)
    });
    if let Some(i) = index {
        entitlements.choices.remove(i);
        entitlements.claimed.insert(id, product);
    }
    drop(state);
    if index.is_some() {
        event(s, "PRODUCT_CHOICE_UPDATE", &[])?;
    }
    index.is_some().into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if sim(s)?.profile.source_family.is_classic_family() {
        super::register_namespace(
            s,
            "C_ProductChoice",
            &[
                ("GetChoices", choices),
                ("GetNumSuppressed", |s| {
                    let count = sim(s)?
                        .gameplay
                        .product_choices
                        .choices
                        .iter()
                        .filter(|c| c.suppressed)
                        .count();
                    (count as u32).into_stack(s)
                }),
                ("GetProducts", products),
                ("MakeSelection", select),
            ],
        )?;
    }
    Ok(())
}
