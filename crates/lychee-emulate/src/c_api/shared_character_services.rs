// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_shared_character_services.rs, GPL-3.0-only).
use super::set_table_array;
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::methods::{create_table, table_set};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Default, Clone)]
pub struct SharedCharacterServicesState {
    pub has_free_promotional_upgrade: bool,
    /// Supplied upgrade inventory keyed by boost type (INFERRED from the original Glue consumer).
    pub upgrade_distributions: std::collections::BTreeMap<i32, u32>,
}

fn get_upgrade_distributions(state: &mut LuaState) -> LuaResult<u32> {
    let distributions = sim(state)?
        .gameplay
        .shared_character_services
        .upgrade_distributions
        .clone();
    let result = create_table(state);
    for (boost_type, amount) in distributions {
        let row = create_table(state);
        table_set(state, row, "amount", Val::Num(f64::from(amount)));
        set_table_array(state, result, i64::from(boost_type), row);
    }
    state.push(result);
    Ok(1)
}

fn has_free_promotional_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    let available = sim(state)?
        .gameplay
        .shared_character_services
        .has_free_promotional_upgrade;
    state.push(Val::Bool(available));
    Ok(1)
}

fn has_seen_free_promotional_upgrade_popup(state: &mut LuaState) -> LuaResult<u32> {
    let seen = read_cvar(state, "seenAsiaCharacterUpgradePopup")?
        .as_deref()
        .is_some_and(crate::cvars::CVarStorage::bool_value);
    state.push(Val::Bool(seen));
    Ok(1)
}

fn set_promotional_popup_seen(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Bool(seen) = stack_val(state, 1) else {
        return Err(lychee_lua_vm::runtime_error("seen must be a boolean"));
    };
    write_cvar(
        state,
        "seenAsiaCharacterUpgradePopup",
        if seen { "1" } else { "0" }.into(),
    )?;
    Ok(0)
}

const UPGRADE_POPUP: &str = "seenCharacterUpgradePopup";
const TRIAL_POPUP: &str = "seenExpansionTrialPopup";

fn read_seen(state: &mut LuaState, key: &str) -> LuaResult<u32> {
    let value = read_cvar(state, key)?
        .and_then(|s| s.parse::<i32>().ok())
        .ok_or_else(|| lychee_lua_vm::runtime_error("invalid popup expansion CVar"))?;
    state.push(Val::Num(f64::from(value)));
    Ok(1)
}

fn write_seen(state: &mut LuaState, key: &str) -> LuaResult<u32> {
    let expansion = i32::from_stack(state, 1)?;
    write_cvar(state, key, expansion.to_string())?;
    Ok(0)
}

fn last_seen_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    read_seen(state, UPGRADE_POPUP)
}

fn last_seen_trial(state: &mut LuaState) -> LuaResult<u32> {
    read_seen(state, TRIAL_POPUP)
}

fn set_seen_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    write_seen(state, UPGRADE_POPUP)
}

fn set_seen_trial(state: &mut LuaState) -> LuaResult<u32> {
    write_seen(state, TRIAL_POPUP)
}
fn read_cvar(state: &LuaState, key: &str) -> LuaResult<Option<String>> {
    let s = sim(state)?;
    Ok(s.cvars.get(&s.world, &*s.data_provider, key))
}
fn write_cvar(state: &LuaState, key: &str, value: String) -> LuaResult<()> {
    let mut host = sim_mut(state)?;
    let crate::SimState { cvars, world, .. } = &mut *host;
    cvars.set(world, key, value);
    Ok(())
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_SharedCharacterServices",
        &[
            ("HasFreePromotionalUpgrade", has_free_promotional_upgrade),
            (
                "HasSeenFreePromotionalUpgradePopup",
                has_seen_free_promotional_upgrade_popup,
            ),
            ("SetPromotionalPopupSeen", set_promotional_popup_seen),
            ("GetUpgradeDistributions", get_upgrade_distributions),
            ("GetLastSeenCharacterUpgradePopup", last_seen_upgrade),
            ("GetLastSeenExpansionTrialPopup", last_seen_trial),
            ("SetCharacterUpgradePopupSeen", set_seen_upgrade),
            ("SetExpansionTrialPopupSeen", set_seen_trial),
        ],
    )
}
