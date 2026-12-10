use super::*;
use crate::lua_api::message_frame::Message;
use crate::lua_api::message_frame::MessageFrameData;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/add.rs, GPL-3.0-only).

pub(super) fn backfill_message(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text = match widgets_shared::opt_string(state, 2) {
        Some(t) => t,
        None => return Ok(0),
    };
    let r = widgets_shared::opt_f32(state, 3).unwrap_or(1.0);
    let g = widgets_shared::opt_f32(state, 4).unwrap_or(1.0);
    let b = widgets_shared::opt_f32(state, 5).unwrap_or(1.0);
    let a = widgets_shared::opt_f32(state, 6).unwrap_or(1.0);

    let mut sim = borrow_state_mut(state)?;
    log_message_sim(&sim, id, &text);
    let timestamp = sim.clock_elapsed().as_secs_f64();
    let data = sim.message_frames.entry(id).or_default();
    data.messages.insert(
        0,
        Message {
            text,
            r,
            g,
            b,
            a,
            message_id: None,
            access_id: None,
            extra_data: None,
            timestamp,
            wrath_timers: None,
        },
    );
    if data.messages.len() > data.max_lines {
        data.messages.pop();
    }
    data.display_dirty = true;
    Ok(0)
}

pub(super) fn log_message_sim(sim: &crate::lua_api::SimState, id: u64, text: &str) {
    let name = sim
        .widgets
        .get(id)
        .and_then(|w| w.name.as_deref())
        .unwrap_or("?");
    tracing::debug!(frame = name, message = text);
}
fn read_message_from_stack(state: &LuaState, text: String, wrath_history: bool) -> Message {
    let mut message = Message {
        text,
        r: widgets_shared::opt_f32(state, 3).unwrap_or(1.0),
        g: widgets_shared::opt_f32(state, 4).unwrap_or(1.0),
        b: widgets_shared::opt_f32(state, 5).unwrap_or(1.0),
        a: widgets_shared::opt_f32(state, 6).unwrap_or(1.0),
        message_id: read_optional_id(state, 7),
        access_id: None,
        extra_data: None,
        timestamp: 0.0,
        wrath_timers: None,
    };
    // Wrath SMF: text, r, g, b, typeID, backFill, accessID, extraData.
    // backFill ordering is separate; its value never selects an argument layout.
    if wrath_history {
        message.a = 1.0;
        message.message_id = read_optional_id(state, 6);
        message.access_id = read_optional_id(state, 8);
        message.extra_data = read_optional_id(state, 9);
    }
    message
}

pub(super) fn read_optional_id(state: &LuaState, index: i32) -> Option<i64> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i64),
        _ => None,
    }
}

pub(super) fn add_message(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text = String::from_stack(state, 2)?;
    let mut s = borrow_state_mut(state)?;
    let wrath = s.profile.source_family == crate::SourceFamily::WrathTitan;
    let scroll = s
        .widgets
        .get(id)
        .is_some_and(|f| f.object_type_name.as_deref() == Some("ScrollingMessageFrame"));
    let mut msg = read_message_from_stack(state, text, wrath && scroll);
    msg.timestamp = s.clock.seconds();
    let data = s.message_frames.entry(id).or_default();
    if wrath && !scroll {
        data.pending_wrath_messages.push_back(msg);
    } else {
        data.insert_message(msg);
        if data.messages.len() > data.max_lines {
            data.messages.remove(if data.insert_mode == "TOP" {
                data.max_lines
            } else {
                0
            });
        }
    }
    data.display_dirty = true;
    Ok(0)
}
pub(super) fn num_messages(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let n = borrow_state(state)?
        .message_frames
        .get(&id)
        .map_or(0, |d| d.messages.len());
    (n as f64).into_stack(state)
}
pub(super) fn message_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let i = i32::from_stack(state, 2)?;
    let msg = borrow_state(state)?
        .message_frames
        .get(&id)
        .and_then(|d| d.messages.get(i.checked_sub(1)? as usize))
        .cloned();
    let Some(m) = msg else { return Ok(0) };
    let t = create_string(state, &m.text);
    for v in [
        t,
        Val::Num(m.r.into()),
        Val::Num(m.g.into()),
        Val::Num(m.b.into()),
        m.message_id.map_or(Val::Nil, |v| Val::Num(v as f64)),
    ] {
        state.push(v);
    }
    Ok(5)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/callbacks.rs, GPL-3.0-only).
pub(super) const ON_SCROLL_CHANGED_CB: &str = "onScrollChangedCallback";
pub(super) const ON_LINE_RIGHT_CLICKED_CB: &str = "onLineRightClickedCallback";
pub(super) const ON_DISPLAY_REFRESHED_CBS: &str = "onDisplayRefreshedCallbacks";
pub(super) const ON_TEXT_COPIED_CB: &str = "onTextCopiedCallback";
pub(super) const ON_TEXT_COPIED_ORIG: &str = "_onTextCopiedCallback_orig";

pub(super) fn set_on_scroll_changed_callback(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let func = stack_val(state, 2);
    let fields = get_or_create_frame_fields(state, id);
    let stored = match func {
        Val::Function(_) => func,
        _ => Val::Nil,
    };
    table_set(state, fields, ON_SCROLL_CHANGED_CB, stored);
    Ok(0)
}

pub(super) fn set_on_line_right_clicked_callback(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let func = stack_val(state, 2);
    let fields = get_or_create_frame_fields(state, id);
    let stored = match func {
        Val::Function(_) => func,
        _ => Val::Nil,
    };
    table_set(state, fields, ON_LINE_RIGHT_CLICKED_CB, stored);
    Ok(0)
}

pub(super) fn add_on_display_refreshed_callback(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let func = stack_val(state, 2);
    let Val::Function(_) = func else {
        return Ok(0);
    };
    let fields = get_or_create_frame_fields(state, id);
    let callbacks = get_or_create_display_refreshed_callbacks(state, fields);
    let Val::Table(cbs_ref) = callbacks else {
        return Ok(0);
    };
    let next_idx = {
        let arena = &state.gc.string_arena;
        state
            .gc
            .tables
            .get(cbs_ref)
            .map(|t| t.len(arena) as i64 + 1)
            .unwrap_or(1)
    };
    if let Some(t) = state.gc.tables.get_mut(cbs_ref) {
        let _ = t.raw_set(Val::Num(next_idx as f64), func, &state.gc.string_arena);
    }
    state.gc.barrier_back(cbs_ref);
    Ok(0)
}

pub(super) fn set_on_text_copied_callback(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let func = stack_val(state, 2);
    let fields = get_or_create_frame_fields(state, id);
    match func {
        Val::Function(_) => {
            table_set(state, fields, ON_TEXT_COPIED_ORIG, func);
            // Store an alias under the public key too (the original does a wrapper,
            // but we simplify: both keys point to the same function).
            table_set(state, fields, ON_TEXT_COPIED_CB, func);
        }
        _ => {
            table_set(state, fields, ON_TEXT_COPIED_CB, Val::Nil);
            table_set(state, fields, ON_TEXT_COPIED_ORIG, Val::Nil);
        }
    }
    Ok(0)
}

pub(super) fn mark_display_dirty(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    set_display_dirty_and_fire_callbacks(state, id)
}

pub(super) fn reset_all_fade_times(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    {
        let mut sim = borrow_state_mut(state)?;
        let now = sim.clock_elapsed().as_secs_f64();
        sim.message_frames
            .entry(id)
            .or_default()
            .override_fade_timestamp = now;
    }
    set_display_dirty_and_fire_callbacks(state, id)
}

pub(super) fn reset_message_fade_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let msg_id = { number_arg(state, 2) as i64 };
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let now = sim.clock_elapsed().as_secs_f64();
        let Some(data) = sim.message_frames.get_mut(&id) else {
            return Ok(0);
        };
        let Some(message) = data
            .messages
            .iter_mut()
            .rev()
            .find(|m| m.message_id == Some(msg_id))
        else {
            return Ok(0);
        };
        message.timestamp = now;
        true
    };
    if changed {
        set_display_dirty_and_fire_callbacks(state, id)?;
    }
    Ok(0)
}

pub(super) fn set_display_dirty_and_fire_callbacks(
    state: &mut LuaState,
    frame_id: u64,
) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        sim.message_frames
            .entry(frame_id)
            .or_default()
            .display_dirty = true;
    }
    call_display_refreshed_callbacks(state, frame_id)?;
    Ok(0)
}

pub(super) fn call_display_refreshed_callbacks(
    state: &mut LuaState,
    frame_id: u64,
) -> LuaResult<()> {
    let fields = get_or_create_frame_fields(state, frame_id);
    let callbacks = get_or_create_display_refreshed_callbacks(state, fields);
    let Val::Table(cbs_ref) = callbacks else {
        return Ok(());
    };
    let len = {
        let arena = &state.gc.string_arena;
        state
            .gc
            .tables
            .get(cbs_ref)
            .map(|t| t.len(arena))
            .unwrap_or(0)
    };
    if len == 0 {
        return Ok(());
    }
    let self_val = frame_ref(state, frame_id)?;
    for i in 1..=len {
        let cb = state
            .gc
            .tables
            .get(cbs_ref)
            .map(|t| t.get_int(i as i64))
            .unwrap_or(Val::Nil);
        if matches!(cb, Val::Function(_)) {
            let _ = call_function_state(state, cb, &[self_val]);
        }
    }
    Ok(())
}

pub(super) fn call_scroll_changed_callback(
    state: &mut LuaState,
    frame_id: u64,
    offset: i32,
) -> LuaResult<()> {
    let fields = get_or_create_frame_fields(state, frame_id);
    let cb = table_get(state, fields, ON_SCROLL_CHANGED_CB);
    if !matches!(cb, Val::Function(_)) {
        return Ok(());
    }
    let self_val = frame_ref(state, frame_id)?;
    let _ = call_function_state(state, cb, &[self_val, Val::Num(offset as f64)]);
    Ok(())
}

pub(super) fn get_or_create_display_refreshed_callbacks(state: &mut LuaState, fields: Val) -> Val {
    let existing = table_get(state, fields, ON_DISPLAY_REFRESHED_CBS);
    if matches!(existing, Val::Table(_)) {
        return existing;
    }
    let new_table = Val::Table(state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new()));
    table_set(state, fields, ON_DISPLAY_REFRESHED_CBS, new_table);
    new_table
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/getters.rs, GPL-3.0-only).
macro_rules! message_getters {
    ($($name:ident => $default:expr, $read:expr);+ $(;)?) => {$(
        pub(super) fn $name(state: &mut LuaState) -> LuaResult<u32> {
            let id = frame_id_from_stack(state, 1)?;
            let value = borrow_state(state)?.message_frames.get(&id).map_or($default, $read);
            value.into_stack(state)
        }
    )+};
}
message_getters! {
    get_max_lines => 120.0, |d| d.max_lines as f64;
    get_fading => true, |d| d.fading;
    get_time_visible => 10.0, |d| d.time_visible;
    get_fade_duration => 3.0, |d| d.fade_duration;
    get_fade_power => 1.0, |d| d.fade_power;
    is_text_copyable => false, |d| d.text_copyable;
    at_top => true, |d| d.scroll_offset == message_frame_scroll_limit(d);
    at_bottom => true, |d| d.scroll_offset == 0;
    get_max_scroll_range => 0.0, |d| message_frame_scroll_limit(d) as f64;
    get_scroll_offset => 0.0, |d| d.scroll_offset as f64;
    is_scroll_allowed => true, |d| d.scroll_allowed;
}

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

pub(super) fn set_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let max = number_arg(state, 2) as i32;
    let mut sim = borrow_state_mut(state)?;
    let data = sim.message_frames.entry(id).or_default();
    data.max_lines = max.max(1) as usize;
    while data.messages.len() > data.max_lines {
        truncate_messages(data);
    }
    data.scroll_offset = data
        .scroll_offset
        .clamp(0, message_frame_scroll_limit(data));
    data.display_dirty = true;
    Ok(0)
}

pub(super) fn set_fading(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let value = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().fading = value;
    Ok(0)
}

pub(super) fn set_time_visible(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = number_arg(state, 2);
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

pub(super) fn set_fade_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = number_arg(state, 2);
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

pub(super) fn set_fade_power(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = number_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().fade_power = v;
    Ok(0)
}

pub(super) fn set_insert_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = widgets_shared::opt_string(state, 2).unwrap_or_else(|| "BOTTOM".to_string());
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
    let v = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().text_copyable = v;
    Ok(0)
}

pub(super) fn has_message_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let msg_id = number_arg(state, 2) as i64;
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
    let v = strict_bool_arg(state, value_index);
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

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/scroll.rs, GPL-3.0-only).

pub(super) fn scroll_up(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    adjust_scroll(state, id, 1);
    Ok(0)
}

pub(super) fn scroll_down(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    adjust_scroll(state, id, -1);
    Ok(0)
}

pub(super) fn page_up(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    page_scroll(state, id, true);
    Ok(0)
}

pub(super) fn page_down(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    page_scroll(state, id, false);
    Ok(0)
}

pub(super) fn scroll_to_top(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    scroll_to_edge(state, id, true);
    Ok(0)
}

pub(super) fn scroll_to_bottom(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    scroll_to_edge(state, id, false);
    Ok(0)
}

pub(super) fn set_scroll_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let offset = number_arg(state, 2) as i32;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let data = sim.message_frames.entry(id).or_default();
        let changed = data.scroll_offset != offset;
        data.scroll_offset = offset;
        changed
    };
    if changed {
        call_scroll_changed_callback(state, id, offset)?;
    }
    Ok(0)
}

pub(super) fn set_scroll_allowed(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let v = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    sim.message_frames.entry(id).or_default().scroll_allowed = v;
    Ok(0)
}

pub(super) fn adjust_scroll(state: &mut LuaState, id: u64, delta: i32) {
    scroll_by(state, id, |_| delta);
}

pub(super) fn page_scroll(state: &mut LuaState, id: u64, towards_top: bool) {
    scroll_by(state, id, |data| {
        let page = data.max_lines.max(1) as i32;
        if towards_top { page } else { -page }
    });
}

pub(super) fn scroll_by(
    state: &mut LuaState,
    id: u64,
    delta_for_data: impl FnOnce(&MessageFrameData) -> i32,
) {
    let mut sim = match borrow_state_mut(state) {
        Ok(s) => s,
        Err(_) => return,
    };
    let Some(data) = sim.message_frames.get_mut(&id) else {
        return;
    };
    if !data.scroll_allowed {
        return;
    }
    let delta = delta_for_data(data);
    let max = message_frame_scroll_limit(data);
    data.scroll_offset = (data.scroll_offset + delta).clamp(0, max);
}

pub(super) fn scroll_to_edge(state: &mut LuaState, id: u64, top: bool) {
    let mut sim = match borrow_state_mut(state) {
        Ok(s) => s,
        Err(_) => return,
    };
    let Some(data) = sim.message_frames.get_mut(&id) else {
        return;
    };
    if !data.scroll_allowed {
        return;
    }
    data.scroll_offset = if top {
        message_frame_scroll_limit(data)
    } else {
        0
    };
}

pub(super) fn message_frame_scroll_limit(data: &MessageFrameData) -> i32 {
    data.messages.len().min(data.max_lines).saturating_sub(1) as i32
}

pub(super) fn truncate_messages(data: &mut MessageFrameData) {
    while data.messages.len() > data.max_lines {
        if data.insert_mode == "TOP" {
            data.messages.pop();
        } else {
            data.messages.remove(0);
        }
    }
    data.scroll_offset = data
        .scroll_offset
        .clamp(0, message_frame_scroll_limit(data));
}
