// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/real/configuration_warnings.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::methods::{create_string, create_table, table_set_num};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

#[derive(Clone, Debug, Default)]
pub struct ConfigurationWarning {
    pub warning: u32,
    pub text: String,
    pub seen: bool,
}

fn read_warning_id(value: Val, index: usize) -> LuaResult<u32> {
    match value {
        Val::Num(number)
            if number.is_finite()
                && number.fract() == 0.0
                && (0.0..=u32::MAX as f64).contains(&number) =>
        {
            Ok(number as u32)
        }
        _ => Err(runtime_error(format!(
            "SetConfigurationWarnings: warnings[{index}].warning must be a non-negative integer"
        ))),
    }
}

fn get_warning_seen(state: &mut LuaState) -> LuaResult<u32> {
    let warning = read_warning_id(stack_val(state, 1), 1)?;
    let seen = sim(state)?
        .gameplay
        .configuration_warnings
        .iter()
        .find(|entry| entry.warning == warning)
        .is_some_and(|entry| entry.seen);
    state.push(Val::Bool(seen));
    Ok(1)
}

fn get_warnings(state: &mut LuaState) -> LuaResult<u32> {
    let include_seen = matches!(stack_val(state, 1), Val::Bool(true));
    let warnings: Vec<u32> = sim(state)?
        .gameplay
        .configuration_warnings
        .iter()
        .filter(|warning| include_seen || !warning.seen)
        .map(|warning| warning.warning)
        .collect();
    let output = create_table(state);
    let Val::Table(reference) = output else {
        unreachable!("create_table returns a table")
    };
    state.push(output);
    for (index, warning) in warnings.into_iter().enumerate() {
        table_set_num(
            state,
            reference,
            (index + 1) as f64,
            Val::Num(warning as f64),
        );
    }
    Ok(1)
}

fn set_warning_seen(state: &mut LuaState) -> LuaResult<u32> {
    let warning = read_warning_id(stack_val(state, 1), 1)?;
    if let Some(entry) = sim_mut(state)?
        .gameplay
        .configuration_warnings
        .iter_mut()
        .find(|entry| entry.warning == warning)
    {
        entry.seen = true;
    }
    Ok(0)
}

fn get_warning_string(state: &mut LuaState) -> LuaResult<u32> {
    let warning = read_warning_id(stack_val(state, 1), 1)?;
    let text = sim(state)?
        .gameplay
        .configuration_warnings
        .iter()
        .find(|entry| entry.warning == warning)
        .map(|entry| entry.text.clone());
    let value = match text {
        Some(text) => create_string(state, &text),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ConfigurationWarnings",
        &[
            ("GetConfigurationWarnings", get_warnings),
            ("GetConfigurationWarningString", get_warning_string),
            ("GetConfigurationWarningSeen", get_warning_seen),
            ("SetConfigurationWarningSeen", set_warning_seen),
        ],
    )
}
