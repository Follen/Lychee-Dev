// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/perks_activities, GPL-3.0-only).
use crate::c_api::set_table_array;
use crate::lua_api::methods::{
    borrow_state, borrow_state_mut, create_string, create_table, table_set_static,
};

use crate::bridge::FromStack;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

mod rows;

type Method = (&'static str, fn(&mut LuaState) -> LuaResult<u32>);
const METHODS: &[Method] = &[
    ("AddTrackedPerksActivity", add),
    ("ClearPerksActivitiesPendingCompletion", clear_pending),
    ("GetAllPerksActivityTags", tags),
    ("GetPerksActivitiesInfo", activities),
    ("GetPerksActivitiesPendingCompletion", pending),
    ("GetPerksActivityChatLink", chat_link),
    ("GetPerksActivityInfo", activity),
    ("GetPerksUIThemePrefix", theme),
    ("GetTrackedPerksActivities", tracked),
    ("RemoveTrackedPerksActivity", remove),
];

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_PerksActivities", METHODS)
}

fn mutate_tracking(state: &mut LuaState, added: bool) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let ids = &mut sim.gameplay.perks.tracked_ids;
        match (added, ids.contains(&id)) {
            (true, false) => {
                ids.push(id);
                true
            }
            (false, true) => {
                ids.retain(|&current| current != id);
                true
            }
            _ => false,
        }
    };
    if changed {
        crate::lua_api::frame::event(
            state,
            "PERKS_ACTIVITIES_TRACKED_LIST_CHANGED",
            &[Val::Num(f64::from(id)), Val::Bool(added)],
        )?;
    }
    Ok(0)
}

fn add(state: &mut LuaState) -> LuaResult<u32> {
    mutate_tracking(state, true)
}

fn remove(state: &mut LuaState) -> LuaResult<u32> {
    mutate_tracking(state, false)
}

fn clear_pending(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?
        .gameplay
        .perks
        .pending_completion
        .clear();
    Ok(0)
}

fn activity(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let (row, tracked) = {
        let sim = borrow_state(state)?;
        let model = &sim.gameplay.perks;
        (
            model.activities.iter().find(|row| row.id == id).cloned(),
            model.tracked_ids.contains(&id),
        )
    };
    let value = row.map_or(Val::Nil, |row| rows::activity(state, &row, tracked));
    state.push(value);
    Ok(1)
}

fn activities(state: &mut LuaState) -> LuaResult<u32> {
    write_snapshot(state, |state, model| {
        rooted_table(state, |state, table| {
            number(state, table, "activePerksMonth", model.active_month);
            field_text(state, table, "displayMonthName", &model.month_name);
            set(
                state,
                table,
                "secondsRemaining",
                Val::Num(model.seconds_remaining as f64),
            );
            let items = array(state, &model.activities, |state, row: &PerksActivity| {
                rows::activity(state, row, model.tracked_ids.contains(&row.id))
            });
            set(state, table, "activities", items);
            let thresholds = array(state, &model.thresholds, rows::threshold);
            set(state, table, "thresholds", thresholds);
        })
    })
}

fn chat_link(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let link = borrow_state(state)?
        .gameplay
        .perks
        .activities
        .iter()
        .find(|row| row.id == id)
        .map(|row| row.chat_link.clone())
        .unwrap_or_default();
    let value = create_string(state, &link);
    state.push(value);
    Ok(1)
}

fn theme(state: &mut LuaState) -> LuaResult<u32> {
    let text = borrow_state(state)?.gameplay.perks.theme_prefix.clone();
    let value = create_string(state, &text);
    state.push(value);
    Ok(1)
}

fn tracked(state: &mut LuaState) -> LuaResult<u32> {
    let ids = borrow_state(state)?.gameplay.perks.tracked_ids.clone();
    let value = id_list(state, "trackedIDs", &ids);
    state.push(value);
    Ok(1)
}

fn pending(state: &mut LuaState) -> LuaResult<u32> {
    let ids = borrow_state(state)?
        .gameplay
        .perks
        .pending_completion
        .clone();
    let value = id_list(state, "pendingIDs", &ids);
    state.push(value);
    Ok(1)
}

fn tags(state: &mut LuaState) -> LuaResult<u32> {
    let tags = borrow_state(state)?.gameplay.perks.tags.clone();
    let value = rooted_table(state, |state, table| {
        let tags = array(state, &tags, |state, tag| create_string(state, tag));
        set(state, table, "tagName", tags);
    });
    state.push(value);
    Ok(1)
}

fn write_snapshot(
    state: &mut LuaState,
    build: impl FnOnce(&mut LuaState, &PerksActivities) -> Val,
) -> LuaResult<u32> {
    let model = borrow_state(state)?.gameplay.perks.clone();
    let value = build(state, &model);
    state.push(value);
    Ok(1)
}

fn id_list(state: &mut LuaState, name: &'static str, ids: &[i32]) -> Val {
    rooted_table(state, |state, table| {
        let entries = array(state, ids, |_, id| Val::Num(f64::from(*id)));
        set(state, table, name, entries);
    })
}

fn rooted_table(state: &mut LuaState, fill: impl FnOnce(&mut LuaState, Val)) -> Val {
    let table = create_table(state);
    state.push(table);
    fill(state, table);
    state.top -= 1;
    table
}

fn array<T>(state: &mut LuaState, items: &[T], encode: impl Fn(&mut LuaState, &T) -> Val) -> Val {
    rooted_table(state, |state, table| {
        for (idx, item) in items.iter().enumerate() {
            let value = encode(state, item);
            set_table_array(state, table, idx as i64 + 1, value);
        }
    })
}

fn set(state: &mut LuaState, table: Val, name: &'static str, value: Val) {
    table_set_static(state, table, name, value);
}

fn number(state: &mut LuaState, table: Val, name: &'static str, value: i32) {
    set(state, table, name, Val::Num(f64::from(value)));
}

fn field_text(state: &mut LuaState, table: Val, name: &'static str, value: &str) {
    let text = create_string(state, value);
    set(state, table, name, text);
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerksActivities {
    #[serde(rename = "activePerksMonth")]
    pub active_month: i32,
    #[serde(rename = "displayMonthName")]
    pub month_name: String,
    #[serde(rename = "secondsRemaining")]
    pub seconds_remaining: i64,
    pub activities: Vec<PerksActivity>,
    pub thresholds: Vec<PerksThreshold>,
    pub tags: Vec<String>,
    #[serde(rename = "pendingIDs")]
    pub pending_completion: Vec<i32>,
    #[serde(rename = "themePrefix")]
    pub theme_prefix: String,
    #[serde(rename = "trackedIDs")]
    pub tracked_ids: Vec<i32>,
}

impl Default for PerksActivities {
    fn default() -> Self {
        // INFERRED: retain the existing neutral bootstrap shape, with no live rows.
        Self {
            active_month: 1,
            month_name: String::new(),
            seconds_remaining: 0,
            activities: Vec::new(),
            thresholds: Vec::new(),
            tags: Vec::new(),
            pending_completion: Vec::new(),
            theme_prefix: String::new(),
            tracked_ids: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerksActivity {
    #[serde(rename = "ID")]
    pub id: i32,
    #[serde(rename = "activityName")]
    pub name: String,
    pub description: String,
    #[serde(rename = "thresholdContributionAmount")]
    pub contribution: i32,
    pub completed: bool,
    #[serde(rename = "inProgress")]
    pub in_progress: bool,
    pub supersedes: i32,
    #[serde(rename = "uiPriority")]
    pub ui_priority: i32,
    #[serde(rename = "areAllConditionsMet")]
    pub all_conditions_met: bool,
    pub conditions: Vec<PerksCondition>,
    #[serde(rename = "eventName")]
    pub event_name: Option<String>,
    #[serde(rename = "eventStartTime")]
    pub event_start_time: Option<i64>,
    #[serde(rename = "eventEndTime")]
    pub event_end_time: Option<i64>,
    #[serde(rename = "requirementsList")]
    pub requirements: Vec<PerksRequirement>,
    #[serde(rename = "criteriaList")]
    pub criteria: Vec<PerksCriteria>,
    #[serde(rename = "tagNames")]
    pub tags: Vec<String>,
    #[serde(rename = "chatLink")]
    pub chat_link: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PerksCondition {
    pub is_met: bool,
    pub text: String,
    pub ui_priority: i32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerksRequirement {
    pub completed: bool,
    #[serde(rename = "requirementText")]
    pub text: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerksCriteria {
    #[serde(rename = "criteriaID")]
    pub id: i32,
    #[serde(rename = "requiredValue")]
    pub required_value: i64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerksThreshold {
    #[serde(rename = "thresholdOrderIndex")]
    pub order_index: i32,
    #[serde(rename = "currencyAwardAmount")]
    pub currency_award: i32,
    #[serde(rename = "requiredContributionAmount")]
    pub required_contribution: i32,
    #[serde(rename = "pendingReward")]
    pub pending_reward: bool,
    #[serde(rename = "itemReward")]
    pub item_reward: Option<i32>,
}
