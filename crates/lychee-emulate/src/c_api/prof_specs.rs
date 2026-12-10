// Adapted from Osso/wow-ui-sim@41075c91 (c_api/profession_spec_inputs.rs and c_prof_specs_*, GPL-3.0-only).
use crate::lua_api::methods::{create_string, create_table, table_set_num, table_set_static};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
use std::collections::{HashMap, HashSet};
#[derive(Debug, Default, Clone)]
pub struct ProfessionSpecInputs {
    /// INFERRED (R88ez, native evidence pending): supplied specialization data by skill line.
    pub skill_lines: Vec<ProfessionSpecSkillLine>,
    /// INFERRED (R88ez, native evidence pending): supplied tab data by trait-tree ID.
    pub tab_infos: HashMap<u32, ProfessionSpecTabInfo>,
    /// `Enum.ProfessionsSpecTabState` per tab (TraitTree ID).
    pub tab_states: HashMap<u32, i32>,
    /// INFERRED (simulator mapping): ProfTraitPathNode path IDs to group IDs.
    pub path_group_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): groups to ordered TraitNode IDs.
    pub group_node_ids: HashMap<i32, Vec<i32>>,
    /// INFERRED (simulator mapping): supplied runtime trait configurations.
    pub trait_config_ids: HashSet<i32>,
    /// INFERRED (simulator mapping): path type-9 entries to their required rank.
    pub path_required_ranks: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): current and effective maximum ranks by path and config.
    pub path_ranks_by_config: HashMap<(i32, i32), ProfessionPathRanks>,
    /// INFERRED (simulator mapping): path type-7 spend entries.
    pub path_spend_entry_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): path type-9 unlock entries.
    pub path_unlock_entry_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): first qualifying type-1 spend currency by path.
    pub path_spend_currency_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): path right groups used to enumerate perks.
    pub path_perk_group_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): perk-node IDs to ProfTraitPerkNode flags.
    pub perk_flags_by_node: HashMap<i32, u32>,
    /// INFERRED (simulator mapping): perk-node IDs to required ranks.
    pub perk_unlock_ranks: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): first type-8 entry ID by perk-node ID.
    pub perk_entry_ids: HashMap<i32, i32>,
    /// INFERRED (simulator mapping): matching rank entries by perk-node and config.
    pub perk_rank_entries_by_config: HashMap<(i32, i32), Vec<ProfessionPerkRankEntry>>,
    /// INFERRED (simulator mapping): stored rank by perk-node and config.
    pub stored_perk_ranks_by_config: HashMap<(i32, i32), i32>,
}

/// INFERRED (R88ez, native evidence pending): one supplied profession specialization record.
#[derive(Debug, Default, Clone)]
pub struct ProfessionSpecSkillLine {
    pub skill_line_id: u32,
    pub config_id: i32,
    pub spec_tab_ids: Vec<u32>,
    pub currency_info: ProfessionSpecializationCurrencyInfo,
    pub spec_tab_info: Option<ProfessionSpecializationTabInfo>,
}

/// INFERRED (R88ez, native evidence pending): supplied currency query fields.
#[derive(Debug, Default, Clone)]
pub struct ProfessionSpecializationCurrencyInfo {
    pub num_available: i32,
    pub currency_name: String,
}

/// INFERRED (R88ez, native evidence pending): supplied specialization-tab status.
#[derive(Debug, Clone)]
pub struct ProfessionSpecializationTabInfo {
    pub enabled: bool,
    pub error_reason: String,
}

/// INFERRED (R88ez, native evidence pending): supplied profession tab fields.
#[derive(Debug, Default, Clone)]
pub struct ProfessionSpecTabInfo {
    pub root_node_id: i32,
    pub name: String,
    pub description: String,
    pub root_icon_id: i32,
    pub highlights: Vec<String>,
}

impl ProfessionSpecInputs {
    /// INFERRED (R88ez, native evidence pending): prefer the current profession,
    /// then the first supplied record.
    pub(crate) fn default_skill_line(&self, current_skill_line: Option<u32>) -> Option<u32> {
        current_skill_line
            .filter(|skill_line| self.skill_line(*skill_line).is_some())
            .or_else(|| self.skill_lines.first().map(|record| record.skill_line_id))
    }

    pub(crate) fn skill_line(&self, skill_line_id: u32) -> Option<&ProfessionSpecSkillLine> {
        self.skill_lines
            .iter()
            .find(|record| record.skill_line_id == skill_line_id)
    }
    /// INFERRED (simulator mapping): return perk nodes in the supplied path group order.
    pub(crate) fn perks_for_path(&self, path_id: i32) -> Vec<(i32, bool)> {
        let Some(group_id) = self.path_perk_group_ids.get(&path_id) else {
            return Vec::new();
        };
        let Some(node_ids) = self.group_node_ids.get(group_id) else {
            return Vec::new();
        };
        node_ids
            .iter()
            .filter_map(|node_id| {
                self.perk_flags_by_node
                    .get(node_id)
                    .map(|flags| (*node_id, flags & PROF_SPEC_PERK_IS_MAJOR_BONUS != 0))
            })
            .collect()
    }

    /// INFERRED (simulator mapping): classify supplied perk ranks for one config.
    pub(crate) fn state_for_perk(&self, perk_id: i32, config_id: i32) -> i32 {
        if !self.trait_config_ids.contains(&config_id) {
            return PROF_SPEC_PERK_UNEARNED;
        }
        let Some(entries) = self.perk_rank_entries_by_config.get(&(perk_id, config_id)) else {
            return PROF_SPEC_PERK_UNEARNED;
        };
        let ranks = entries
            .iter()
            .map(|entry| {
                (i64::from(entry.learned) + i64::from(entry.granted))
                    .min(i64::from(entry.max_ranks))
            })
            .sum::<i64>();
        if ranks <= 0 {
            return PROF_SPEC_PERK_UNEARNED;
        }
        if self
            .stored_perk_ranks_by_config
            .get(&(perk_id, config_id))
            .copied()
            .unwrap_or_default()
            > 0
        {
            PROF_SPEC_PERK_PENDING
        } else {
            PROF_SPEC_PERK_EARNED
        }
    }

    /// INFERRED (simulator mapping): classify supplied path ranks for one config.
    pub(crate) fn state_for_path(&self, path_id: i32, config_id: i32) -> i32 {
        if !self.trait_config_ids.contains(&config_id) {
            return PROF_SPEC_PATH_LOCKED;
        }
        let Some(required) = self.path_required_ranks.get(&path_id) else {
            return PROF_SPEC_PATH_LOCKED;
        };
        let Some(ranks) = self.path_ranks_by_config.get(&(path_id, config_id)) else {
            return PROF_SPEC_PATH_LOCKED;
        };
        if ranks.current < *required {
            PROF_SPEC_PATH_LOCKED
        } else if ranks.current == ranks.effective_max {
            PROF_SPEC_PATH_COMPLETED
        } else {
            PROF_SPEC_PATH_PROGRESSING
        }
    }

    /// INFERRED (simulator mapping): return supplied children for one path ID.
    pub(crate) fn children_for_path(&self, path_id: i32) -> Vec<i32> {
        self.path_group_ids
            .get(&path_id)
            .and_then(|group_id| self.group_node_ids.get(group_id))
            .cloned()
            .unwrap_or_default()
    }
}

/// INFERRED (simulator mapping): rank values supplied for one path and config.
#[derive(Debug, Clone, Copy)]
pub struct ProfessionPathRanks {
    pub current: i32,
    pub effective_max: i32,
}

/// INFERRED (simulator mapping): one runtime perk rank entry and its DB2 cap.
#[derive(Debug, Clone, Copy)]
pub struct ProfessionPerkRankEntry {
    pub learned: i32,
    pub granted: i32,
    pub max_ranks: i32,
}

pub(crate) const PROF_SPEC_PATH_LOCKED: i32 = 0;

pub(crate) const PROF_SPEC_PATH_PROGRESSING: i32 = 1;

pub(crate) const PROF_SPEC_PATH_COMPLETED: i32 = 2;

pub(crate) const PROF_SPEC_PERK_UNEARNED: i32 = 0;

pub(crate) const PROF_SPEC_PERK_PENDING: i32 = 1;

pub(crate) const PROF_SPEC_PERK_EARNED: i32 = 2;

pub(crate) const PROF_SPEC_PERK_IS_MAJOR_BONUS: u32 = 2;

const CONFIG_ID_USAGE: &str =
    "Usage: local configID = C_ProfSpecs.GetConfigIDForSkillLine(skillLineID)";
const CURRENCY_INFO_USAGE: &str =
    "Usage: local info = C_ProfSpecs.GetCurrencyInfoForSkillLine(skillLineID)";
const SPEC_TAB_IDS_USAGE: &str =
    "Usage: local specTabIDs = C_ProfSpecs.GetSpecTabIDsForSkillLine(skillLineID)";
const HAS_SPECIALIZATION_USAGE: &str =
    "Usage: local hasSpecialization = C_ProfSpecs.SkillLineHasSpecialization(skillLineID)";
const TAB_INFO_USAGE: &str = "Usage: local tabInfo = C_ProfSpecs.GetTabInfo(tabTreeID)";

fn read_skill_line_id(state: &LuaState, api: &'static str, usage: &'static str) -> LuaResult<u32> {
    let value = super::specialization::pvp::read_untainted_signed32_argument(state, 1, api, usage)?;
    u32::try_from(value).map_err(|_| runtime_error("skillLineID must be non-negative"))
}

fn default_skill_line(state: &LuaState) -> LuaResult<Option<u32>> {
    let sim = sim(state)?;
    let current_skill_line = sim.gameplay.selected_profession_skill_line;
    Ok(sim
        .gameplay
        .profession_spec_inputs
        .default_skill_line(current_skill_line))
}

fn get_config_id(state: &mut LuaState) -> LuaResult<u32> {
    let skill_line = read_skill_line_id(state, "GetConfigIDForSkillLine", CONFIG_ID_USAGE)?;
    let config_id = sim(state)?
        .gameplay
        .profession_spec_inputs
        .skill_line(skill_line)
        .map(|record| record.config_id)
        .unwrap_or_default();
    state.push(Val::Num(f64::from(config_id)));
    Ok(1)
}

fn get_currency_info(state: &mut LuaState) -> LuaResult<u32> {
    let skill_line = read_skill_line_id(state, "GetCurrencyInfoForSkillLine", CURRENCY_INFO_USAGE)?;
    let currency = sim(state)?
        .gameplay
        .profession_spec_inputs
        .skill_line(skill_line)
        .map(|record| record.currency_info.clone())
        .unwrap_or_default();
    let table = create_table(state);
    table_set_static(
        state,
        table,
        "numAvailable",
        Val::Num(f64::from(currency.num_available)),
    );
    let currency_name = create_string(state, &currency.currency_name);
    table_set_static(state, table, "currencyName", currency_name);
    state.push(table);
    Ok(1)
}

fn get_default_skill_line(state: &mut LuaState) -> LuaResult<u32> {
    state.push(default_skill_line(state)?.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn get_spec_tab_ids(state: &mut LuaState) -> LuaResult<u32> {
    let skill_line = read_skill_line_id(state, "GetSpecTabIDsForSkillLine", SPEC_TAB_IDS_USAGE)?;
    let tab_ids = sim(state)?
        .gameplay
        .profession_spec_inputs
        .skill_line(skill_line)
        .map(|record| record.spec_tab_ids.clone())
        .unwrap_or_default();
    let Val::Table(table) = create_table(state) else {
        unreachable!("create_table returns a table");
    };
    for (index, tab_id) in tab_ids.into_iter().enumerate() {
        crate::lua_api::methods::table_set_num(
            state,
            table,
            (index + 1) as f64,
            Val::Num(f64::from(tab_id)),
        );
    }
    state.push(Val::Table(table));
    Ok(1)
}

fn get_spec_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let info = if let Some(skill_line) = default_skill_line(state)? {
        sim(state)?
            .gameplay
            .profession_spec_inputs
            .skill_line(skill_line)
            .map(|record| {
                record
                    .spec_tab_info
                    .clone()
                    .unwrap_or(ProfessionSpecializationTabInfo {
                        enabled: true,
                        error_reason: String::new(),
                    })
            })
    } else {
        None
    };
    let info = info.unwrap_or(ProfessionSpecializationTabInfo {
        enabled: false,
        error_reason: String::new(),
    });
    let table = create_table(state);
    table_set_static(state, table, "enabled", Val::Bool(info.enabled));
    let error_reason = create_string(state, &info.error_reason);
    table_set_static(state, table, "errorReason", error_reason);
    state.push(table);
    Ok(1)
}

fn get_tab_info(state: &mut LuaState) -> LuaResult<u32> {
    let tab_id = super::specialization::pvp::read_untainted_signed32_argument(
        state,
        1,
        "GetTabInfo",
        TAB_INFO_USAGE,
    )?;
    let tab_info = supplied_tab_info(state, tab_id)?;
    let value = tab_info.map_or(Val::Nil, |info| build_tab_info(state, info));
    state.push(value);
    Ok(1)
}

fn supplied_tab_info(state: &LuaState, tab_id: i32) -> LuaResult<Option<ProfessionSpecTabInfo>> {
    let Ok(tab_id) = u32::try_from(tab_id) else {
        return Ok(None);
    };
    Ok(sim(state)?
        .gameplay
        .profession_spec_inputs
        .tab_infos
        .get(&tab_id)
        .cloned())
}

fn build_tab_info(state: &mut LuaState, tab_info: ProfessionSpecTabInfo) -> Val {
    let table = create_table(state);
    table_set_static(
        state,
        table,
        "rootNodeID",
        Val::Num(f64::from(tab_info.root_node_id)),
    );
    let name = create_string(state, &tab_info.name);
    table_set_static(state, table, "name", name);
    let description = create_string(state, &tab_info.description);
    table_set_static(state, table, "description", description);
    table_set_static(
        state,
        table,
        "rootIconID",
        Val::Num(f64::from(tab_info.root_icon_id)),
    );
    let highlights = build_tab_highlights(state, tab_info.highlights);
    table_set_static(state, table, "highlights", highlights);
    table
}

fn build_tab_highlights(state: &mut LuaState, descriptions: Vec<String>) -> Val {
    let Val::Table(highlights) = create_table(state) else {
        unreachable!("create_table returns a table");
    };
    for (index, description) in descriptions.into_iter().enumerate() {
        let Val::Table(highlight) = create_table(state) else {
            unreachable!("create_table returns a table");
        };
        let description = create_string(state, &description);
        table_set_static(state, Val::Table(highlight), "description", description);
        crate::lua_api::methods::table_set_num(
            state,
            highlights,
            (index + 1) as f64,
            Val::Table(highlight),
        );
    }
    Val::Table(highlights)
}

fn should_show_spec_tab(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(default_skill_line(state)?.is_some()));
    Ok(1)
}

fn skill_line_has_specialization(state: &mut LuaState) -> LuaResult<u32> {
    let skill_line = read_skill_line_id(
        state,
        "SkillLineHasSpecialization",
        HAS_SPECIALIZATION_USAGE,
    )?;
    let has_specialization = sim(state)?
        .gameplay
        .profession_spec_inputs
        .skill_line(skill_line)
        .is_some();
    state.push(Val::Bool(has_specialization));
    Ok(1)
}
const STATE_USAGE: &str = "Usage: local state = C_ProfSpecs.GetStateForPath(pathID, configID)";
const SPEND_ENTRY_USAGE: &str = "Usage: local entryID = C_ProfSpecs.GetSpendEntryForPath(pathID)";
const UNLOCK_ENTRY_USAGE: &str = "Usage: local entryID = C_ProfSpecs.GetUnlockEntryForPath(pathID)";
const SPEND_CURRENCY_USAGE: &str =
    "Usage: local currencyID = C_ProfSpecs.GetSpendCurrencyForPath(pathID)";
const PERKS_USAGE: &str = "Usage: local perkInfos = C_ProfSpecs.GetPerksForPath(pathID)";
const PERK_STATE_USAGE: &str = "Usage: local state = C_ProfSpecs.GetStateForPerk(perkID, configID)";
const PERK_UNLOCK_RANK_USAGE: &str =
    "Usage: local unlockRank = C_ProfSpecs.GetUnlockRankForPerk(perkID)";
const PERK_ENTRY_USAGE: &str = "Usage: local entryID = C_ProfSpecs.GetEntryIDForPerk(perkID)";

fn read_path_id(state: &LuaState, api: &str, usage: &str) -> LuaResult<i32> {
    super::specialization::pvp::read_untainted_signed32_argument(state, 1, api, usage)
}

fn read_state_arguments(state: &LuaState) -> LuaResult<(i32, i32)> {
    let path_id = super::specialization::pvp::read_untainted_signed32_argument(
        state,
        1,
        "GetStateForPath",
        STATE_USAGE,
    )?;
    let config_id = super::specialization::pvp::read_untainted_signed32_argument(
        state,
        2,
        "GetStateForPath",
        STATE_USAGE,
    )?;
    Ok((path_id, config_id))
}

fn get_state_for_path(state: &mut LuaState) -> LuaResult<u32> {
    let (path_id, config_id) = read_state_arguments(state)?;
    let result = sim(state)?
        .gameplay
        .profession_spec_inputs
        .state_for_path(path_id, config_id);
    state.push(Val::Num(f64::from(result)));
    Ok(1)
}

fn get_spend_entry(state: &mut LuaState) -> LuaResult<u32> {
    push_entry_id(state, "GetSpendEntryForPath", SPEND_ENTRY_USAGE, true)
}

fn get_unlock_entry(state: &mut LuaState) -> LuaResult<u32> {
    push_entry_id(state, "GetUnlockEntryForPath", UNLOCK_ENTRY_USAGE, false)
}

fn push_entry_id(state: &mut LuaState, api: &str, usage: &str, spend: bool) -> LuaResult<u32> {
    let path_id = read_path_id(state, api, usage)?;
    let entry_id = {
        let state_ref = sim(state)?;
        let inputs = &state_ref.gameplay.profession_spec_inputs;
        let entries = if spend {
            &inputs.path_spend_entry_ids
        } else {
            &inputs.path_unlock_entry_ids
        };
        entries.get(&path_id).copied().unwrap_or_default()
    };
    state.push(Val::Num(f64::from(entry_id)));
    Ok(1)
}

fn get_spend_currency(state: &mut LuaState) -> LuaResult<u32> {
    let path_id = read_path_id(state, "GetSpendCurrencyForPath", SPEND_CURRENCY_USAGE)?;
    let currency_id = sim(state)?
        .gameplay
        .profession_spec_inputs
        .path_spend_currency_ids
        .get(&path_id)
        .copied();
    state.push(currency_id.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn get_perks_for_path(state: &mut LuaState) -> LuaResult<u32> {
    let path_id = read_path_id(state, "GetPerksForPath", PERKS_USAGE)?;
    let perks = sim(state)?
        .gameplay
        .profession_spec_inputs
        .perks_for_path(path_id);
    let list = create_table(state);
    state.push(list);
    for (index, (perk_id, is_major)) in perks.into_iter().enumerate() {
        let perk = create_table(state);
        table_set_static(state, perk, "perkID", Val::Num(f64::from(perk_id)));
        table_set_static(state, perk, "isMajorPerk", Val::Bool(is_major));
        super::set_table_array(state, list, (index + 1) as i64, perk);
    }
    Ok(1)
}

fn get_state_for_perk(state: &mut LuaState) -> LuaResult<u32> {
    let (perk_id, config_id) = read_perk_state_arguments(state)?;
    let result = sim(state)?
        .gameplay
        .profession_spec_inputs
        .state_for_perk(perk_id, config_id);
    state.push(Val::Num(f64::from(result)));
    Ok(1)
}

fn read_perk_state_arguments(state: &LuaState) -> LuaResult<(i32, i32)> {
    let perk_id = super::specialization::pvp::read_untainted_signed32_argument(
        state,
        1,
        "GetStateForPerk",
        PERK_STATE_USAGE,
    )?;
    let config_id = super::specialization::pvp::read_untainted_signed32_argument(
        state,
        2,
        "GetStateForPerk",
        PERK_STATE_USAGE,
    )?;
    Ok((perk_id, config_id))
}

fn get_unlock_rank_for_perk(state: &mut LuaState) -> LuaResult<u32> {
    let perk_id = read_path_id(state, "GetUnlockRankForPerk", PERK_UNLOCK_RANK_USAGE)?;
    let rank = sim(state)?
        .gameplay
        .profession_spec_inputs
        .perk_unlock_ranks
        .get(&perk_id)
        .copied();
    state.push(rank.map_or(Val::Nil, |value| Val::Num(f64::from(value))));
    Ok(1)
}

fn get_entry_id_for_perk(state: &mut LuaState) -> LuaResult<u32> {
    let perk_id = read_path_id(state, "GetEntryIDForPerk", PERK_ENTRY_USAGE)?;
    let entry_id = sim(state)?
        .gameplay
        .profession_spec_inputs
        .perk_entry_ids
        .get(&perk_id)
        .copied()
        .unwrap_or_default();
    state.push(Val::Num(f64::from(entry_id)));
    Ok(1)
}
const USAGE: &str = "Usage: local tabInfo = C_ProfSpecs.GetStateForTab(tabTreeID, configID)";
/// `Enum.ProfessionsSpecTabState.Locked`, the native state without a tab relation.
const TAB_STATE_LOCKED: i32 = 0;

fn read_id_argument(state: &LuaState, index: i32) -> LuaResult<i32> {
    super::specialization::pvp::read_untainted_signed32_argument(
        state,
        index,
        "GetStateForTab",
        USAGE,
    )
}

/// UNKNOWN (WM87): the simulator has no trait-configuration identity, so the
/// validated configID selects nothing; supplied tab states stand for the
/// player's profession configuration. An unsupplied tree is native Locked.
fn supplied_tab_state(sim: &crate::SimState, tree_id: i32) -> i32 {
    u32::try_from(tree_id)
        .ok()
        .and_then(|tree| sim.gameplay.profession_spec_inputs.tab_states.get(&tree))
        .copied()
        .unwrap_or(TAB_STATE_LOCKED)
}

fn get_state_for_tab(state: &mut LuaState) -> LuaResult<u32> {
    let tree_id = read_id_argument(state, 1)?;
    read_id_argument(state, 2)?;
    let tab_state = supplied_tab_state(&*sim(state)?, tree_id);
    state.push(Val::Num(f64::from(tab_state)));
    Ok(1)
}
fn get_children_for_path(state: &mut LuaState) -> LuaResult<u32> {
    let path_id = read_path_id(state, "GetChildrenForPath", "expected a path ID")?;
    let children = sim(state)?
        .gameplay
        .profession_spec_inputs
        .children_for_path(path_id);
    push_children_table(state, children)
}
fn push_children_table(state: &mut LuaState, children: Vec<i32>) -> LuaResult<u32> {
    let Val::Table(table) = create_table(state) else {
        unreachable!("create_table returns a table");
    };
    for (index, child_id) in children.into_iter().enumerate() {
        table_set_num(
            state,
            table,
            (index + 1) as f64,
            Val::Num(f64::from(child_id)),
        );
    }
    state.push(Val::Table(table));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ProfSpecs",
        &[
            ("GetConfigIDForSkillLine", get_config_id),
            ("GetCurrencyInfoForSkillLine", get_currency_info),
            ("GetSpecTabIDsForSkillLine", get_spec_tab_ids),
            ("SkillLineHasSpecialization", skill_line_has_specialization),
            ("GetDefaultSpecSkillLine", get_default_skill_line),
            ("GetSpecTabInfo", get_spec_tab_info),
            ("GetTabInfo", get_tab_info),
            ("ShouldShowSpecTab", should_show_spec_tab),
            ("GetStateForTab", get_state_for_tab),
            ("GetStateForPath", get_state_for_path),
            ("GetSpendEntryForPath", get_spend_entry),
            ("GetUnlockEntryForPath", get_unlock_entry),
            ("GetSpendCurrencyForPath", get_spend_currency),
            ("GetPerksForPath", get_perks_for_path),
            ("GetStateForPerk", get_state_for_perk),
            ("GetUnlockRankForPerk", get_unlock_rank_for_perk),
            ("GetEntryIDForPerk", get_entry_id_for_perk),
            ("GetChildrenForPath", get_children_for_path),
        ],
    )
}
