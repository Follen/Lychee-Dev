// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/reputation_model.rs, c_api/c_reputation, GPL-3.0-only).
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{
    LuaApiMut, LuaResult, Val, runtime_error,
    table_security::{can_access_secrets, is_secret_value, unwrap_secret},
    vm::state::LuaState,
};
#[derive(Clone, Debug, Default)]
pub struct ReputationFaction {
    pub faction_id: i32,
    pub name: Option<String>,
    pub description: Option<String>,
    pub reaction: i32,
    pub bottom: i32,
    pub top: i32,
    pub standing: i32,
    pub at_war: bool,
    pub can_toggle_at_war: bool,
    pub is_child: bool,
    pub is_header: bool,
    pub is_header_with_rep: bool,
    pub is_collapsed: bool,
    pub has_bonus_rep_gain: bool,
    pub can_set_inactive: bool,
    pub is_account_wide: bool,
    pub is_inactive: bool,
    pub reputation_index: Option<u16>,
}

#[derive(Debug)]
pub struct ReputationModel {
    /// Explicit host inputs. Order and group headers are supplied by the host.
    pub factions: Vec<ReputationFaction>,
    pub paragon: std::collections::BTreeMap<i64, FactionParagonInfo>,
    /// Explicit host input, separately from the visible list.
    pub guild: Option<ReputationFaction>,
    pub selected_faction_id: Option<i32>,
    pub watched_faction_id: Option<i32>,
    pub sort_type: i32,
    pub show_legacy: bool,
}

impl Default for ReputationModel {
    fn default() -> Self {
        Self {
            factions: Vec::new(),
            paragon: Default::default(),
            guild: None,
            selected_faction_id: None,
            watched_faction_id: None,
            sort_type: 0,
            // Preserve the existing simulator preference, not native evidence.
            show_legacy: true,
        }
    }
}

impl ReputationModel {
    // INFERRED: an ordinary supplied header owns following child rows.
    pub(super) fn visible_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let mut collapsed = false;
        self.grouped_indices().into_iter().filter(move |&i| {
            let row = &self.factions[i];
            if row.is_header {
                collapsed = row.is_collapsed;
            }
            row.is_header || !row.is_child || !collapsed
        })
    }

    // INFERRED: an explicitly supplied Inactive heading owns inactive child
    // rows. Keep the supplied active-group order for a later reactivation.
    fn grouped_indices(&self) -> Vec<usize> {
        let Some(header) = self
            .factions
            .iter()
            .position(|row| row.is_header && row.name.as_deref() == Some("Inactive"))
        else {
            return (0..self.factions.len()).collect();
        };
        let end = header
            + 1
            + self.factions[header + 1..]
                .iter()
                .take_while(|row| row.is_child && !row.is_header)
                .count();
        let (mut retained, moved): (Vec<_>, Vec<_>) = (0..self.factions.len()).partition(|&i| {
            let row = &self.factions[i];
            (header..end).contains(&i) || !row.is_child || row.is_header || !row.is_inactive
        });
        let insertion = retained.partition_point(|&i| i < end);
        retained.splice(insertion..insertion, moved);
        retained
    }

    pub(super) fn position(&self, index: i32) -> Option<usize> {
        self.visible_indices().nth(usize::try_from(index).ok()?)
    }

    pub fn faction(&self, id: i32) -> Option<&ReputationFaction> {
        self.factions.iter().find(|row| {
            row.faction_id == id && (!row.is_header || row.is_header_with_rep || id <= 0)
        })
    }
}

fn push_num(state: &mut LuaState, table: Val, key: &'static str, value: i32) {
    table_set_static(state, table, key, Val::Num(f64::from(value)));
}

// VERIFIED field shape: ReputationInfoDocumentation.lua FactionData on
// both pins, and R88f.A.59/A.60/A.73 on Retail 12.1.5.70688.
fn publish_row(state: &mut LuaState, row: ReputationFaction, watched: Option<i32>) -> Val {
    let table = create_table(state);
    state.push(table);
    if let Some(name) = row.name.as_deref() {
        let name = create_string(state, name);
        table_set_static(state, table, "name", name);
    }
    if let Some(description) = row.description.as_deref() {
        let description = create_string(state, description);
        table_set_static(state, table, "description", description);
    }
    push_num(state, table, "factionID", row.faction_id);
    push_num(state, table, "reaction", row.reaction);
    push_num(state, table, "currentReactionThreshold", row.bottom);
    push_num(state, table, "nextReactionThreshold", row.top);
    push_num(state, table, "currentStanding", row.standing);
    publish_flags(state, table, &row, watched);
    state.top -= 1;
    table
}

fn publish_flags(state: &mut LuaState, table: Val, row: &ReputationFaction, watched: Option<i32>) {
    for (key, value) in [
        ("atWarWith", row.at_war),
        ("canToggleAtWar", row.can_toggle_at_war),
        ("isChild", row.is_child),
        ("isHeader", row.is_header),
        ("isHeaderWithRep", row.is_header_with_rep),
        ("isCollapsed", row.is_collapsed),
        (
            "isWatched",
            watched == Some(row.faction_id) && row.faction_id > 0,
        ),
        ("hasBonusRepGain", row.has_bonus_rep_gain),
        ("canSetInactive", row.can_set_inactive),
        ("isAccountWide", row.is_account_wide),
    ] {
        table_set_static(state, table, key, Val::Bool(value));
    }
}

fn push_row(state: &mut LuaState, row: Option<ReputationFaction>) -> LuaResult<u32> {
    let watched = borrow_state(state)?.gameplay.reputation.watched_faction_id;
    let output = row.map_or(Val::Nil, |row| publish_row(state, row, watched));
    state.push(output);
    Ok(1)
}

fn num_factions(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?
        .gameplay
        .reputation
        .visible_indices()
        .count();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn row_by_id(state: &LuaState, id: i32) -> LuaResult<Option<ReputationFaction>> {
    Ok(borrow_state(state)?
        .gameplay
        .reputation
        .faction(id)
        .cloned())
}

fn row_by_index(state: &LuaState, index: Option<i32>) -> LuaResult<Option<ReputationFaction>> {
    let sim = borrow_state(state)?;
    let model = &sim.gameplay.reputation;
    Ok(index
        .and_then(|index| model.position(index))
        .and_then(|i| model.factions.get(i))
        .cloned())
}

fn faction_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_faction_sort_index(
        state,
        "Usage: local factionData = C_Reputation.GetFactionDataByIndex(factionSortIndex)",
    )?;
    let row = if index.is_some() {
        row_by_index(state, index)?
    } else {
        row_by_id(state, 0)?
    };
    push_row(state, row)
}

fn required_id(state: &mut LuaState, usage: &str) -> LuaResult<i32> {
    let num = read_required_number(state, usage)?;
    if num < f64::from(i32::MIN) || num > f64::from(i32::MAX) {
        return Err(runtime_error(format!(
            "outside of expected range {} to {}",
            i32::MIN,
            i32::MAX
        )));
    }
    if !num.is_finite() {
        return Err(runtime_error(usage));
    }
    Ok(num as i32)
}

fn faction_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = required_id(
        state,
        "Usage: local factionData = C_Reputation.GetFactionDataByID(factionID)",
    )?;
    let row = row_by_id(state, id)?;
    push_row(state, row)
}

fn guild(state: &mut LuaState) -> LuaResult<u32> {
    let row = borrow_state(state)?.gameplay.reputation.guild.clone();
    push_row(state, row)
}

fn watched(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.reputation.watched_faction_id;
    let row = match id {
        Some(id) => row_by_id(state, id)?,
        None => None,
    };
    push_row(state, row)
}

fn select_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_faction_sort_index(
        state,
        "Usage: C_Reputation.SetSelectedFaction(factionSortIndex)",
    )?;
    let id = row_by_index(state, index)?.map(|row| row.faction_id);
    borrow_state_mut(state)?
        .gameplay
        .reputation
        .selected_faction_id = id;
    Ok(0)
}

fn selected_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = {
        let sim = borrow_state(state)?;
        let model = &sim.gameplay.reputation;
        model
            .visible_indices()
            .position(|i| model.selected_faction_id == Some(model.factions[i].faction_id))
            .map_or(0, |i| i + 1)
    };
    state.push(Val::Num(index as f64));
    Ok(1)
}

fn assign_watched(state: &mut LuaState, id: Option<i32>) -> LuaResult<u32> {
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let model = &mut sim.gameplay.reputation;
        let watched = id.filter(|&id| id > 0 && model.faction(id).is_some());
        std::mem::replace(&mut model.watched_faction_id, watched) != watched
    };
    // INFERRED R88h236: notify the original manager of an effective watch change.
    notify_faction_change(
        state,
        changed
            && borrow_state(state)
                .is_ok_and(|s| s.profile.source_family == crate::SourceFamily::Forever),
    );
    Ok(0)
}

fn watch_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = required_id(
        state,
        "Usage: C_Reputation.SetWatchedFactionByID(factionID)",
    )?;
    assign_watched(state, Some(id))
}

fn watch_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_faction_sort_index(
        state,
        "Usage: C_Reputation.SetWatchedFactionByIndex(factionSortIndex)",
    )?;
    let id = row_by_index(state, index)?.map(|row| row.faction_id);
    assign_watched(state, id)
}

fn all_headers(state: &mut LuaState, collapsed: bool) -> LuaResult<u32> {
    let mut changed = false;
    for row in &mut borrow_state_mut(state)?.gameplay.reputation.factions {
        if row.is_header && row.is_collapsed != collapsed {
            row.is_collapsed = collapsed;
            changed = true;
        }
    }
    notify_faction_change(state, changed);
    Ok(0)
}

fn change_header(state: &mut LuaState, collapsed: bool, usage: &str) -> LuaResult<u32> {
    let index = read_faction_sort_index(state, usage)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let model = &mut sim.gameplay.reputation;
        if let Some(i) = index.and_then(|i| model.position(i))
            && model.factions[i].is_header
            && model.factions[i].is_collapsed != collapsed
        {
            model.factions[i].is_collapsed = collapsed;
            true
        } else {
            false
        }
    };
    notify_faction_change(state, changed);
    Ok(0)
}

// INFERRED: original Retail and Camelot panels refresh on UPDATE_FACTION.
pub(super) fn notify_faction_change(state: &mut LuaState, changed: bool) {
    if changed
        && let Ok(mut s) = borrow_state_mut(state) {
            s.events.push_simple("UPDATE_FACTION");
        }
}

fn collapse(state: &mut LuaState) -> LuaResult<u32> {
    change_header(
        state,
        true,
        "Usage: C_Reputation.CollapseFactionHeader(factionSortIndex)",
    )
}

fn expand(state: &mut LuaState) -> LuaResult<u32> {
    let usage = "Usage: C_Reputation.ExpandFactionHeader(factionSortIndex)";
    if read_required_number(state, usage)? == 0.0 {
        return all_headers(state, false);
    }
    change_header(state, false, usage)
}

fn collapse_all(state: &mut LuaState) -> LuaResult<u32> {
    all_headers(state, true)
}
fn expand_all(state: &mut LuaState) -> LuaResult<u32> {
    all_headers(state, false)
}

fn sort_type(state: &mut LuaState) -> LuaResult<u32> {
    let sort = borrow_state(state)?.gameplay.reputation.sort_type;
    state.push(Val::Num(f64::from(sort)));
    Ok(1)
}

fn show_legacy(state: &mut LuaState) -> LuaResult<u32> {
    let shown = borrow_state(state)?.gameplay.reputation.show_legacy;
    state.push(Val::Bool(shown));
    Ok(1)
}

// INFERRED: toggle only eligible supplied faction rows and notify observers.
fn toggle_faction_at_war(state: &mut LuaState) -> LuaResult<u32> {
    let index = read_faction_sort_index(
        state,
        "Usage: C_Reputation.ToggleFactionAtWar(factionSortIndex)",
    )?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let model = &mut sim.gameplay.reputation;
        if let Some(i) = index.and_then(|i| model.position(i))
            && model.factions[i].can_toggle_at_war
        {
            model.factions[i].at_war = !model.factions[i].at_war;
            true
        } else {
            false
        }
    };
    notify_faction_change(state, changed);
    Ok(0)
}

// Reward preloading is outside this model.
fn request_reward(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}

const METHODS: &[(&str, lychee_lua_vm::RustFn)] = &[
    ("GetFactionParagonInfo", get_faction_paragon_info),
    ("IsFactionParagon", is_paragon),
    ("GetNumFactions", num_factions),
    ("GetFactionDataByIndex", faction_by_index),
    ("GetFactionDataByID", faction_by_id),
    ("GetGuildFactionData", guild),
    ("GetWatchedFactionData", watched),
    ("GetSelectedFaction", selected_index),
    ("SetSelectedFaction", select_index),
    ("SetWatchedFactionByID", watch_id),
    ("SetWatchedFactionByIndex", watch_index),
    ("CollapseFactionHeader", collapse),
    ("ExpandFactionHeader", expand),
    ("CollapseAllFactionHeaders", collapse_all),
    ("ExpandAllFactionHeaders", expand_all),
    ("GetReputationSortType", sort_type),
    ("AreLegacyReputationsShown", show_legacy),
    ("ToggleFactionAtWar", toggle_faction_at_war),
    ("SetLegacyReputationsShown", set_legacy_reputations_shown),
    ("SetReputationSortType", set_reputation_sort_type),
    ("IsAccountWideReputation", is_account_wide_reputation),
    ("IsFactionActive", is_faction_active),
    ("SetFactionActive", set_faction_active),
    ("RequestFactionParagonPreloadRewardData", request_reward),
];

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_Reputation", METHODS)
}
fn is_paragon(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_required_number(state, "expected faction ID")?;
    let yes = borrow_state(state)?
        .gameplay
        .reputation
        .paragon
        .contains_key(&(id as i64));
    state.push(Val::Bool(yes));
    Ok(1)
}
#[derive(Debug, Clone)]
pub struct FactionParagonInfo {
    pub current_value: i32,
    pub threshold: i32,
    pub reward_quest_id: i32,
    pub has_reward_pending: bool,
    pub too_low_level_for_paragon: bool,
    pub paragon_storage_level: i32,
}
pub(super) fn read_required_number(state: &mut LuaState, usage: &str) -> LuaResult<f64> {
    let value = read_allowed_argument(state, stack_val(state, 1), usage)?;
    if matches!(value, Val::Nil) {
        return Err(runtime_error(usage));
    }

    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => {
            let tonumber = state.get_global_val("tonumber");
            match call_function_state(state, tonumber, &[value])? {
                Val::Num(number) => Some(number),
                _ => None,
            }
        }
        _ => None,
    };
    number.ok_or_else(|| runtime_error(usage))
}

fn read_allowed_argument(state: &LuaState, value: Val, usage: &str) -> LuaResult<Val> {
    if is_secret_value(state, value) && !can_access_secrets(state) {
        return Err(runtime_error(format!(
            "{usage}. Secret values are only allowed during untainted execution for this argument."
        )));
    }
    unwrap_secret(state, value)
}

pub(super) fn read_faction_sort_index(state: &mut LuaState, usage: &str) -> LuaResult<Option<i32>> {
    let index = read_required_number(state, usage)?;
    if index < 0.0 || index > f64::from(u32::MAX) {
        return Err(runtime_error(format!(
            "outside of expected range 0 to {}",
            u32::MAX
        )));
    }
    if !index.is_finite() {
        return Err(runtime_error(usage));
    }

    let internal_index = (index - 1.0).trunc();
    if internal_index < 0.0 || internal_index > f64::from(i32::MAX) {
        return Ok(None);
    }
    Ok(Some(internal_index as i32))
}

fn host_faction_active(state: &LuaState, index: Option<i32>) -> LuaResult<bool> {
    let sim = borrow_state(state)?;
    let model = &sim.gameplay.reputation;
    Ok(index
        .and_then(|index| model.position(index))
        .map(|i| &model.factions[i])
        .is_none_or(|row| !row.reputation_index.is_some_and(|i| i <= 999) || !row.is_inactive))
}

fn set_host_faction_activity(state: &mut LuaState, index: i32, active: bool) -> LuaResult<u32> {
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let model = &mut sim.gameplay.reputation;
        if let Some(i) = model.position(index) {
            let row = &mut model.factions[i];
            if row.faction_id != 0
                && row.can_set_inactive
                && row.reputation_index.is_some_and(|i| i <= 999)
                && row.is_inactive == active
            {
                row.is_inactive = !active;
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    notify_faction_change(state, changed);
    Ok(0)
}

pub(crate) fn get_faction_paragon_info(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Num(faction_id) = stack_val(state, 1) else {
        return Ok(0);
    };
    let Some(info) = borrow_state(state)?
        .gameplay
        .reputation
        .paragon
        .get(&(faction_id as i32 as i64))
        .cloned()
    else {
        return Ok(0);
    };
    state.push(Val::Num(info.current_value as f64));
    state.push(Val::Num(info.threshold as f64));
    state.push(Val::Num(info.reward_quest_id as f64));
    state.push(Val::Bool(info.has_reward_pending));
    state.push(Val::Bool(info.too_low_level_for_paragon));
    if borrow_state(state)?.profile.caps.secret_values_12_0 {
        state.push(Val::Num(info.paragon_storage_level as f64));
        Ok(6)
    } else {
        Ok(5)
    }
}
pub(crate) fn is_account_wide_reputation(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str =
        "Usage: local isAccountWide = C_Reputation.IsAccountWideReputation(factionID)";
    let number = read_required_number(state, USAGE)?;
    if number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        return Err(runtime_error(format!(
            "outside of expected range {} to {}",
            i32::MIN,
            i32::MAX
        )));
    }
    if !number.is_finite() {
        return Err(runtime_error(USAGE));
    }

    let is_account_wide = borrow_state(state)?
        .gameplay
        .reputation
        .faction(number as i32)
        .is_some_and(|row| row.is_account_wide);
    state.push(Val::Bool(is_account_wide));
    Ok(1)
}
pub(crate) fn is_faction_active(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: local isActive = C_Reputation.IsFactionActive(factionSortIndex)";
    let index = read_faction_sort_index(state, USAGE)?;

    let active = host_faction_active(state, index)?;
    state.push(Val::Bool(active));
    Ok(1)
}
pub(crate) fn set_faction_active(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: C_Reputation.SetFactionActive(factionSortIndex, setActive)";
    let index = read_faction_sort_index(state, USAGE)?;
    let active_value = read_allowed_argument(state, stack_val(state, 2), USAGE)?;
    if matches!(active_value, Val::Nil) {
        return Err(runtime_error(USAGE));
    }
    let set_active = !matches!(active_value, Val::Bool(false));
    let Some(index) = index else {
        return Ok(0);
    };

    set_host_faction_activity(state, index, set_active)
}
pub(crate) fn set_legacy_reputations_shown(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: C_Reputation.SetLegacyReputationsShown(showLegacyReputations)";
    let value = read_allowed_argument(state, stack_val(state, 1), USAGE)?;
    if matches!(value, Val::Nil) {
        return Err(runtime_error(USAGE));
    }

    let show_legacy = !matches!(value, Val::Bool(false));
    borrow_state_mut(state)?.gameplay.reputation.show_legacy = show_legacy;
    Ok(0)
}
pub(crate) fn set_reputation_sort_type(state: &mut LuaState) -> LuaResult<u32> {
    const USAGE: &str = "Usage: C_Reputation.SetReputationSortType(sortType)";
    let number = read_required_number(state, USAGE)?;
    if number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        return Err(runtime_error(format!(
            "integer overflow attempting to store {number:.6}"
        )));
    }
    if !number.is_finite() {
        return Err(runtime_error(USAGE));
    }

    let sort_type = number as i32;
    if !matches!(sort_type, 0..=2) {
        return Err(runtime_error(USAGE));
    }

    borrow_state_mut(state)?.gameplay.reputation.sort_type = sort_type;
    Ok(0)
}
