// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_roleset.rs, GPL-3.0-only).
use crate::{SimState, bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
c_ns_fns! { install, "C_Roleset";
    "ApplyRolesetFilters" => apply_filters,
    "GetActiveAllowedRolesets" => get_active_allowed,
    "GetActiveBlockedRolesets" => get_active_blocked,
}
/// Replaces both filters atomically; an empty table clears that filter.
fn apply_filters(state: &mut LuaState) -> LuaResult<u32> {
    let blocked = roleset_names(state, 1)?;
    let allowed = roleset_names(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.active_blocked_rolesets = blocked;
    sim.gameplay.active_allowed_rolesets = allowed;
    refresh_all_roleset_filters(&mut sim);
    Ok(0)
}

/// Roleset that hides its frames whatever filters are active.
const ALWAYS_BLOCKED: &str = "alwaysBlocked";

/// Whether the active filters hide a frame tagged with `rolesets`.
///
/// Untagged frames are never filtered (INFERRED: tagging is opt-in, and an
/// allowlist hiding untagged frames would hide UIParent).
fn is_filtered(rolesets: &[String], blocked: &[String], allowed: &[String]) -> bool {
    if rolesets.is_empty() {
        return false;
    }
    let blocked_hit = rolesets
        .iter()
        .any(|name| name == ALWAYS_BLOCKED || blocked.contains(name));
    let allowed_miss = !allowed.is_empty() && !rolesets.iter().any(|name| allowed.contains(name));
    blocked_hit || allowed_miss
}

/// Change a frame's tags and reevaluate it against the active filters.
pub(crate) fn update_frame_rolesets(
    sim: &mut SimState,
    id: u64,
    update: impl FnOnce(&mut Vec<String>),
) {
    let Some(frame) = sim.widgets.get_mut(id) else {
        return;
    };
    update(&mut frame.rolesets);
    refresh_frame_roleset_filter(sim, id);
}

/// Parse a comma-separated roleset list, dropping blanks and duplicates.
pub(crate) fn split_roleset_list(list: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in list
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if !names.iter().any(|existing| existing == name) {
            names.push(name.to_string());
        }
    }
    names
}

fn refresh_frame_roleset_filter(sim: &mut SimState, id: u64) {
    let Some(frame) = sim.widgets.get(id) else {
        return;
    };
    let filtered = is_filtered(
        &frame.rolesets,
        &sim.gameplay.active_blocked_rolesets,
        &sim.gameplay.active_allowed_rolesets,
    );
    let previous = frame.is_displayed();
    if frame.roleset_filtered == filtered {
        return;
    }
    let parent_eff_alpha = frame
        .parent_id
        .and_then(|pid| sim.widgets.get(pid))
        .map_or(1.0, |p| p.effective_alpha);
    let mut visibility_changed = false;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.roleset_filtered = filtered;
        let visible = frame.is_displayed();
        if visible != previous {
            visibility_changed = true;
            sim.top_level_visibility(id, visible);
        }
    }
    if visibility_changed {
        sim.widgets.propagate_effective_alpha(id, parent_eff_alpha);
    }
    sim.widgets.mark_visual_dirty(id);
}

fn refresh_all_roleset_filters(sim: &mut SimState) {
    let tagged: Vec<u64> = sim
        .widgets
        .iter_ids()
        .filter(|&id| {
            sim.widgets
                .get(id)
                .is_some_and(|frame| !frame.rolesets.is_empty())
        })
        .collect();
    for id in tagged {
        refresh_frame_roleset_filter(sim, id);
    }
}

fn get_active_allowed(state: &mut LuaState) -> LuaResult<u32> {
    let names = borrow_state(state)?
        .gameplay
        .active_allowed_rolesets
        .clone();
    push_names(state, &names);
    Ok(1)
}

fn get_active_blocked(state: &mut LuaState) -> LuaResult<u32> {
    let names = borrow_state(state)?
        .gameplay
        .active_blocked_rolesets
        .clone();
    push_names(state, &names);
    Ok(1)
}

fn roleset_names(state: &LuaState, index: i32) -> LuaResult<Vec<String>> {
    let Val::Table(table) = stack_val(state, index) else {
        return Err(lychee_lua_vm::runtime_error(
            "C_Roleset.ApplyRolesetFilters: blockedRolesets and allowedRolesets must be tables",
        ));
    };
    let values: Vec<Val> = state
        .gc
        .tables
        .get(table)
        .map(|table| {
            table
                .array_slice()
                .iter()
                .copied()
                .take_while(|value| !matches!(value, Val::Nil))
                .collect()
        })
        .unwrap_or_default();
    Ok(values
        .into_iter()
        .filter_map(|value| val_to_string(state, value))
        .collect())
}

pub(crate) fn push_names(state: &mut LuaState, names: &[String]) {
    let result = lua_array!(state, name in names.iter() => create_string(state, name));
    state.push(result);
}
