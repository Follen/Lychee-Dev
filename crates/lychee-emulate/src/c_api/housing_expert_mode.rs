// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/layout.rs, GPL-3.0-only).
use crate::lua_api::frame::event;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrecisionState {
    pub active: Option<i32>,
    pub restrictions: BTreeMap<i32, i32>,
}

const NO_RESTRICTION: i32 = 0;

const LAST_SUBMODE: i32 = 2;

fn valid_submode(value: i32) -> bool {
    (0..=LAST_SUBMODE).contains(&value)
}

fn read_submode(state: &mut LuaState) -> LuaResult<i32> {
    let args = authenticate_arguments(state)?;
    args.first()
        .copied()
        .and_then(integer_selector)
        .filter(|&mode| valid_submode(mode))
        .ok_or_else(|| runtime_error("invalid HousingPrecisionSubmode"))
}

fn precision_submode(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.housing.precision.active;
    state.push(active.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn precision_restriction(state: &mut LuaState) -> LuaResult<u32> {
    let submode = read_submode(state)?;
    let value = sim(state)?.gameplay.housing.precision.restriction(submode);
    state.push(Val::Num(f64::from(value)));
    Ok(1)
}

fn set_precision_submode(state: &mut LuaState) -> LuaResult<u32> {
    let submode = read_submode(state)?;
    let changed = {
        let mut sim = sim_mut(state)?;
        let precision = &mut sim.gameplay.housing.precision;
        if precision.restriction(submode) != NO_RESTRICTION {
            return Ok(0);
        }
        precision.active.replace(submode) != Some(submode)
    };
    if changed {
        event(
            state,
            "HOUSING_DECOR_PRECISION_SUBMODE_CHANGED",
            &[Val::Num(f64::from(submode))],
        )?;
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HousingExpertMode",
        &[
            ("GetPrecisionSubmode", precision_submode),
            ("GetPrecisionSubmodeRestriction", precision_restriction),
            ("SetPrecisionSubmode", set_precision_submode),
        ],
    )
}

pub(crate) fn authenticate_arguments(state: &LuaState) -> LuaResult<Vec<Val>> {
    state.stack[state.base..state.top]
        .iter()
        .map(|value| lychee_lua_vm::table_security::unwrap_secret(state, *value))
        .collect()
}
pub(crate) fn integer_selector(value: Val) -> Option<i32> {
    let Val::Num(number) = value else {
        return None;
    };
    let integer = number as i32;
    (f64::from(integer) == number).then_some(integer)
}
impl PrecisionState {
    fn restriction(&self, submode: i32) -> i32 {
        self.restrictions
            .get(&submode)
            .copied()
            .unwrap_or(NO_RESTRICTION)
    }
}
