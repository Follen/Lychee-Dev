use super::*;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/editbox.rs, GPL-3.0-only).

frame_get!(has_text, |f| f.text.as_ref().is_some_and(|t| !t.is_empty()));

pub(super) fn get_cursor_position(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .map(|f| {
            byte_offset(
                f.text.as_deref().unwrap_or(""),
                f.editbox_cursor_pos.max(0) as usize,
            )
        })
        .unwrap_or(0);
    drop(sim);
    (v as f64).into_stack(state)
}

pub(super) fn char_offset(text: &str, byte_pos: i32) -> usize {
    let mut boundary = (byte_pos.max(0) as usize).min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    text[..boundary].chars().count()
}

pub(super) fn byte_offset(text: &str, char_pos: usize) -> usize {
    text.char_indices()
        .nth(char_pos)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

frame_get!(
    get_num_letters,
    |f| f.text.as_ref().map(|t| t.chars().count()).unwrap_or(0) as f64
);

frame_prop!(
    editbox_max_letters,
    get_max_letters,
    set_max_letters,
    |state| number_arg(state, 2) as i32
);

frame_prop!(
    editbox_max_bytes,
    get_max_bytes,
    set_max_bytes,
    |state| number_arg(state, 2) as i32
);

frame_bool_prop!(editbox_multi_line, is_multi_line, set_multi_line);

frame_bool_prop!(editbox_auto_focus, is_auto_focus, set_auto_focus);

frame_bool_prop!(editbox_numeric, is_numeric, set_numeric);

frame_bool_prop!(editbox_password, is_password, set_password);

frame_bool_prop!(editbox_secure_text, is_secure_text, set_secure_text);

pub(super) fn set_security_disable_set_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_security_disable_set_text = true;
    }
    Ok(0)
}

frame_bool_prop!(
    editbox_alphabetic_only,
    is_alphabetic_only,
    set_alphabetic_only
);

frame_bool_prop!(
    editbox_numeric_full_range,
    is_numeric_full_range,
    set_numeric_full_range
);

frame_bool_prop!(
    editbox_count_invisible_letters,
    is_count_invisible_letters,
    set_count_invisible_letters
);

frame_prop!(
    editbox_visible_text_byte_limit,
    get_visible_text_byte_limit,
    set_visible_text_byte_limit,
    |state| number_arg(state, 2) as i32
);

pub(super) fn set_security_disable_paste(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_security_disable_paste = true;
    }
    Ok(0)
}

frame_get!(is_in_ime_composition_mode, |f| f
    .editbox_in_ime_composition_mode);

pub(super) fn set_highlight_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [r, g, b] = [2, 3, 4].map(|i| number_arg(state, i) as f32);
    let a = match stack_val(state, 5) {
        Val::Num(n) => n as f32,
        _ => 1.0,
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_highlight_color = crate::widget::Color::new(r, g, b, a);
    }
    Ok(0)
}

pub(super) fn get_highlight_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let color = sim
        .widgets
        .get(id)
        .map(|f| f.editbox_highlight_color)
        .unwrap_or(crate::widget::Color::new(1.0, 1.0, 1.0, 1.0));
    drop(sim);
    (
        color.r as f64,
        color.g as f64,
        color.b as f64,
        color.a as f64,
    )
        .into_stack(state)
}

frame_get!(get_utf8_cursor_position, |f| f.editbox_cursor_pos as f64);

pub(super) fn desired_width_field(state: &mut LuaState, id: u64) -> Option<f32> {
    let fields = get_or_create_frame_fields(state, id);
    match table_get(state, fields, "desiredWidth") {
        lychee_lua_vm::Val::Num(width) => Some(width as f32),
        _ => None,
    }
}

pub(super) fn get_desired_width(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let width = desired_width_field(state, id).or_else(|| {
        let sim = borrow_state(state).ok()?;
        sim.widgets.get(id).map(|f| f.width)
    });
    state.push(lychee_lua_vm::Val::Num(width.unwrap_or(0.0) as f64));
    Ok(1)
}

pub(super) fn get_desired_height(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let height = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).map(|f| f.height)
    };
    state.push(lychee_lua_vm::Val::Num(height.unwrap_or(0.0) as f64));
    Ok(1)
}

frame_get!(get_number, |f| f
    .text
    .as_ref()
    .and_then(|t| t.parse::<f64>().ok())
    .unwrap_or(0.0));

pub(super) fn get_input_language(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let lang = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| f.editbox_input_language.clone())
            .unwrap_or_else(|| "ROMAN".to_string())
    };
    let val = create_string(state, &lang);
    val.into_stack(state)
}

pub(super) fn toggle_input_language(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_input_language = if f.editbox_input_language == "ROMAN" {
            "NATIVE".to_string()
        } else {
            "ROMAN".to_string()
        };
    }
    Ok(0)
}

pub(super) fn reset_input_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_input_language = "ROMAN".to_string();
    }
    Ok(0)
}

pub(super) fn set_text_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [l, r, t, b] = [2, 3, 4, 5].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_text_insets = (l, r, t, b);
    }
    Ok(0)
}

pub(super) fn get_text_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (l, r, t, b) = sim
        .widgets
        .get(id)
        .map(|f| f.editbox_text_insets)
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    drop(sim);
    (l as f64, r as f64, t as f64, b as f64).into_stack(state)
}

frame_get!(get_spacing, |f| f.text_line_spacing as f64);

pub(super) fn get_display_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .and_then(|f| f.text.clone())
            .unwrap_or_default()
    };
    let val = create_string(state, &text);
    val.into_stack(state)
}

frame_prop!(
    editbox_blink_speed,
    get_blink_speed,
    set_blink_speed,
    |state| number_arg(state, 2)
);

frame_bool_prop!(
    editbox_alt_arrow_key_mode,
    get_alt_arrow_key_mode,
    set_alt_arrow_key_mode
);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/editbox/history.rs, GPL-3.0-only).

pub(super) fn add_history_line(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan {
        return append_wrath_history_from_stack(state, id);
    }
    let text = widgets_shared::opt_string(state, 2).unwrap_or_default();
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
    let max = number_arg(state, 2) as i32;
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

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/editbox/selection.rs, GPL-3.0-only).

pub(super) fn highlight_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let start = number_arg(state, 2) as i32;
    let end_raw = stack_val(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        let text = f.text.as_deref().unwrap_or("");
        let end = match end_raw {
            Val::Num(n) => n as i32,
            _ => text.len() as i32,
        };
        let (start, end) = normalize_highlight_byte_range(start, end, text.len() as i32);
        f.editbox_highlight_range = Some((
            char_offset(text, start) as i32,
            char_offset(text, end) as i32,
        ));
    }
    Ok(0)
}

pub(super) fn clear_highlight_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.editbox_highlight_range = None;
    }
    Ok(0)
}

pub(super) fn normalize_highlight_byte_range(start: i32, end: i32, len: i32) -> (i32, i32) {
    let start = start.clamp(0, len);
    let end = if end < start { len } else { end.min(len) };
    (start, end)
}
