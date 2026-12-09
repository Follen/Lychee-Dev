// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/editbox/history.rs, GPL-3.0-only).
use super::*;

pub(super) fn add_history_line(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan {
        return append_wrath_history_from_stack(state, id);
    }
    let text = super::widgets_shared::opt_string(state, 2).unwrap_or_default();
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.editbox_history.push(Some(text));
        let max = frame.editbox_history_max;
        if max > 0 && frame.editbox_history.len() > max as usize {
            frame.editbox_history.remove(0);
        }
    }
    Ok(0)
}

pub(super) fn append_wrath_history_from_stack(state: &mut LuaState, id: u64) -> LuaResult<u32> {
    if state.top.saturating_sub(state.base) != 2 {
        return history_usage_error(state, id, "AddHistoryLine(\"text\")");
    }
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.editbox_history_max > 0);
    if !enabled {
        return Ok(0);
    }
    let value = stack_val(state, 2);
    let Some(text) = crate::lua_api::wrath_arguments::convert_string(state, value)? else {
        // 12340's null-string conversion reaches undefined uninitialized memory.
        // Intentionally unmodeled: do not create a blank entry or a Lua rejection.
        tracing::warn!(
            "Wrath AddHistoryLine null-string native behavior is undefined; not modeled"
        );
        return Ok(0);
    };
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.append_wrath_history(text);
    }
    Ok(0)
}

pub(super) fn get_history_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let count = sim.widgets.get(id).map_or(0, |frame| {
        if sim.profile.source_family == crate::SourceFamily::WrathTitan {
            frame.editbox_history_max as usize
        } else {
            frame.editbox_history.len()
        }
    });
    drop(sim);
    (count as f64).into_stack(state)
}

pub(super) fn set_history_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan {
        return resize_wrath_history_from_stack(state, id);
    }
    let max = super::widgets_shared::val_to_f64(stack_val(state, 2)) as i32;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.editbox_history_max = max;
    }
    Ok(0)
}

pub(super) fn resize_wrath_history_from_stack(state: &mut LuaState, id: u64) -> LuaResult<u32> {
    let value = stack_val(state, 2);
    let capacity = crate::lua_api::wrath_arguments::convert_number(state, value)?
        .map(|number| number as i32)
        .filter(|capacity| *capacity > 0);
    let Some(capacity) = capacity else {
        return history_usage_error(state, id, "SetHistoryLines(numLines)");
    };
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.resize_wrath_history(capacity as usize);
    }
    Ok(0)
}

pub(super) fn clear_history(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        if borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan {
            frame.clear_wrath_history();
        } else {
            frame.editbox_history.clear();
        }
    }
    Ok(0)
}

pub(super) fn history_usage_error(state: &LuaState, id: u64, signature: &str) -> LuaResult<u32> {
    let sim = borrow_state(state)?;
    let name = sim
        .widgets
        .get(id)
        .and_then(|frame| frame.name.as_deref())
        .unwrap_or("<unnamed>");
    Err(runtime_error(format!("Usage: {name}:{signature}")))
}
