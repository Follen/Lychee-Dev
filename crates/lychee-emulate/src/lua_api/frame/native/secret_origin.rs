// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/secret_origin.rs, GPL-3.0-only).
use super::*;

pub(crate) fn require_readable(state: &LuaState, secret: bool) -> LuaResult<()> {
    if secret && !lychee_lua_vm::api::state_is_secure(state) {
        return Err(runtime_error(
            "secret-origin widget readout requires an untainted caller",
        ));
    }
    Ok(())
}

pub(crate) fn require_aspect_readable(state: &LuaState, id: u64, aspect: u32) -> LuaResult<()> {
    let host = borrow_state(state)?;
    let mut current = Some(id);
    while let Some(frame) = current.and_then(|id| host.widgets.get(id)) {
        require_readable(state, frame.explicit_secret_aspects & aspect != 0)?;
        current = if aspect == 128 && !frame.ignore_parent_alpha {
            frame.parent_id
        } else {
            None
        };
    }
    Ok(())
}
pub(crate) fn require_geometry_readable(state: &LuaState, id: u64) -> LuaResult<()> {
    if lychee_lua_vm::api::state_is_secure(state) {
        return Ok(());
    }
    let sim = borrow_state(state)?;
    let mut pending = vec![id];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(frame) = sim.widgets.get(id) else {
            continue;
        };
        require_readable(
            state,
            frame.secret_width || frame.secret_height || !frame.secret_anchor_points.is_empty(),
        )?;
        pending.extend(frame.parent_id);
        pending.extend(
            frame
                .anchors
                .iter()
                .filter_map(|anchor| anchor.relative_to_id.map(|id| id as u64)),
        );
    }
    Ok(())
}

pub(crate) fn require_texture_readable(state: &LuaState, id: u64) -> LuaResult<()> {
    let secret = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.secret_texture);
    require_readable(state, secret)
}

pub(crate) fn require_timing_readable(state: &LuaState, id: u64) -> LuaResult<()> {
    require_aspect_readable(state, id, 16384 | 32768)?;
    let secret = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.secret_timing);
    require_readable(state, secret)
}
