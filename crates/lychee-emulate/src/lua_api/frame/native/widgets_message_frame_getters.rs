// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/getters.rs, GPL-3.0-only).
use super::*;
const INDENTED_WORD_WRAP_FIELD: &str = "_mf_indented_word_wrap";

pub(super) fn indented_word_wrap_field_name(state: &LuaState) -> String {
    match stack_val(state, 2) {
        Val::Bool(_) | Val::Nil => INDENTED_WORD_WRAP_FIELD.to_string(),
        value => {
            let suffix = match value {
                Val::Str(raw) => state
                    .gc
                    .string_arena
                    .get(raw)
                    .map(|text| String::from_utf8_lossy(text.data()).to_string())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            format!("{INDENTED_WORD_WRAP_FIELD}_{suffix}")
        }
    }
}

pub(super) fn clear(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(data) = sim.message_frames.get_mut(&id) {
        data.messages.clear();
        data.pending_wrath_messages.clear();
        data.scroll_offset = 0;
    }
    Ok(0)
}

pub(super) fn clear_text(state: &mut LuaState) -> LuaResult<u32> {
    clear(state)
}

pub(super) fn set_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let max = super::widgets_shared::val_to_f64(stack_val(state, 2)) as i32;
    let mut sim = borrow_state_mut(state)?;
    let data = sim.message_frames.entry(id).or_default();
    data.max_lines = max.max(1) as usize;
    while data.messages.len() > data.max_lines {
        super::widgets_message_frame_scroll::truncate_messages(data);
    }
    data.scroll_offset = data.scroll_offset.clamp(
        0,
        super::widgets_message_frame_scroll::message_frame_scroll_limit(data),
    );
    data.display_dirty = true;
    Ok(0)
}

pub(super) fn get_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.max_lines)
        .unwrap_or(120) as f64;
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_fading(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().fading = value;
    Ok(0)
}

pub(super) fn get_fading(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.fading)
        .unwrap_or(true);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_time_visible(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    let data = sim.message_frames.entry(id).or_default();
    data.time_visible = v;
    for message in &mut data.messages {
        if let Some(timers) = &mut message.wrath_timers
            && timers.time_left != 0.0
        {
            timers.time_left = v;
        }
    }
    Ok(0)
}

pub(super) fn get_time_visible(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.time_visible)
        .unwrap_or(10.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_fade_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    let data = sim.message_frames.entry(id).or_default();
    data.fade_duration = v;
    for message in &mut data.messages {
        if let Some(timers) = &mut message.wrath_timers
            && timers.fade_left != 0.0
        {
            timers.fade_left = v;
        }
    }
    Ok(0)
}

pub(super) fn get_fade_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.fade_duration)
        .unwrap_or(3.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_fade_power(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = super::widgets_shared::val_to_f64(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().fade_power = v;
    Ok(0)
}

pub(super) fn get_fade_power(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.fade_power)
        .unwrap_or(1.0);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn set_insert_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = super::widgets_shared::opt_string(state, 2).unwrap_or_else(|| "BOTTOM".to_string());
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().insert_mode = mode;
    Ok(0)
}

pub(super) fn get_insert_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = {
        let sim = borrow_state(state)?;
        sim.message_frames
            .get(&id)
            .map(|d| d.insert_mode.clone())
            .unwrap_or_else(|| "BOTTOM".to_string())
    };
    let v = create_string(state, &mode);
    v.into_stack(state)
}

pub(super) fn set_text_copyable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().text_copyable = v;
    Ok(0)
}

pub(super) fn is_text_copyable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .message_frames
        .get(&id)
        .map(|d| d.text_copyable)
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}

pub(super) fn has_message_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let msg_id = super::widgets_shared::val_to_f64(stack_val(state, 2)) as i64;
    let sim = borrow_state(state)?;
    let found = sim
        .message_frames
        .get(&id)
        .map(|d| d.messages.iter().any(|m| m.message_id == Some(msg_id)))
        .unwrap_or(false);
    drop(sim);
    found.into_stack(state)
}

pub(super) fn set_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value_index = match stack_val(state, 2) {
        Val::Bool(_) => 2,
        _ => 3,
    };
    let v = super::widgets_shared::val_to_bool(stack_val(state, value_index));
    let fields = get_or_create_frame_fields(state, id);
    let field_name = indented_word_wrap_field_name(state);
    table_set(state, fields, &field_name, Val::Bool(v));
    Ok(0)
}

pub(super) fn get_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let field_name = indented_word_wrap_field_name(state);
    let v = match table_get(state, fields, &field_name) {
        Val::Bool(b) => b,
        _ => false,
    };
    v.into_stack(state)
}
