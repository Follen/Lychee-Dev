// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_legendary_crafting.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::frame::event;
use crate::lua_api::methods::create_table;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuneforgePower {
    #[serde(rename = "runeforgePowerID")]
    pub runeforge_power_id: u32,
    pub state: u32,
    pub name: String,
    #[serde(rename = "descriptionSpellID")]
    pub description_spell_id: u32,
    pub description: String,
    pub source: Option<String>,
    #[serde(rename = "iconFileID")]
    pub icon_file_id: u32,
    pub spec_name: Option<String>,
    pub matches_spec: bool,
    pub matches_covenant: bool,
    #[serde(rename = "covenantID")]
    pub covenant_id: Option<u32>,
    pub slots: Vec<String>,
}

#[derive(Debug, Default)]
pub struct RuneforgeInteraction {
    pub interaction_type: i32,
    pub target_guid: String,
    pub close_callback_installed: bool,
    pub transport_available: bool,
    pub submitted_close_requests: u32,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurrencyCost {
    #[serde(rename = "currencyID")]
    pub currency_id: u32,
    pub amount: u32,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RuneforgeAvailability {
    pub currencies: Vec<u32>,
    pub modifier_items: Vec<u32>,
    pub base_items: Vec<u32>,
    pub legendary_items: Vec<u32>,
    pub max_level_items: Vec<u32>,
    pub base_costs: std::collections::BTreeMap<u32, Vec<CurrencyCost>>,
    pub upgrade_offers: Vec<UpgradeOffer>,
    pub powers: std::collections::BTreeMap<u32, RuneforgePower>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpgradeOffer {
    pub legendary_item_id: u32,
    pub upgrade_item_id: u32,
    pub costs: Vec<CurrencyCost>,
}

const LEGENDARY_CRAFTING_INTERACTION: i32 = 48;

fn close_runeforge_interaction(state: &mut LuaState) -> LuaResult<u32> {
    close_runeforge_target(state)?;
    submit_runeforge_close_request(state)?;
    Ok(0)
}

fn close_runeforge_target(state: &mut LuaState) -> LuaResult<()> {
    let close_callback_installed = {
        let interaction = &sim(state)?.gameplay.runeforge_interaction;
        let is_runeforge_target = interaction.interaction_type == LEGENDARY_CRAFTING_INTERACTION
            && !interaction.target_guid.is_empty();
        if !is_runeforge_target {
            return Ok(());
        }
        interaction.close_callback_installed
    };
    if close_callback_installed {
        event(state, "RUNEFORGE_LEGENDARY_CRAFTING_CLOSED", &[])?;
    }

    let hide_type = sim(state)?.gameplay.runeforge_interaction.interaction_type;
    event(
        state,
        "PLAYER_INTERACTION_MANAGER_FRAME_HIDE",
        &[Val::Num(f64::from(hide_type))],
    )?;
    reset_runeforge_target(&mut sim_mut(state)?.gameplay.runeforge_interaction);
    Ok(())
}

fn reset_runeforge_target(interaction: &mut RuneforgeInteraction) {
    interaction.interaction_type = 0;
    interaction.target_guid.clear();
    interaction.close_callback_installed = false;
}

fn submit_runeforge_close_request(state: &mut LuaState) -> LuaResult<()> {
    let interaction = &mut sim_mut(state)?.gameplay.runeforge_interaction;
    if interaction.transport_available {
        interaction.submitted_close_requests += 1;
    }
    Ok(())
}

fn get_runeforge_powers(state: &mut LuaState) -> LuaResult<u32> {
    for index in 1..=4 {
        Option::<f64>::from_stack(state, index)?;
    }
    let result = create_table(state);
    state.push(result);
    Ok(1)
}

fn push_ids(state: &mut LuaState, ids: Vec<u32>) -> LuaResult<u32> {
    let table = create_table(state);
    for (i, id) in ids.into_iter().enumerate() {
        crate::c_api::set_table_array(state, table, i as i64 + 1, Val::Num(f64::from(id)));
    }
    state.push(table);
    Ok(1)
}

fn currencies(state: &mut LuaState) -> LuaResult<u32> {
    let ids = sim(state)?
        .gameplay
        .runeforge_availability
        .currencies
        .clone();
    push_ids(state, ids)
}

fn modifiers(state: &mut LuaState) -> LuaResult<u32> {
    let ids = sim(state)?
        .gameplay
        .runeforge_availability
        .modifier_items
        .clone();
    push_ids(state, ids)
}

fn is_legendary(state: &mut LuaState) -> LuaResult<u32> {
    item_matches(state, |a| &a.legendary_items)
}

fn is_max_level(state: &mut LuaState) -> LuaResult<u32> {
    item_matches(state, |a| &a.max_level_items)
}

fn is_base_item(state: &mut LuaState) -> LuaResult<u32> {
    item_matches(state, |a| &a.base_items)
}

fn item_matches(
    state: &mut LuaState,
    ids: impl Fn(&RuneforgeAvailability) -> &[u32],
) -> LuaResult<u32> {
    let id = owned_item_id(state, 1)?;
    let matched = {
        let sim = sim(state)?;
        id.is_some_and(|id| ids(&sim.gameplay.runeforge_availability).contains(&id))
    };
    state.push(Val::Bool(matched));
    Ok(1)
}

fn owned_item_id(state: &mut LuaState, index: i32) -> LuaResult<Option<u32>> {
    let location = stack_val(state, index);
    let number =
        |s: &mut LuaState, key| match crate::lua_api::methods::table_get_static(s, location, key) {
            Val::Num(v) if v.fract() == 0.0 && (i32::MIN as f64..=i32::MAX as f64).contains(&v) => {
                Some(v as i32)
            }
            _ => None,
        };
    let bag = number(state, "bagID");
    let slot = number(state, "slotIndex");
    let equipment_slot = number(state, "equipmentSlotIndex");
    let host = sim(state)?;
    if let Some((bag, slot)) = bag.zip(slot) {
        return Ok(usize::try_from(slot)
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| host.bags.get(&bag)?.get(i)?.map(|item| item.0)));
    }
    Ok(equipment_slot.and_then(|i| {
        host.equipment
            .get("player")?
            .get(&u32::try_from(i).ok()?)
            .copied()
    }))
}

fn missing_observation(kind: &str) -> lychee_lua_vm::LuaError {
    lychee_lua_vm::runtime_error(format!("No supplied runeforge {kind}"))
}

fn push_record(state: &mut LuaState, record: impl serde::Serialize) -> LuaResult<u32> {
    let json = serde_json::to_value(record).map_err(|error| {
        lychee_lua_vm::runtime_error(format!("Invalid runeforge record: {error}"))
    })?;
    let value = crate::lua_api::encoding::json_to_lua_value(state, json);
    state.push(value);
    Ok(1)
}

fn base_cost(state: &mut LuaState) -> LuaResult<u32> {
    let id = owned_item_id(state, 1)?.ok_or_else(|| missing_observation("base item"))?;
    let costs = sim(state)?
        .gameplay
        .runeforge_availability
        .base_costs
        .get(&id)
        .cloned()
        .ok_or_else(|| missing_observation("base cost"))?;
    push_record(state, costs)
}

fn lookup_upgrade(state: &mut LuaState) -> LuaResult<Option<Vec<CurrencyCost>>> {
    let legendary = owned_item_id(state, 1)?;
    let upgrade = owned_item_id(state, 2)?;
    let sim = sim(state)?;
    let offer = sim
        .gameplay
        .runeforge_availability
        .upgrade_offers
        .iter()
        .find(|offer| {
            Some(offer.legendary_item_id) == legendary && Some(offer.upgrade_item_id) == upgrade
        });
    Ok(offer.map(|offer| offer.costs.clone()))
}

fn valid_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    let valid = lookup_upgrade(state)?.is_some();
    state.push(Val::Bool(valid));
    Ok(1)
}

fn upgrade_cost(state: &mut LuaState) -> LuaResult<u32> {
    let costs = lookup_upgrade(state)?.ok_or_else(|| missing_observation("upgrade offer"))?;
    push_record(state, costs)
}

fn lookup_power(state: &mut LuaState) -> LuaResult<RuneforgePower> {
    let id = u32::from_stack(state, 1)?;
    sim(state)?
        .gameplay
        .runeforge_availability
        .powers
        .get(&id)
        .cloned()
        .ok_or_else(|| missing_observation("power"))
}

fn power_info(state: &mut LuaState) -> LuaResult<u32> {
    let power = lookup_power(state)?;
    push_record(state, power)
}

fn power_slots(state: &mut LuaState) -> LuaResult<u32> {
    let power = lookup_power(state)?;
    push_record(state, power.slots)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_LegendaryCrafting",
        &[
            ("GetRuneforgeLegendaryCurrencies", currencies),
            ("IsRuneforgeLegendary", is_legendary),
            ("IsRuneforgeLegendaryMaxLevel", is_max_level),
            ("IsValidRuneforgeBaseItem", is_base_item),
            ("GetRuneforgeLegendaryCost", base_cost),
            ("GetRuneforgeLegendaryUpgradeCost", upgrade_cost),
            ("IsUpgradeItemValidForRuneforgeLegendary", valid_upgrade),
            ("CloseRuneforgeInteraction", close_runeforge_interaction),
            (
                "GetRuneforgePowersByClassSpecAndCovenant",
                get_runeforge_powers,
            ),
            ("GetRuneforgeModifiers", modifiers),
            ("GetRuneforgePowerInfo", power_info),
            ("GetRuneforgePowerSlots", power_slots),
        ],
    )
}
