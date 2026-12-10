// Adapted from Osso/wow-ui-sim@41075c91 (c_api/trainer_service.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Debug, Default)]
pub struct TrainerState {
    pub trainer_type: TrainerType,
    pub categorize_ui: bool,
}
#[repr(u8)]
#[derive(Debug, Default, Copy, Clone)]
pub enum TrainerType {
    #[default]
    General,
    TalentsObsolete,
    Tradeskills,
    Pet,
}
fn get_categorize_trainer_ui(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = sim(state)?.gameplay.trainer.categorize_ui;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn get_trainer_type(state: &mut LuaState) -> LuaResult<u32> {
    let trainer_type = sim(state)?.gameplay.trainer.trainer_type as u8 as f64;
    state.push(Val::Num(trainer_type));
    Ok(1)
}

fn set_categorize_trainer_ui(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.trainer.categorize_ui = enabled;
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Trainer",
        &[
            ("GetCategorizeTrainerUI", get_categorize_trainer_ui),
            ("GetTrainerType", get_trainer_type),
            ("SetCategorizeTrainerUI", set_categorize_trainer_ui),
        ],
    )
}
