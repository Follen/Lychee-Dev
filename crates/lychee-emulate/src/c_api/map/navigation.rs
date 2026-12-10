// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_navigation.rs, GPL-3.0-only).
use super::super_track::NavigationTarget;
use crate::{SourceFamily, lua_api::sim as borrow_state};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
const INVALID: i32 = 0;
const MIN_VALID_SCREEN_COORDINATE: f64 = 1.0 / 4_194_304.0;
pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_Navigation",
        &[
            ("GetDistance", get_distance),
            ("GetTargetState", get_target_state),
            ("HasValidScreenPosition", has_valid_screen_position),
            ("WasClampedToScreen", was_clamped),
            ("GetFrame", get_frame),
        ],
    )
}
fn get_frame(state: &mut LuaState) -> LuaResult<u32> {
    let exists = navigation_target(state)?.is_some();
    let frame = if exists {
        state.get_global_val("NavigationFrame")
    } else {
        Val::Nil
    };
    state.push(frame);
    Ok(1)
}
fn navigation_target(state: &LuaState) -> LuaResult<Option<NavigationTarget>> {
    let sim = borrow_state(state)?;
    let tracked = &sim.super_track;
    let is_tracking = tracked.quest_tracking
        || tracked.content_tracking
        || tracked.map_pin_tracking
        || if sim.profile.source_family == SourceFamily::Mainline {
            tracked.vignette_tracking
        } else {
            tracked.vignette.is_some()
        }
        || tracked.user_waypoint
        || tracked.corpse;
    Ok(is_tracking.then_some(tracked.navigation_target).flatten())
}

fn get_distance(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (Retail 12.1.5.70688, Forever 1.60.1.70707; R88ff): one number is published.
    // UNKNOWN (R88ff): unit and no-target value; 0.0 without a target is a simulator choice.
    let distance = navigation_target(state)?.map_or(0.0, |target| target.distance);
    state.push(Val::Num(distance));
    Ok(1)
}

fn get_target_state(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (Retail 12.1.5.70688; R88ff): one integer is published (Forever arity unknown).
    // UNKNOWN (R88ff): state selection; INVALID without a target is a simulator choice.
    let value = navigation_target(state)?.map_or(INVALID, |target| target.state);
    state.push(Val::Num(f64::from(value)));
    Ok(1)
}

fn has_valid_screen_position(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (Retail 12.1.5.70688, Forever body 1.60.1.70707; R88ff): either coordinate
    // may establish validity. UNKNOWN (R88ff): Forever publication and no-target value.
    let valid = navigation_target(state)?.is_some_and(|target| {
        target.screen_x.abs() >= MIN_VALID_SCREEN_COORDINATE
            || target.screen_y.abs() >= MIN_VALID_SCREEN_COORDINATE
    });
    state.push(Val::Bool(valid));
    Ok(1)
}

fn was_clamped(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (Retail 12.1.5.70688; R88ff): a stored byte is published as a Boolean.
    // UNKNOWN (R88ff): Forever publication, clamp producer and no-target value.
    let clamped = navigation_target(state)?.is_some_and(|target| target.clamped);
    state.push(Val::Bool(clamped));
    Ok(1)
}

pub(super) fn update_frame(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    let active = navigation_target(state)?.is_some();
    let previous = std::mem::replace(
        &mut crate::lua_api::sim_mut(state)?
            .gameplay
            .navigation_frame_active,
        active,
    );
    if previous != active {
        if active {
            let frame = state.get_global_val("NavigationFrame");
            if frame.is_nil() {
                return Err(lychee_lua_vm::runtime_error(
                    "C_Navigation requires NavigationFrame",
                ));
            }
            crate::lua_api::frame::event(state, "NAVIGATION_FRAME_CREATED", &[frame])?;
        } else {
            crate::lua_api::frame::event(state, "NAVIGATION_FRAME_DESTROYED", &[])?;
        }
    }
    Ok(())
}
