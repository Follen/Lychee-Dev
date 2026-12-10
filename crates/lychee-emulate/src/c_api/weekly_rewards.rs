// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_weekly_rewards, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::runtime_error;
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use serde::Deserialize;
use std::collections::BTreeMap;
const LOSSELESS_NUMBER_MAX: u64 = 9_007_199_254_740_991;
use super::set_table_array;
#[derive(Default, Debug)]
pub struct WeeklyRewards {
    pub has_rewards: bool,
    pub can_claim: bool,
    pub activities: Vec<GreatVaultActivity>,
    pub season: VaultSeason,
    pub progress: BTreeMap<i32, Vec<ActivityTierProgress>>,
    pub links: BTreeMap<u64, String>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultSeason {
    current_period: Option<u32>,
    reward_period: Option<u32>,
    vault_access: bool,
    claimable_reward_ids: Vec<u32>,
    #[serde(skip)]
    pub last_claim_request: Option<u32>,
    #[serde(skip)]
    interacting: bool,
    retirement: Retirement,
    dungeon_runs: DungeonRuns,
    tiers: Vec<Tier>,
    encounters: Vec<ActivityEncounters>,
    examples: Vec<ExampleLinks>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Retirement {
    #[default]
    None,
    Warning,
    FinalWeek,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DungeonRuns {
    heroic: i32,
    mythic: i32,
    mythic_plus: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Tier {
    id: u32,
    difficulty_id: u32,
    levels: Vec<RewardLevel>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RewardLevel {
    level: u32,
    item_level: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActivityEncounters {
    activity_type: u32,
    index: u32,
    encounters: Vec<Encounter>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Encounter {
    encounter_id: u32,
    best_difficulty: u32,
    ui_order: u32,
    instance_id: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExampleLinks {
    id: u32,
    hyperlink: String,
    upgrade_hyperlink: String,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityTierProgress {
    #[serde(rename = "activityTierID")]
    pub activity_tier_id: u32,
    pub difficulty: u32,
    pub num_points: u32,
}

#[derive(Clone, Debug)]
pub struct GreatVaultActivity {
    /// WeeklyRewardChestThresholdType: 1=Activities, 2=RankedPvP, 3=Raid, 6=World.
    pub activity_type: i32,
    /// Supplied WeeklyRewardChestThreshold record ID (zero if not supplied).
    pub id: u32,
    /// Supplied WeeklyRewardChestActivityTier record ID (zero if not supplied).
    pub activity_tier_id: u32,
    /// Slot index within the row (1-3).
    pub index: i32,
    /// Number of activities required to unlock this slot.
    pub threshold: i32,
    /// Current progress toward the threshold.
    pub progress: i32,
    /// Key level, boss difficulty, or rating.
    pub level: i32,
    /// Supplied season-specific raid threshold format, if present.
    pub raid_string: Option<String>,
    /// Supplied reward choices associated with this activity.
    pub rewards: Vec<GreatVaultActivityReward>,
}
#[derive(Clone, Debug)]
pub struct GreatVaultActivityReward {
    pub reward_type: i32,
    pub id: i32,
    pub quantity: i32,
    pub item_db_id: Option<u64>,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_WeeklyRewards",
        &[
            ("AreRewardsForCurrentRewardPeriod", current_period),
            ("HasInteraction", has_interaction),
            ("ClaimReward", claim_reward),
            ("OnUIInteract", interact),
            ("CloseInteraction", close),
            ("ShouldShowRetirementMessage", retirement_warning),
            ("ShouldShowFinalRetirementMessage", final_retirement_warning),
            ("GetNumCompletedDungeonRuns", dungeon_runs),
            ("GetDifficultyIDForActivityTier", difficulty),
            ("GetNextActivitiesIncrease", next_increase),
            ("GetActivityEncounterInfo", activity_encounters),
            ("GetExampleRewardItemHyperlinks", example_links),
            ("GetItemHyperlink", item_hyperlink),
            ("GetSortedProgressForActivity", progress),
            ("GetActivities", get_activities),
            (
                "HasAvailableRewards",
                c_weekly_rewards_has_available_rewards,
            ),
            ("CanClaimRewards", c_weekly_rewards_can_claim_rewards),
        ],
    )
}
fn current_period(state: &mut LuaState) -> LuaResult<u32> {
    let value = {
        let sim = borrow_state(state)?;
        let vault = &sim.gameplay.weekly.season;
        vault.current_period.is_some() && vault.reward_period == vault.current_period
    };
    state.push(Val::Bool(value));
    Ok(1)
}

fn has_interaction(state: &mut LuaState) -> LuaResult<u32> {
    let value = borrow_state(state)?.gameplay.weekly.season.interacting;
    state.push(Val::Bool(value));
    Ok(1)
}

fn interact(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.weekly.season.interacting = sim.gameplay.weekly.season.vault_access;
    Ok(0)
}

fn close(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.weekly.season.interacting = false;
    Ok(0)
}

fn retirement_warning(state: &mut LuaState) -> LuaResult<u32> {
    let value = matches!(
        borrow_state(state)?.gameplay.weekly.season.retirement,
        Retirement::Warning
    );
    state.push(Val::Bool(value));
    Ok(1)
}

fn final_retirement_warning(state: &mut LuaState) -> LuaResult<u32> {
    let value = matches!(
        borrow_state(state)?.gameplay.weekly.season.retirement,
        Retirement::FinalWeek
    );
    state.push(Val::Bool(value));
    Ok(1)
}

fn dungeon_runs(state: &mut LuaState) -> LuaResult<u32> {
    let counts = {
        let sim = borrow_state(state)?;
        let row = &sim.gameplay.weekly.season.dungeon_runs;
        [row.heroic, row.mythic, row.mythic_plus]
    };
    for count in counts {
        state.push(Val::Num(f64::from(count)));
    }
    Ok(3)
}

fn difficulty(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let found = borrow_state(state)?
        .gameplay
        .weekly
        .season
        .tiers
        .iter()
        .find(|tier| tier.id == id)
        .map(|row| row.difficulty_id);
    match found {
        Some(id) => {
            state.push(Val::Num(f64::from(id)));
            Ok(1)
        }
        None => Ok(0),
    }
}

fn find_increase(tiers: &[Tier], id: u32, level: u32) -> Option<Option<(u32, RewardLevel)>> {
    let position = tiers.iter().position(|tier| tier.id == id)?;
    let current = tiers[position]
        .levels
        .iter()
        .position(|row| row.level == level)?;
    let current_level = tiers[position].levels[current].item_level;
    let same = tiers[position].levels[current + 1..]
        .iter()
        .map(|row| (id, *row));
    let later = tiers[position + 1..]
        .iter()
        .flat_map(|tier| tier.levels.iter().map(move |row| (tier.id, *row)));
    Some(
        same.chain(later)
            .find(|(_, row)| row.item_level > current_level),
    )
}

fn next_increase(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let level = u32::from_stack(state, 2)?;
    let next = find_increase(
        &borrow_state(state)?.gameplay.weekly.season.tiers,
        id,
        level,
    );
    state.push(Val::Bool(next.is_some()));
    let result = next.flatten().map_or([Val::Nil; 3], |(id, row)| {
        [
            Val::Num(f64::from(id)),
            Val::Num(f64::from(row.level)),
            Val::Num(f64::from(row.item_level)),
        ]
    });
    for value in result {
        state.push(value)
    }
    Ok(4)
}

fn activity_encounters(state: &mut LuaState) -> LuaResult<u32> {
    let kind = u32::from_stack(state, 1)?;
    let index = u32::from_stack(state, 2)?;
    let rows = borrow_state(state)?
        .gameplay
        .weekly
        .season
        .encounters
        .iter()
        .find(|row| row.activity_type == kind && row.index == index)
        .map(|row| row.encounters.clone());
    let Some(rows) = rows else { return Ok(0) };
    let result = create_table(state);
    state.push(result);
    for (index, row) in rows.into_iter().enumerate() {
        let value = encounter_table(state, row);
        set_table_array(state, result, index as i64 + 1, value);
        state.pop();
    }
    Ok(1)
}

fn encounter_table(state: &mut LuaState, row: Encounter) -> Val {
    let result = create_table(state);
    state.push(result);
    for (key, value) in [
        ("encounterID", row.encounter_id),
        ("bestDifficulty", row.best_difficulty),
        ("uiOrder", row.ui_order),
        ("instanceID", row.instance_id),
    ] {
        table_set(state, result, key, Val::Num(f64::from(value)));
    }
    result
}

fn example_links(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let links = borrow_state(state)?
        .gameplay
        .weekly
        .season
        .examples
        .iter()
        .find(|row| row.id == id)
        .map(|row| (row.hyperlink.clone(), row.upgrade_hyperlink.clone()));
    let Some((link, upgrade)) = links else {
        return Ok(0);
    };
    for link in [link, upgrade] {
        let value = create_string(state, &link);
        state.push(value);
    }
    Ok(2)
}

fn claim_reward(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if sim.gameplay.weekly.can_claim
        && sim
            .gameplay
            .weekly
            .season
            .claimable_reward_ids
            .contains(&id)
    {
        sim.gameplay.weekly.season.last_claim_request = Some(id);
    }
    Ok(0)
}
pub(crate) fn get_activities(state: &mut LuaState) -> LuaResult<u32> {
    let filter_type = Option::<f64>::from_stack(state, 1)?.map(|value| value as i32);
    let activities = borrow_state(state)?
        .gameplay
        .weekly
        .activities
        .iter()
        .filter(|activity| filter_type.is_none_or(|expected| activity.activity_type == expected))
        .cloned()
        .collect::<Vec<_>>();
    let array = create_table(state);
    state.push(array);
    for (index, activity) in activities.into_iter().enumerate() {
        let row = activity_table(state, &activity);
        set_table_array(state, array, index as i64 + 1, row);
        state.pop();
    }
    Ok(1)
}

fn activity_table(state: &mut LuaState, activity: &GreatVaultActivity) -> Val {
    let row = create_table(state);
    state.push(row);
    for (key, value) in [
        ("type", f64::from(activity.activity_type)),
        ("index", f64::from(activity.index)),
        ("threshold", f64::from(activity.threshold)),
        ("progress", f64::from(activity.progress)),
        ("level", f64::from(activity.level)),
        ("id", f64::from(activity.id)),
        ("activityTierID", f64::from(activity.activity_tier_id)),
    ] {
        table_set(state, row, key, Val::Num(value));
    }
    if let Some(format) = &activity.raid_string {
        let text = create_string(state, format);
        table_set(state, row, "raidString", text);
    }
    let rewards = activity_rewards(state, &activity.rewards);
    table_set(state, row, "rewards", rewards);
    state.pop();
    row
}

fn activity_rewards(state: &mut LuaState, rewards: &[GreatVaultActivityReward]) -> Val {
    let array = create_table(state);
    state.push(array);
    for (index, reward) in rewards.iter().enumerate() {
        let row = create_table(state);
        state.push(row);
        table_set(state, row, "type", Val::Num(f64::from(reward.reward_type)));
        table_set(state, row, "id", Val::Num(f64::from(reward.id)));
        table_set(state, row, "quantity", Val::Num(f64::from(reward.quantity)));
        if let Some(id) = reward.item_db_id {
            let value = if id <= 9_007_199_254_740_991 {
                Val::Num(id as f64)
            } else {
                create_string(state, &format!("0x{id:016x}"))
            };
            table_set(state, row, "itemDBID", value);
        }
        set_table_array(state, array, index as i64 + 1, row);
        state.pop();
    }
    array
}
fn sort_progress(rows: &[ActivityTierProgress], combine: bool) -> Vec<(u32, u32, u64)> {
    let mut result = if combine {
        let mut groups = BTreeMap::<u32, (u32, u64)>::new();
        for row in rows {
            let group = groups
                .entry(row.difficulty)
                .or_insert((row.activity_tier_id, 0));
            // INFERRED representative tier ID: lowest ID at this difficulty.
            group.0 = group.0.min(row.activity_tier_id);
            group.1 += u64::from(row.num_points);
        }
        groups
            .into_iter()
            .map(|(difficulty, (id, points))| (id, difficulty, points))
            .collect::<Vec<_>>()
    } else {
        rows.iter()
            .map(|r| (r.activity_tier_id, r.difficulty, u64::from(r.num_points)))
            .collect()
    };
    // Cached AddWorldRunsToTooltip requires descending difficulty; ties use ID (INFERRED).
    result.sort_by_key(|(id, difficulty, _)| (std::cmp::Reverse(*difficulty), *id));
    result
}

fn push_progress_rows(state: &mut LuaState, rows: Vec<(u32, u32, u64)>) -> u32 {
    let result = create_table(state);
    state.push(result);
    for (index, (id, difficulty, points)) in rows.into_iter().enumerate() {
        let row = create_table(state);
        state.push(row);
        table_set(state, row, "activityTierID", Val::Num(f64::from(id)));
        table_set(state, row, "difficulty", Val::Num(f64::from(difficulty)));
        table_set(state, row, "numPoints", Val::Num(points as f64));
        set_table_array(state, result, index as i64 + 1, row);
        state.pop();
    }
    1
}

fn progress(state: &mut LuaState) -> LuaResult<u32> {
    let kind = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Num(kind) = kind else {
        return Err(lychee_lua_vm::runtime_error(
            "activity type must be a number",
        ));
    };
    if !kind.is_finite() || kind.fract() != 0.0 || kind < i32::MIN as f64 || kind > i32::MAX as f64
    {
        return Err(lychee_lua_vm::runtime_error(
            "activity type must be an i32 integer",
        ));
    }
    let combine = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?;
    let Val::Bool(combine) = combine else {
        return Err(lychee_lua_vm::runtime_error(
            "combineSharedDifficulty must be a boolean",
        ));
    };
    let rows = {
        let sim = borrow_state(state)?;
        sort_progress(
            sim.gameplay
                .weekly
                .progress
                .get(&(kind as i32))
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            combine,
        )
    };
    Ok(push_progress_rows(state, rows))
}
fn c_weekly_rewards_has_available_rewards(state: &mut LuaState) -> LuaResult<u32> {
    let has_rewards = borrow_state(state)?.gameplay.weekly.has_rewards;
    state.push(Val::Bool(has_rewards));
    Ok(1)
}

fn c_weekly_rewards_can_claim_rewards(state: &mut LuaState) -> LuaResult<u32> {
    let can_claim = borrow_state(state)?.gameplay.weekly.can_claim;
    state.push(Val::Bool(can_claim));
    Ok(1)
}
fn parse_lossless_key(state: &mut LuaState, value: Val, api: &str) -> LuaResult<u64> {
    match value {
        Val::Num(number) => {
            if !number.is_finite() || !(0.0..=LOSSELESS_NUMBER_MAX as f64).contains(&number) {
                return Err(runtime_error(format!(
                    "{api}: number key outside the lossless range"
                )));
            }
            Ok(number.trunc() as u64)
        }
        Val::Str(_) => {
            let text = val_to_string(state, value)
                .ok_or_else(|| runtime_error(format!("{api}: unreadable text key")))?;
            parse_encoded_key(&text)
                .ok_or_else(|| runtime_error(format!("{api}: malformed 0x 16-digit key")))
        }
        _ => Err(runtime_error(format!(
            "{api}: key must be a number or 0x text"
        ))),
    }
}

fn parse_encoded_key(text: &str) -> Option<u64> {
    let digits = text
        .get(..2)
        .filter(|prefix| prefix.eq_ignore_ascii_case("0x"))
        .map(|_| &text[2..])?;
    if digits.len() != 16 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let key = u64::from_str_radix(digits, 16).ok()?;
    (key > LOSSELESS_NUMBER_MAX).then_some(key)
}
fn item_hyperlink(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let key = parse_lossless_key(state, value, "C_WeeklyRewards.GetItemHyperlink")?;
    let link = borrow_state(state)?
        .gameplay
        .weekly
        .links
        .get(&key)
        .cloned();
    if let Some(link) = link {
        let value = create_string(state, &link);
        state.push(value);
        Ok(1)
    } else {
        Ok(0)
    }
}
