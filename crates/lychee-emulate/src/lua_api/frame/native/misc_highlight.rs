// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/highlight.rs, GPL-3.0-only).
use super::*;
use crate::widget::Frame;

pub(super) fn desaturate_hierarchy(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturation = f64::from_stack(state, 2)?;
    let exclude_root = Option::<bool>::from_stack(state, 3)?.unwrap_or(false);
    let mut sim = borrow_state_mut(state)?;
    let ids = collect_descendants(&sim.widgets, id, exclude_root);
    let desaturated = desaturation > 0.0;
    for fid in ids {
        if let Some(f) = sim.widgets.get_mut_visual(fid) {
            f.desaturated = desaturated;
        }
    }
    Ok(0)
}

pub(crate) fn collect_descendants(
    widgets: &crate::widget::WidgetRegistry,
    root_id: u64,
    exclude_root: bool,
) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut stack = vec![root_id];
    while let Some(fid) = stack.pop() {
        if !(exclude_root && fid == root_id) {
            ids.push(fid);
        }
        if let Some(f) = widgets.get(fid) {
            stack.extend(f.children.iter().rev().copied());
        }
    }
    ids
}

pub(super) fn is_highlight_locked(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.highlight_locked)
}

pub(super) fn push_frame_bool(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(read)
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn is_ignoring_children_for_bounds(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.ignoring_children_for_bounds)
}

pub(super) fn set_ignoring_children_for_bounds(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let ignore = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.ignoring_children_for_bounds = ignore;
    }
    Ok(0)
}

fn set_highlight(state: &mut LuaState, locked: bool) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.highlight_locked = locked;
    }
    // Scene emission combines this flag with pointer hover for attached highlight textures.
    Ok(0)
}
pub(super) fn lock_highlight(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, true)
}
pub(super) fn unlock_highlight(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, false)
}
pub(super) fn set_highlight_locked(s: &mut LuaState) -> LuaResult<u32> {
    set_highlight(s, bool::from_stack(s, 2)?)
}
