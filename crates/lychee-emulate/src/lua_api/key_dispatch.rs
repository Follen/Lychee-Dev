// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/key_dispatch.rs, GPL-3.0-only).
use super::{frame, methods::create_string, sim, sim_mut};
use crate::{HostInputEvent, SourceFamily, layout::char_to_byte_index};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};

pub(crate) fn dispatch(state: &mut LuaState, event: &HostInputEvent) -> LuaResult<bool> {
    let focused = {
        let s = sim(state)?;
        s.widgets
            .iter_editbox_ids()
            .filter(|i| {
                s.widgets.get(*i).is_some_and(|f| f.editbox_focused)
                    && s.widgets.is_ancestor_visible(*i)
            })
            .max()
    };
    let Some(id) = focused else {
        return dispatch_frames(state, event);
    };
    let mut s = sim_mut(state)?;
    let wrath = s.profile.source_family == SourceFamily::WrathTitan;
    let f = s.widgets.get_mut(id).unwrap();
    if f.forbidden || f.is_fully_locked_down() {
        return Ok(false);
    }
    match event {
        HostInputEvent::ImePreedit { text, cursor } => {
            let p = f.editbox_presentation_mut();
            p.preedit_text.clone_from(text);
            p.preedit_cursor = (*cursor).min(text.chars().count());
        }
        HostInputEvent::ImeCancel => {
            f.editbox_presentation_mut().preedit_text.clear();
        }
        HostInputEvent::CharInput { text } | HostInputEvent::ImeCommit { text } => {
            if f.editbox_numeric && !text.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(false);
            }
            let old = f.text.as_deref().unwrap_or_default();
            let pos = (f.editbox_cursor_pos.max(0) as usize).min(old.chars().count());
            let range = f.editbox_selection().unwrap_or(pos..pos);
            let start = char_to_byte_index(old, range.start.min(range.end));
            let end = char_to_byte_index(old, range.end.max(range.start));
            let mut next = old.to_owned();
            next.replace_range(start..end, text);
            if f.editbox_max_letters > 0 && next.chars().count() > f.editbox_max_letters as usize
                || f.editbox_max_bytes > 0 && next.len() > f.editbox_max_bytes as usize
            {
                return Ok(false);
            }
            f.take_editbox_selection();
            f.editbox_cursor_pos = (next[..start].chars().count() + text.chars().count()) as i32;
            f.editbox_presentation_mut().preedit_text.clear();
            f.text = Some(next);
            f.mark_editbox_text_changed(Some(true));
            drop(s);
            let val = create_string(state, text);
            frame::fire(state, id, "OnChar", &[val])?;
        }
        HostInputEvent::KeyDown { key, .. } => {
            let count = f.text.as_deref().unwrap_or_default().chars().count() as i32;
            match key.to_ascii_uppercase().as_str() {
                "LEFT" => f.editbox_cursor_pos = (f.editbox_cursor_pos - 1).max(0),
                "RIGHT" => f.editbox_cursor_pos = (f.editbox_cursor_pos + 1).min(count),
                "HOME" => f.editbox_cursor_pos = 0,
                "END" => f.editbox_cursor_pos = count,
                "UP" | "DOWN" if wrath => {
                    if let Some(text) = f.recall_wrath_history(key.eq_ignore_ascii_case("UP")) {
                        f.editbox_cursor_pos = text.chars().count() as i32;
                        f.text = Some(text);
                        f.mark_editbox_text_changed(Some(true));
                    }
                }
                _ => {}
            }
            drop(s);
            let val = create_string(state, key);
            frame::fire(state, id, "OnKeyDown", &[val])?;
        }
        HostInputEvent::KeyUp { key, .. } => {
            drop(s);
            let val = create_string(state, key);
            frame::fire(state, id, "OnKeyUp", &[val])?;
        }
        HostInputEvent::FocusLost => {
            f.editbox_focused = false;
            drop(s);
            frame::fire(state, id, "OnEditFocusLost", &[])?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn dispatch_frames(state: &mut LuaState, event: &HostInputEvent) -> LuaResult<bool> {
    let (script, key) = match event {
        HostInputEvent::KeyDown { key, .. } => ("OnKeyDown", key),
        HostInputEvent::KeyUp { key, .. } => ("OnKeyUp", key),
        _ => return Ok(false),
    };
    let mut ordered = {
        let s = sim(state)?;
        s.widgets
            .iter_ids()
            .filter_map(|id| {
                let f = s.widgets.get(id)?;
                (f.keyboard_enabled
                    && !f.forbidden
                    && !f.is_fully_locked_down()
                    && s.widgets.is_ancestor_visible(id))
                .then_some((
                    f.frame_strata as u8,
                    s.raised_frame_level(id),
                    f.frame_level,
                    f.raise_order,
                    id,
                ))
            })
            .collect::<Vec<_>>()
    };
    ordered.sort_unstable_by(|a, b| b.cmp(a));
    let value = create_string(state, key);
    for (_, _, _, _, id) in ordered {
        if !sim(state)?.widgets.is_ancestor_visible(id) {
            continue;
        }
        frame::fire(state, id, script, &[value])?;
        if sim(state)?
            .widgets
            .get(id)
            .is_some_and(|f| f.keyboard_enabled && !f.propagate_keyboard_input)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
