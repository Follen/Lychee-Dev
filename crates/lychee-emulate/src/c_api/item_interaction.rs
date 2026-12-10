// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_item_interaction.rs, GPL-3.0-only).
use crate::lua_api::methods::{create_string, create_table, table_set};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ItemInteractionInfo {
    pub texture_kit: String,
    #[serde(rename = "openSoundKitID")]
    pub open_sound_kit_id: i32,
    #[serde(rename = "closeSoundKitID")]
    pub close_sound_kit_id: i32,
    pub title_text: String,
    pub tutorial_text: String,
    pub button_text: String,
    pub interaction_type: i32,
    pub flags: i32,
    pub description: Option<String>,
    pub button_tooltip: Option<String>,
    pub confirmation_description: Option<String>,
    pub slot_tooltip: Option<String>,
    pub cost: Option<f64>,
    pub currency_type_id: Option<i32>,
    pub drop_in_slot_sound_kit_id: Option<i32>,
    pub charge_info: Option<ChargeInfo>,
    pub interaction_spell_id: Option<u32>,
    pub conversion_costs: std::collections::BTreeMap<u32, ConversionCost>,
    #[serde(skip)]
    pub last_performed_item: Option<ItemInteractionRequest>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversionCost {
    #[serde(rename = "currencyID")]
    pub currency_id: u32,
    pub amount: f64,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChargeInfo {
    pub new_charge_amount: f64,
    pub recharge_rate: f64,
    pub time_to_next_charge: f64,
}

#[derive(Clone, Debug)]
pub struct ItemInteractionRequest {
    pub item_id: u32,
    pub identity: u64,
    pub location: ItemLocationData,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemLocationData {
    pub bag_id: Option<i32>,
    pub slot_index: Option<i32>,
    pub equipment_slot_index: Option<i32>,
}

fn get_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(info) = sim(state)?.gameplay.item_interaction.clone() else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = create_table(state);
    state.push(table);
    publish_text(state, table, &info);
    publish_numbers(state, table, &info);
    Ok(1)
}

fn publish_text(state: &mut LuaState, table: Val, info: &ItemInteractionInfo) {
    for (key, value) in [
        ("textureKit", Some(&info.texture_kit)),
        ("titleText", Some(&info.title_text)),
        ("tutorialText", Some(&info.tutorial_text)),
        ("buttonText", Some(&info.button_text)),
        ("description", info.description.as_ref()),
        ("buttonTooltip", info.button_tooltip.as_ref()),
        (
            "confirmationDescription",
            info.confirmation_description.as_ref(),
        ),
        ("slotTooltip", info.slot_tooltip.as_ref()),
    ] {
        if let Some(value) = value {
            let value = create_string(state, value);
            table_set(state, table, key, value);
        }
    }
}

fn publish_numbers(state: &mut LuaState, table: Val, info: &ItemInteractionInfo) {
    for (key, value) in [
        ("openSoundKitID", Some(f64::from(info.open_sound_kit_id))),
        ("closeSoundKitID", Some(f64::from(info.close_sound_kit_id))),
        ("interactionType", Some(f64::from(info.interaction_type))),
        ("flags", Some(f64::from(info.flags))),
        ("cost", info.cost),
        ("currencyTypeId", info.currency_type_id.map(f64::from)),
        (
            "dropInSlotSoundKitId",
            info.drop_in_slot_sound_kit_id.map(f64::from),
        ),
    ] {
        if let Some(value) = value {
            table_set(state, table, key, Val::Num(value));
        }
    }
}

fn interaction_spell(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?
        .gameplay
        .item_interaction
        .as_ref()
        .and_then(|info| info.interaction_spell_id)
        .ok_or_else(|| {
            lychee_lua_vm::runtime_error("item interaction spell observation unavailable")
        })?;
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ItemInteraction",
        &[
            ("GetItemInteractionInfo", get_info),
            ("GetItemInteractionSpellId", interaction_spell),
        ],
    )
}
