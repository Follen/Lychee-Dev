// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/scenario_info.rs, c_api/c_scenario_info, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{
    LuaApiMut, LuaResult, Val,
    table_security::{unwrap_secret, wrap_host_secret_number, wrap_host_secret_string},
    vm::state::LuaState,
};
use std::collections::HashMap;
#[derive(Debug, Clone, Default)]
pub struct ScenarioState {
    /// Whether the player is currently inside a scenario.
    pub in_scenario: bool,
    pub map_icons: HashMap<i32, Vec<ScenarioMapIcon>>,
    /// Display name of the scenario (e.g. "Assault on Violet Hold").
    pub name: String,
    /// Scenario id as reported by the server.
    pub scenario_id: i32,
    /// Current active step index (1-based).
    pub current_step: i32,
    /// Total number of steps in the scenario.
    pub num_steps: i32,
    /// Scenario type flag (matches `Enum.ScenarioType` values).
    pub scenario_type: i32,
    /// Scenario flags used by the objective tracker.
    pub flags: i32,
    /// Experience reward supplied for the scenario.
    pub xp: i32,
    /// Money reward supplied for the scenario.
    pub money: i32,
    /// UI texture kit name for the scenario tracker background.
    pub texture_kit: String,
    /// Whether this is a tiered entrance scenario. Drives
    /// `C_ScenarioInfo.IsTieredEntranceScenario`.
    pub is_tiered_entrance: bool,
    /// Active challenge spells of a tiered entrance scenario. Drives
    /// `C_ScenarioInfo.GetTieredEntranceActiveSpells`.
    pub tiered_entrance_active_spells: Vec<i32>,
    /// Scenario theme color (r, g, b); None means the scenario has no
    /// display info. Drives `C_ScenarioInfo.GetDisplayInfo`.
    pub display_theme_color: Option<(f64, f64, f64)>,
    /// Ordered list of steps. Indexed by `step_id - 1`.
    pub steps: Vec<ScenarioStep>,
    /// Supplied per-token Enemy Forces credit; absent rows have no result.
    pub unit_criteria: HashMap<String, UnitCriteriaProgress>,
}
#[derive(Debug, Clone, Default)]
pub struct ScenarioStep {
    /// Scenario step id (1-based index used by `GetScenarioStepInfo`).
    pub step_id: i32,
    /// Display title shown in the scenario tracker.
    pub title: String,
    /// Longer description shown in the step panel.
    pub description: String,
    /// Number of objectives/criteria for this step.
    pub num_criteria: i32,
    /// Whether this step has been completed.
    pub completed: bool,
    /// True when this is an optional bonus step.
    pub is_bonus_step: bool,
    /// Quest rewarded upon completing a bonus step, if any.
    /// Drives `C_ScenarioInfo.GetScenarioBonusStepRewardQuestID`.
    pub bonus_reward_quest_id: Option<i32>,
}
#[derive(Debug, Clone, Default)]
pub struct ScenarioMapIcon {
    pub x: f64,
    pub y: f64,
    pub atlas: String,
    pub description: String,
}
#[derive(Debug, Clone)]
pub struct UnitCriteriaProgress {
    pub actual_value: i32,
    pub percent_value: f64,
    pub percent_value_string: String,
    /// Inferred input-boundary classification, not a token-name heuristic.
    /// Replace with modeled identity restriction once native evidence exists.
    pub identity_restricted: bool,
}
struct ScenarioInfoSnapshot {
    in_scenario: bool,
    name: String,
    current_step: i32,
    num_steps: i32,
    flags: i32,
    xp: i32,
    money: i32,
    scenario_type: i32,
    texture_kit: String,
    scenario_id: i32,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Scenario",
        &[
            ("GetInfo", scenario_details),
            ("GetStepInfo", get_step_info),
            ("IsInScenario", is_in_scenario),
        ],
    )?;
    super::register_namespace(
        state,
        "C_ScenarioInfo",
        &[
            ("GetScenarioInfo", get_scenario_info),
            ("GetScenarioStepInfo", get_scenario_step_info),
            (
                "GetScenarioBonusStepRewardQuestID",
                get_scenario_bonus_step_reward_quest_id,
            ),
            ("IsTieredEntranceScenario", is_tiered_entrance_scenario),
            (
                "GetUnitCriteriaProgressValues",
                get_unit_criteria_progress_values,
            ),
            ("GetDisplayInfo", get_display_info),
            (
                "GetTieredEntranceActiveSpells",
                get_tiered_entrance_active_spells,
            ),
            ("GetScenarioIconInfo", get_scenario_icon_info),
        ],
    )
}
fn get_scenario_info(state: &mut LuaState) -> LuaResult<u32> {
    let sim = borrow_state(state)?;
    if !sim.gameplay.scenario.in_scenario {
        return Ok(0);
    }
    let s = sim.gameplay.scenario.clone();
    drop(sim);
    let t = create_table(state);
    let name_val = create_string(state, &s.name);
    table_set_static(state, t, "name", name_val);
    table_set_static(state, t, "currentStage", Val::Num(s.current_step as f64));
    table_set_static(state, t, "numStages", Val::Num(s.num_steps as f64));
    table_set_static(state, t, "scenarioID", Val::Num(s.scenario_id as f64));
    table_set_static(state, t, "type", Val::Num(s.scenario_type as f64));
    let kit_val = create_string(state, &s.texture_kit);
    table_set_static(state, t, "uiTextureKit", kit_val);
    table_set_static(state, t, "isComplete", Val::Bool(false));
    table_set_static(state, t, "flags", Val::Num(0.0));
    table_set_static(state, t, "money", Val::Num(0.0));
    table_set_static(state, t, "xp", Val::Num(0.0));
    let area_val = create_string(state, "");
    table_set_static(state, t, "area", area_val);
    state.push(t);
    Ok(1)
}

fn get_scenario_step_info(state: &mut LuaState) -> LuaResult<u32> {
    let step_id_arg = i32::from_stack(state, 1).ok();
    let sim = borrow_state(state)?;
    if !sim.gameplay.scenario.in_scenario {
        return Ok(0);
    }
    let step_id = step_id_arg.unwrap_or(sim.gameplay.scenario.current_step);
    let step = sim
        .gameplay
        .scenario
        .steps
        .iter()
        .find(|s| s.step_id == step_id)
        .cloned();
    drop(sim);
    let Some(step) = step else {
        return Ok(0);
    };
    let t = create_table(state);
    table_set_static(state, t, "stepID", Val::Num(step.step_id as f64));
    let title_val = create_string(state, &step.title);
    table_set_static(state, t, "title", title_val);
    let desc_val = create_string(state, &step.description);
    table_set_static(state, t, "description", desc_val);
    table_set_static(state, t, "numCriteria", Val::Num(step.num_criteria as f64));
    table_set_static(state, t, "isBonusStep", Val::Bool(step.is_bonus_step));
    table_set_static(state, t, "stepFailed", Val::Bool(false));
    table_set_static(state, t, "shouldShowBonusObjective", Val::Bool(false));
    table_set_static(state, t, "isForCurrentStepOnly", Val::Bool(false));
    if let Some(quest_id) = step.bonus_reward_quest_id {
        table_set_static(state, t, "rewardQuestID", Val::Num(quest_id as f64));
    }
    state.push(t);
    Ok(1)
}

fn get_scenario_bonus_step_reward_quest_id(state: &mut LuaState) -> LuaResult<u32> {
    let step_id = i32::from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let quest_id = sim
        .gameplay
        .scenario
        .steps
        .iter()
        .find(|s| s.step_id == step_id)
        .and_then(|s| s.bonus_reward_quest_id);
    drop(sim);
    match quest_id {
        Some(id) => {
            state.push(Val::Num(id as f64));
            Ok(1)
        }
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
    }
}

fn is_tiered_entrance_scenario(state: &mut LuaState) -> LuaResult<u32> {
    let flag = borrow_state(state)?.gameplay.scenario.is_tiered_entrance;
    state.push(Val::Bool(flag));
    Ok(1)
}
fn get_scenario_icon_info(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let map_id = i32::from_stack(state, 1)?;
    let icons = {
        let sim = borrow_state(state)?;
        let pois = sim.gameplay.scenario.map_icons.get(&map_id);
        if pois.is_none()
            && !matches!(
                sim.data_provider.map_info(map_id as u32),
                DataLookup::Found { .. }
            )
        {
            return Ok(0);
        }
        pois.filter(|_| sim.gameplay.scenario.in_scenario).cloned()
            .unwrap_or_default()
    };
    let result = create_table(state);
    for (index, icon) in icons.into_iter().enumerate() {
        let row = create_scenario_icon_row(state, icon);
        super::set_table_array(state, result, index as i64 + 1, row);
    }
    state.push(result);
    Ok(1)
}

fn create_scenario_icon_row(state: &mut LuaState, icon: ScenarioMapIcon) -> Val {
    let row = create_table(state);
    let atlas = create_string(state, &icon.atlas);
    let description = create_string(state, &icon.description);
    table_set_static(state, row, "x", Val::Num(icon.x));
    table_set_static(state, row, "y", Val::Num(icon.y));
    table_set_static(state, row, "atlas", atlas);
    table_set_static(state, row, "description", description);
    row
}

fn scenario_details(state: &mut LuaState) -> LuaResult<u32> {
    let snapshot = read_scenario_info(state)?;
    push_scenario_info(state, snapshot);
    Ok(13)
}

fn read_scenario_info(state: &LuaState) -> LuaResult<ScenarioInfoSnapshot> {
    let scenario = &borrow_state(state)?.gameplay.scenario;
    Ok(ScenarioInfoSnapshot {
        in_scenario: scenario.in_scenario,
        name: scenario.name.clone(),
        current_step: scenario.current_step,
        num_steps: scenario.num_steps,
        flags: scenario.flags,
        xp: scenario.xp,
        money: scenario.money,
        scenario_type: scenario.scenario_type,
        texture_kit: scenario.texture_kit.clone(),
        scenario_id: scenario.scenario_id,
    })
}

fn push_scenario_info(state: &mut LuaState, snapshot: ScenarioInfoSnapshot) {
    let name = if snapshot.in_scenario {
        create_string(state, &snapshot.name)
    } else {
        Val::Nil
    };
    state.push(name);
    for value in [snapshot.current_step, snapshot.num_steps, snapshot.flags] {
        state.push(Val::Num(f64::from(value)));
    }
    state.push(Val::Nil);
    state.push(Val::Nil);
    state.push(Val::Nil);
    for value in [snapshot.xp, snapshot.money, snapshot.scenario_type] {
        state.push(Val::Num(f64::from(value)));
    }
    state.push(Val::Nil);
    let texture_kit = if snapshot.texture_kit.is_empty() {
        Val::Nil
    } else {
        create_string(state, &snapshot.texture_kit)
    };
    state.push(texture_kit);
    state.push(Val::Num(f64::from(snapshot.scenario_id)));
}

fn is_in_scenario(state: &mut LuaState) -> LuaResult<u32> {
    let in_scenario = borrow_state(state)?.gameplay.scenario.in_scenario;
    state.push(Val::Bool(in_scenario));
    Ok(1)
}

fn get_step_info(state: &mut LuaState) -> LuaResult<u32> {
    let step = {
        let scenario = &borrow_state(state)?.gameplay.scenario;
        scenario
            .in_scenario
            .then(|| {
                scenario
                    .steps
                    .iter()
                    .find(|step| step.step_id == scenario.current_step)
                    .cloned()
            })
            .flatten()
    };
    let Some(step) = step else {
        return push_empty_step_info(state);
    };
    push_scenario_step(state, &step);
    Ok(12)
}

fn push_empty_step_info(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Nil);
    state.push(Val::Nil);
    state.push(Val::Num(0.0));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Num(0.0));
    state.push(Val::Num(0.0));
    state.push(Val::Num(0.0));
    state.push(Val::Nil);
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Nil);
    Ok(12)
}

fn push_scenario_step(state: &mut LuaState, step: &ScenarioStep) {
    let title = create_string(state, &step.title);
    state.push(title);
    let description = create_string(state, &step.description);
    state.push(description);
    state.push(Val::Num(f64::from(step.num_criteria)));
    state.push(Val::Bool(step.completed));
    state.push(Val::Bool(step.is_bonus_step));
    state.push(Val::Num(f64::from(step.bonus_reward_quest_id.unwrap_or(0))));
    state.push(Val::Num(0.0));
    state.push(Val::Num(0.0));
    state.push(Val::Nil);
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Nil);
}

fn get_display_info(state: &mut LuaState) -> LuaResult<u32> {
    let theme_color = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .scenario
            .in_scenario
            .then_some(sim.gameplay.scenario.display_theme_color)
            .flatten()
    };
    let Some((r, g, b)) = theme_color else {
        return Ok(0);
    };
    let constructor = state.get_global_val("CreateColor");
    let theme_color = call_function_state(
        state,
        constructor,
        &[Val::Num(r), Val::Num(g), Val::Num(b), Val::Num(1.)],
    )?;
    state.push(theme_color);
    let info = create_table(state);
    table_set_static(state, info, "themeColor", theme_color);
    state.pop();
    state.push(info);
    Ok(1)
}

fn get_tiered_entrance_active_spells(state: &mut LuaState) -> LuaResult<u32> {
    let spells = {
        let sim = borrow_state(state)?;
        let scenario = &sim.gameplay.scenario;
        (scenario.in_scenario && scenario.is_tiered_entrance)
            .then(|| scenario.tiered_entrance_active_spells.clone())
    };
    let Some(spells) = spells else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = create_table(state);
    for (index, spell_id) in spells.iter().enumerate() {
        super::set_table_array(
            state,
            table,
            index as i64 + 1,
            Val::Num(f64::from(*spell_id)),
        );
    }
    state.push(table);
    Ok(1)
}

fn get_unit_criteria_progress_values(state: &mut LuaState) -> LuaResult<u32> {
    let unit = read_unit_token(state)?;
    let progress = {
        let sim = borrow_state(state)?;
        if !sim.gameplay.scenario.in_scenario {
            return Ok(0);
        }
        sim.gameplay.scenario.unit_criteria.get(&unit).cloned()
    };
    // Inferred no-data policy: preserve absence, not fabricated zero progress.
    let Some(progress) = progress else {
        return Ok(0);
    };
    push_progress_results(state, &progress);
    Ok(3)
}

fn read_unit_token(state: &LuaState) -> LuaResult<String> {
    // Secret Lua input retains the VM's untainted-caller guard.
    let unit = unwrap_secret(state, stack_val(state, 1))?;
    let Val::Str(unit) = unit else {
        return Err(lychee_lua_vm::runtime_error(
            "GetUnitCriteriaProgressValues requires a UnitToken string at argument 1",
        ));
    };
    let string = state
        .gc
        .string_arena
        .get(unit)
        .ok_or_else(|| lychee_lua_vm::runtime_error("UnitToken string has been collected"))?;
    std::str::from_utf8(string.data())
        .map(str::to_owned)
        .map_err(|_| lychee_lua_vm::runtime_error("UnitToken must be a UTF-8 string"))
}

fn push_progress_results(state: &mut LuaState, progress: &UnitCriteriaProgress) {
    for number in [progress.actual_value as f64, progress.percent_value] {
        let value = if progress.identity_restricted {
            wrap_host_secret_number(state, number)
        } else {
            Val::Num(number)
        };
        state.push(value);
    }
    let display = if progress.identity_restricted {
        wrap_host_secret_string(state, &progress.percent_value_string)
    } else {
        create_string(state, &progress.percent_value_string)
    };
    state.push(display);
}
