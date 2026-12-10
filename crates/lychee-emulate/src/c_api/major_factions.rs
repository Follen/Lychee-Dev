// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_major_factions, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
pub struct MajorFactions {
    pub rows: BTreeMap<i64, MajorFactionData>,
    pub levels: BTreeMap<i64, Vec<RenownLevelInfo>>,
    pub rewards: BTreeMap<(i64, i32), Vec<RenownRewardInfo>>,
    pub hidden: BTreeSet<i64>,
    pub npc: i64,
}
/// `MajorFactionData` row returned by `C_MajorFactions.GetMajorFactionData`
/// for a single faction. Drives `ReputationStatusBarMixin:Update` when the
/// watched faction is a major faction (Dragonflight Renown style bar).
#[derive(Clone, Debug, Default)]
pub struct MajorFactionData {
    pub description: String,
    pub highlights: Vec<RenownHighlightInfo>,
    pub bounty_set_id: i32,
    pub use_journey_unlock_toast: bool,
    pub renown_track_level_effect_id: Option<i32>,
    pub player_companion_id: Option<i32>,
    pub faction_id: i64,
    pub should_display_as_journey: bool,
    pub should_use_journey_reward_track: bool,
    pub name: String,
    pub expansion_filter: i32,
    pub max_level: i32,
    pub progression: Option<ProgressionCaps>,
    pub renown_level: i32,
    pub renown_reputation_earned: i32,
    pub renown_level_threshold: i32,
    pub ui_priority: i32,
    pub is_unlocked: bool,
    pub unlock_description: Option<String>,
    pub celebration_sound_kit: i32,
    pub renown_fanfare_sound_kit_id: i32,
    pub texture_kit: String,
    /// `DBColorExport.color` (RGB in 0..1 range). The simulator wraps it in
    /// `CreateColor` so `factionFontColor.color:GetRGB()` works in
    /// `JourneysProgressBarMixin:RefreshBar`.
    pub faction_font_color: (f32, f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct RenownHighlightInfo {
    pub title: String,
    pub description: String,
    pub level: i32,
}

/// Host-supplied weekly progression caps and cumulative reputation thresholds.
#[derive(Clone, Debug, Default)]
pub struct ProgressionCaps {
    pub previous_week_max: i32,
    pub current_week_max: i32,
    pub week_number: i32,
    pub total_reputation_by_level: std::collections::BTreeMap<i32, i32>,
}

#[derive(Debug, Clone)]
pub struct RenownRewardInfo {
    pub renown_reward_id: i64,
    pub ui_order: i32,
    pub is_account_unlock: bool,
    pub item_id: Option<i64>,
    pub spell_id: Option<i64>,
    pub mount_id: Option<i64>,
    pub transmog_id: Option<i64>,
    pub transmog_set_id: Option<i64>,
    pub title_mask_id: Option<i64>,
    pub transmog_illusion_source_id: Option<i64>,
    pub icon: Option<i64>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub toast_description: Option<String>,
    /// Cached primary documentation declares `number`, not an enum type.
    pub reward_type: Option<i32>,
    pub is_collected: Option<bool>,
}
#[derive(Debug, Clone)]
pub struct RenownLevelInfo {
    pub faction_id: i64,
    pub level: i32,
    pub locked: bool,
    pub is_milestone: bool,
    pub is_capstone: bool,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_MajorFactions",
        &[
            ("GetMajorFactionData", get_major_faction_data),
            ("GetRenownLevels", get_renown_levels),
            ("GetMajorFactionIDs", get_major_faction_ids),
            ("GetCurrentRenownLevel", get_current_renown_level),
            ("HasMaximumRenown", has_maximum_renown),
            ("GetMajorFactionRenownInfo", get_major_faction_renown_info),
            (
                "ShouldDisplayMajorFactionAsJourney",
                should_display_as_journey,
            ),
            (
                "ShouldUseJourneyRewardTrack",
                should_use_journey_reward_track,
            ),
            ("IsMajorFactionHiddenFromExpansionPage", faction_is_hidden),
            ("GetRenownNPCFactionID", renown_npc_faction_id),
            ("GetMajorFactionProgressionInfo", get_progression),
            ("GetTotalReputationForRenownLevel", total_reputation),
            ("GetRenownRewardsForLevel", get_renown_rewards_for_level),
        ],
    )
}
fn should_display_as_journey(state: &mut LuaState) -> LuaResult<u32> {
    let should_display = read_journey_flags(state)?.is_some_and(|(display, _)| display);
    state.push(Val::Bool(should_display));
    Ok(1)
}

fn should_use_journey_reward_track(state: &mut LuaState) -> LuaResult<u32> {
    let should_use_track =
        read_journey_flags(state)?.is_some_and(|(_, use_reward_track)| use_reward_track);
    state.push(Val::Bool(should_use_track));
    Ok(1)
}

fn read_journey_flags(state: &LuaState) -> LuaResult<Option<(bool, bool)>> {
    let Ok(faction_id) = i64::from_stack(state, 1) else {
        return Ok(None);
    };
    Ok(borrow_state(state)?
        .gameplay
        .renown
        .rows
        .get(&faction_id)
        .map(|data| {
            (
                data.should_display_as_journey,
                data.should_use_journey_reward_track,
            )
        }))
}

fn faction_is_hidden(state: &mut LuaState) -> LuaResult<u32> {
    let id = i64::from_stack(state, 1)?;
    let hidden = borrow_state(state)?.gameplay.renown.hidden.contains(&id);
    state.push(Val::Bool(hidden));
    Ok(1)
}

fn renown_npc_faction_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.renown.npc;
    state.push(number(id));
    Ok(1)
}

fn renown_progress(state: &mut LuaState) -> LuaResult<Option<(i32, i32)>> {
    let Ok(faction_id) = i64::from_stack(state, 1) else {
        return Ok(None);
    };
    Ok(borrow_state(state)?
        .gameplay
        .renown
        .rows
        .get(&faction_id)
        .map(|data| (data.renown_level, data.max_level)))
}

fn get_current_renown_level(state: &mut LuaState) -> LuaResult<u32> {
    let level = renown_progress(state)?.map_or(0, |(level, _)| level);
    state.push(number(i64::from(level)));
    Ok(1)
}

fn has_maximum_renown(state: &mut LuaState) -> LuaResult<u32> {
    let capped = renown_progress(state)?.is_some_and(|(level, max)| level >= max);
    state.push(Val::Bool(capped));
    Ok(1)
}

fn get_major_faction_renown_info(state: &mut LuaState) -> LuaResult<u32> {
    let info = match i64::from_stack(state, 1) {
        Ok(faction_id) => read_major_faction_renown_info(state, faction_id)?,
        Err(_) => None,
    };
    let Some(info) = info else {
        // INFERRED (simulator mapping): unknown IDs match GetMajorFactionData.
        state.push(Val::Nil);
        return Ok(1);
    };
    let value = build_major_faction_renown_info(state, info);
    state.push(value);
    Ok(1)
}

fn read_major_faction_renown_info(
    state: &LuaState,
    faction_id: i64,
) -> LuaResult<Option<(i32, i32, i32)>> {
    Ok(borrow_state(state)?
        .gameplay
        .renown
        .rows
        .get(&faction_id)
        .map(|data| {
            (
                data.renown_level,
                data.renown_reputation_earned,
                data.renown_level_threshold,
            )
        }))
}

fn build_major_faction_renown_info(
    state: &mut LuaState,
    (level, earned, threshold): (i32, i32, i32),
) -> Val {
    create_table_with_fields(
        state,
        &[
            ("renownLevel", number(i64::from(level))),
            ("renownReputationEarned", number(i64::from(earned))),
            ("renownLevelThreshold", number(i64::from(threshold))),
        ],
    )
}

fn get_major_faction_data(state: &mut LuaState) -> LuaResult<u32> {
    let Ok(faction_id) = i64::from_stack(state, 1) else {
        return Ok(0);
    };
    let Some(data) = borrow_state(state)?
        .gameplay
        .renown
        .rows
        .get(&faction_id)
        .cloned()
    else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = build_major_faction_data_table(state, &data);
    state.push(table);
    Ok(1)
}

fn get_major_faction_ids(state: &mut LuaState) -> LuaResult<u32> {
    let expansion = i32::from_stack(state, 1).ok();
    let mut ids: Vec<i64> = {
        let s = borrow_state(state)?;
        s.gameplay
            .renown
            .rows
            .values()
            .filter(|d| match expansion {
                Some(exp) => d.expansion_filter == exp,
                None => true,
            })
            .map(|d| d.faction_id)
            .collect()
    };
    ids.sort_unstable();
    let sequence = create_table(state);
    let Val::Table(sequence_ref) = sequence else {
        unreachable!("create_table must return a table");
    };
    for (index, id) in ids.iter().enumerate() {
        table_set_num(
            state,
            sequence_ref,
            (index + 1) as f64,
            Val::Num(*id as f64),
        );
    }
    state.push(sequence);
    Ok(1)
}

fn get_renown_levels(state: &mut LuaState) -> LuaResult<u32> {
    let Ok(faction_id) = i64::from_stack(state, 1) else {
        return Ok(0);
    };
    let levels = borrow_state(state)?
        .gameplay
        .renown
        .levels
        .get(&faction_id)
        .cloned()
        .unwrap_or_default();
    let sequence = create_table(state);
    let Val::Table(sequence_ref) = sequence else {
        unreachable!("create_table must return a table");
    };
    for (index, level) in levels.iter().enumerate() {
        let entry = build_renown_level_entry(state, level);
        table_set_num(state, sequence_ref, (index + 1) as f64, entry);
    }
    state.push(sequence);
    Ok(1)
}

fn build_major_faction_data_table(state: &mut LuaState, data: &MajorFactionData) -> Val {
    let saved_top = state.top;
    let table = create_table(state);
    state.push(table);
    set_major_faction_numbers(state, table, data);
    set_major_faction_descriptive_fields(state, table, data);
    publish_extract_fields(state, table, data);
    state.top = saved_top;
    table
}

fn set_major_faction_descriptive_fields(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    let name = create_string(state, &data.name);
    let texture_kit = create_string(state, &data.texture_kit);
    let unlock_description = optional_string_val(state, data.unlock_description.as_ref());
    table_set_static(state, table, "name", name);
    table_set_static(state, table, "isUnlocked", Val::Bool(data.is_unlocked));
    table_set_static(state, table, "unlockDescription", unlock_description);
    table_set_static(state, table, "textureKit", texture_kit);
    let faction_font_color = create_faction_font_color(state, data);
    table_set_static(state, table, "factionFontColor", faction_font_color);
}

fn set_major_faction_numbers(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    set_major_faction_identity_numbers(state, table, data);
    set_major_faction_progress_numbers(state, table, data);
    set_major_faction_sound_numbers(state, table, data);
}

fn set_major_faction_identity_numbers(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    table_set_static(state, table, "factionID", number(data.faction_id));
    table_set_static(
        state,
        table,
        "expansionFilter",
        number(data.expansion_filter as i64),
    );
    table_set_static(
        state,
        table,
        "expansionID",
        number(data.expansion_filter as i64),
    );
    table_set_static(state, table, "maxLevel", number(data.max_level as i64));
    table_set_static(state, table, "uiPriority", number(data.ui_priority as i64));
}

fn set_major_faction_progress_numbers(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    table_set_static(
        state,
        table,
        "renownLevel",
        number(data.renown_level as i64),
    );
    table_set_static(
        state,
        table,
        "renownReputationEarned",
        number(data.renown_reputation_earned as i64),
    );
    table_set_static(
        state,
        table,
        "renownLevelThreshold",
        number(data.renown_level_threshold as i64),
    );
}

fn set_major_faction_sound_numbers(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    table_set_static(
        state,
        table,
        "celebrationSoundKit",
        number(data.celebration_sound_kit as i64),
    );
    table_set_static(
        state,
        table,
        "renownFanfareSoundKitID",
        number(data.renown_fanfare_sound_kit_id as i64),
    );
}

fn number(value: i64) -> Val {
    Val::Num(value as f64)
}

fn create_faction_font_color(state: &mut LuaState, data: &MajorFactionData) -> Val {
    let (r, g, b) = data.faction_font_color;
    let color = create_color_mixin(state, r as f64, g as f64, b as f64);
    create_table_with_fields(state, &[("color", color)])
}

fn create_color_mixin(state: &mut LuaState, r: f64, g: f64, b: f64) -> Val {
    let create_color_key = state.gc.intern_string(b"CreateColor");
    let create_color = state
        .gc
        .tables
        .get(state.global)
        .map(|globals| globals.get_str(create_color_key, &state.gc.string_arena))
        .unwrap_or(Val::Nil);
    match call_function_state(
        state,
        create_color,
        &[Val::Num(r), Val::Num(g), Val::Num(b), Val::Num(1.0)],
    ) {
        Ok(color) => color,
        Err(_) => create_table_with_fields(
            state,
            &[
                ("r", Val::Num(r)),
                ("g", Val::Num(g)),
                ("b", Val::Num(b)),
                ("a", Val::Num(1.0)),
            ],
        ),
    }
}

fn optional_string_val(state: &mut LuaState, text: Option<&String>) -> Val {
    match text {
        Some(s) => create_string(state, s),
        None => Val::Nil,
    }
}

fn build_renown_level_entry(state: &mut LuaState, level: &RenownLevelInfo) -> Val {
    create_table_with_fields(
        state,
        &[
            ("factionID", Val::Num(level.faction_id as f64)),
            ("level", Val::Num(level.level as f64)),
            ("locked", Val::Bool(level.locked)),
            ("isMilestone", Val::Bool(level.is_milestone)),
            ("isCapstone", Val::Bool(level.is_capstone)),
        ],
    )
}

fn publish_extract_fields(state: &mut LuaState, table: Val, data: &MajorFactionData) {
    let description = create_string(state, &data.description);
    table_set_static(state, table, "description", description);
    table_set_static(
        state,
        table,
        "bountySetID",
        number(i64::from(data.bounty_set_id)),
    );
    table_set_static(
        state,
        table,
        "useJourneyUnlockToast",
        Val::Bool(data.use_journey_unlock_toast),
    );
    for (key, value) in [
        (
            "renownTrackLevelEffectID",
            data.renown_track_level_effect_id,
        ),
        ("playerCompanionID", data.player_companion_id),
    ] {
        if let Some(value) = value {
            table_set_static(state, table, key, number(i64::from(value)));
        }
    }
    let highlights = create_table(state);
    table_set_static(state, table, "highlights", highlights);
    for (index, highlight) in data.highlights.iter().enumerate() {
        let row = create_table(state);
        crate::c_api::set_table_array(state, highlights, index as i64 + 1, row);
        let title = create_string(state, &highlight.title);
        table_set_static(state, row, "title", title);
        let description = create_string(state, &highlight.description);
        table_set_static(state, row, "description", description);
        table_set_static(state, row, "level", number(i64::from(highlight.level)));
    }
}
pub(super) fn get_renown_rewards_for_level(state: &mut LuaState) -> LuaResult<u32> {
    let faction_id = read_selector(state, 1)?;
    let level = read_selector(state, 2)?;
    let key = (faction_id as i64, level as i32);
    // Stored selectors are integers; fractional numbers must not select a nearby pair.
    let rewards = if faction_id == key.0 as f64 && level == key.1 as f64 {
        borrow_state(state)?
            .gameplay
            .renown
            .rewards
            .get(&key)
            .cloned()
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let sequence = create_table(state);
    let Val::Table(sequence_ref) = sequence else {
        unreachable!("create_table must return a table");
    };
    for (index, reward) in rewards.iter().enumerate() {
        let row = build_reward_table(state, reward);
        table_set_num(state, sequence_ref, (index + 1) as f64, row);
    }
    state.push(sequence);
    Ok(1)
}

fn read_selector(state: &LuaState, index: i32) -> LuaResult<f64> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, index))?;
    let Val::Num(number) = value else {
        return Err(lychee_lua_vm::runtime_error(format!(
            "GetRenownRewardsForLevel argument #{index} must be a number"
        )));
    };
    Ok(number)
}

fn build_reward_table(state: &mut LuaState, reward: &RenownRewardInfo) -> Val {
    let row = create_table_with_fields(
        state,
        &[
            ("renownRewardID", Val::Num(reward.renown_reward_id as f64)),
            ("uiOrder", Val::Num(reward.ui_order as f64)),
            ("isAccountUnlock", Val::Bool(reward.is_account_unlock)),
        ],
    );
    set_reward_numbers(state, row, reward);
    set_reward_strings(state, row, reward);
    if borrow_state(state).is_ok_and(|s| s.profile.caps.secret_values_12_0)
        && let Some(collected) = reward.is_collected
    {
        table_set_static(state, row, "isCollected", Val::Bool(collected));
    }
    row
}

fn set_reward_numbers(state: &mut LuaState, row: Val, reward: &RenownRewardInfo) {
    for (name, value) in [
        ("itemID", reward.item_id),
        ("spellID", reward.spell_id),
        ("mountID", reward.mount_id),
        ("transmogID", reward.transmog_id),
        ("transmogSetID", reward.transmog_set_id),
        ("titleMaskID", reward.title_mask_id),
        (
            "transmogIllusionSourceID",
            reward.transmog_illusion_source_id,
        ),
        ("icon", reward.icon),
        ("rewardType", reward.reward_type.map(i64::from)),
    ] {
        if let Some(value) = value {
            table_set_static(state, row, name, Val::Num(value as f64));
        }
    }
}

fn set_reward_strings(state: &mut LuaState, row: Val, reward: &RenownRewardInfo) {
    for (name, value) in [
        ("name", reward.name.as_deref()),
        ("description", reward.description.as_deref()),
        ("toastDescription", reward.toast_description.as_deref()),
    ] {
        if let Some(value) = value {
            let text = create_string(state, value);
            table_set_static(state, row, name, text);
        }
    }
}
fn get_progression(state: &mut LuaState) -> LuaResult<u32> {
    let id = i64::from_stack(state, 1)?;
    let row = borrow_state(state)?.gameplay.renown.rows.get(&id).cloned();
    let value = row
        .as_ref()
        .map_or(Val::Nil, |row| build_progression(state, row));
    state.push(value);
    Ok(1)
}

fn build_progression(state: &mut LuaState, row: &MajorFactionData) -> Val {
    let Some(caps) = &row.progression else {
        return Val::Nil;
    };
    let num = |n| Val::Num(f64::from(n));
    create_table_with_fields(
        state,
        &[
            ("renownLevel", num(row.renown_level)),
            ("renownReputationEarned", num(row.renown_reputation_earned)),
            ("renownLevelThreshold", num(row.renown_level_threshold)),
            ("maxLevel", num(row.max_level)),
            (
                "previousWeekProgressiveMaxLevel",
                num(caps.previous_week_max),
            ),
            ("currentWeekProgressiveMaxLevel", num(caps.current_week_max)),
            ("weekNumber", num(caps.week_number)),
        ],
    )
}

fn total_reputation(state: &mut LuaState) -> LuaResult<u32> {
    let id = i64::from_stack(state, 1)?;
    let level = i32::from_stack(state, 2)?;
    let total = borrow_state(state)?
        .gameplay
        .renown
        .rows
        .get(&id)
        .and_then(|row| row.progression.as_ref())
        .and_then(|caps| caps.total_reputation_by_level.get(&level))
        .copied()
        .unwrap_or(0);
    state.push(Val::Num(f64::from(total)));
    Ok(1)
}
