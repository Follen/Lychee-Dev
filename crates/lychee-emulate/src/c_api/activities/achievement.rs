// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_achievement_info_relations and real/achievement_ui_access, GPL-3.0-only).
use crate::c_api::source_family;
use crate::{
    SourceFamily,
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default)]
pub struct Achievements {
    pub available: BTreeSet<i32>,
    pub guild_categories: BTreeSet<i32>,
    pub statistic_categories: BTreeSet<i32>,
    pub tracked: Vec<i32>,
    pub categories: BTreeMap<i32, (String, i32, u32)>,
    pub ui_disabled: bool,
    pub earned: BTreeSet<i32>,
    pub guild: BTreeSet<i32>,
    pub superceding: BTreeMap<i32, Vec<i32>>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    s.register_function("GetAchievementInfo", |s| {
        let id = i32::from_stack(s, 1)?;
        let (known, completed, is_guild) = {
            let h = sim(s)?;
            let a = &h.gameplay.achievements;
            let completed = a.earned.contains(&id);
            let known = completed || a.available.contains(&id);
            (known, completed, a.guild.contains(&id))
        };
        if !known {
            return Ok(0);
        }
        lua_values!(
            s,
            id,
            format!("Achievement #{id}"),
            10_u32,
            completed,
            if completed { 1_u32 } else { 0_u32 },
            if completed { 1_u32 } else { 0_u32 },
            if completed { 26_u32 } else { 0_u32 },
            "",
            0_u32,
            134400_u32,
            "",
            is_guild,
            completed,
            "",
        )
    })?;
    s.register_function("GetNumCompletedAchievements", |s| {
        let guild = Option::<bool>::from_stack(s, 1)?.unwrap_or_default();
        let h = sim(s)?;
        let a = &h.gameplay.achievements;
        let all = a
            .available
            .union(&a.earned)
            .filter(|id| a.guild.contains(id) == guild)
            .count() as u32;
        let earned = a
            .earned
            .iter()
            .filter(|id| a.guild.contains(id) == guild)
            .count() as u32;
        drop(h);
        (all, earned).into_stack(s)
    })?;
    s.register_function("GetTrackedAchievements", |s| {
        let ids = sim(s)?.gameplay.achievements.tracked.clone();
        let n = ids.len();
        for id in ids {
            id.into_stack(s)?;
        }
        Ok(n as u32)
    })?;
    s.register_function("GetGuildCategoryList", |s| {
        let ids = sim(s)?
            .gameplay
            .achievements
            .guild_categories
            .iter()
            .copied()
            .collect::<Vec<_>>();
        json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
    })?;
    s.register_function("GetStatisticsCategoryList", |s| {
        let ids = sim(s)?
            .gameplay
            .achievements
            .statistic_categories
            .iter()
            .copied()
            .collect::<Vec<_>>();
        json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
    })?;
    s.register_function("GetCategoryList", |s| {
        let ids = sim(s)?
            .gameplay
            .achievements
            .categories
            .keys()
            .copied()
            .collect::<Vec<_>>();
        json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
    })?;
    s.register_function("GetCategoryInfo", |s| {
        let id = i32::from_stack(s, 1)?;
        let row = sim(s)?.gameplay.achievements.categories.get(&id).cloned();
        match row {
            Some(t) => t.into_stack(s),
            None => Ok(0),
        }
    })?;
    if source_family(s)? == SourceFamily::Anniversary {
        // The TBC achievement panel calls the legacy global. Its micro menu
        // implements the same refresh inside the stock UpdateMicroButtons.
        s.register_function("AchievementMicroButton_Update", |s| {
            let update = s.get_global_val("UpdateMicroButtons");
            crate::lua_api::methods::call_function_state(s, update, &[])?;
            Ok(0)
        })?;
    }
    s.register_function(
        "CanShowAchievementUI",
        sim_get!(|h| !h.gameplay.achievements.ui_disabled),
    )?;
    s.register_function(
        "HasCompletedAnyAchievement",
        sim_get!(|h| !h.gameplay.achievements.earned.is_empty()),
    )?;
    c_ns!(s, "C_AchievementInfo", {
        "GetSupercedingAchievements" => |s| {
            let id = i32::from_stack(s, 1)?;
            let ids = sim(s)?
                .gameplay
                .achievements
                .superceding
                .get(&id)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
        },
    })?;
    if source_family(s)? == SourceFamily::Mainline {
        c_ns!(s, "C_AchievementInfo", {
            "IsGuildAchievement" => sim_get!(|h, id: i32| h.gameplay.achievements.guild.contains(&id)),
        })?;
    }
    Ok(())
}
