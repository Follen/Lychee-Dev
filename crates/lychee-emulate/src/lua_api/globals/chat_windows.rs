// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/chat_window_verbs.rs, GPL-3.0-only).
use super::*;
use std::collections::{HashMap, HashSet};
mod retail_defaults;
#[derive(Debug, Clone)]
pub struct ChatWindow {
    pub name: String,
    pub font_size: f32,
    pub alpha: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub shown: bool,
    pub locked: bool,
    /// INFERRED R88g4 (native evidence pending): FrameXML passes this index to `FCF_DockFrame`.
    pub docked_index: Option<i32>,
    pub uninteractable: bool,
    pub saved_width: Option<f32>,
    pub saved_height: Option<f32>,
    pub saved_point: Option<String>,
    pub saved_x_offset: Option<f32>,
    pub saved_y_offset: Option<f32>,
    /// Channels subscribed to this window, in insertion order.
    pub channels: Vec<String>,
    /// Channel membership mirror for idempotent insertion without scanning.
    pub channel_names: HashSet<String>,
    /// Message-type names this window receives (e.g. `"SAY"`, `"YELL"`).
    pub messages: Vec<String>,
}
impl Default for ChatWindow {
    fn default() -> Self {
        Self {
            name: String::new(),
            font_size: 12.0,
            alpha: 1.0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            shown: false,
            locked: false,
            docked_index: None,
            uninteractable: false,
            saved_width: None,
            saved_height: None,
            saved_point: None,
            saved_x_offset: None,
            saved_y_offset: None,
            channels: Vec::new(),
            channel_names: HashSet::new(),
            messages: Vec::new(),
        }
    }
}
impl ChatWindow {
    /// INFERRED R88g4 (native evidence pending): first-login General and Combat Log windows are shown and docked.
    pub fn for_index(index: i32, modern: bool) -> Self {
        let (alpha, r, g, b) = if modern {
            (0.25, 0., 0., 0.)
        } else {
            (1., 1., 1., 1.)
        };
        Self {
            shown: (1..=2).contains(&index),
            docked_index: (1..=2).contains(&index).then_some(index),
            alpha,
            r,
            g,
            b,
            ..Self::default()
        }
    }
}
#[derive(Default)]
pub struct Chat {
    pub joined_channels: std::collections::BTreeMap<u32, (String, bool)>,
    pub outgoing_restricted: bool,
    pub windows: HashMap<i32, ChatWindow>,
    pub colors: HashMap<String, (f32, f32, f32)>,
    pub zone_ids: HashMap<String, i32>,
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    {
        let mut sim = borrow_state_mut(lua.state_mut())?;
        if sim.profile.source_family.is_mainline_family() {
            for i in 1..=2 {
                let mut window = ChatWindow::for_index(i, true);
                window.messages = retail_defaults::default_message_groups(i);
                sim.gameplay.chat.windows.entry(i).or_insert(window);
            }
        }
    }
    lua.register_function("GetChannelList", |s| {
        let channels = borrow_state(s)?.gameplay.chat.joined_channels.clone();
        let n = channels.len();
        for (id, (name, disabled)) in channels {
            (id, name, disabled).into_stack(s)?;
        }
        Ok(n as u32 * 3)
    })?;
    crate::c_api::register_namespace(
        lua.state_mut(),
        "C_ChatInfo",
        &[
            ("AreOutgoingAddonChatMessagesRestricted", |s| {
                let v = borrow_state(s)?.gameplay.chat.outgoing_restricted;
                v.into_stack(s)
            }),
            ("CanPlayerSpeakLanguage", super::languages::can_speak),
        ],
    )?;
    lua.register_function("SetChatWindowAlpha", set_chat_window_alpha)?;
    lua.register_function("SetChatWindowSize", set_chat_window_size)?;
    lua.register_function("SetChatWindowColor", set_chat_window_color)?;
    lua.register_function("SetChatWindowLocked", set_chat_window_locked)?;
    lua.register_function(
        "SetChatWindowUninteractable",
        set_chat_window_uninteractable,
    )?;
    lua.register_function("AddChatWindowChannel", add_chat_window_channel)?;
    lua.register_function("RemoveChatWindowChannel", remove_chat_window_channel)?;
    lua.register_function("AddChatWindowMessages", add_chat_window_messages)?;
    lua.register_function("RemoveChatWindowMessages", remove_chat_window_messages)?;
    lua.register_function("ChangeChatColor", change_chat_color)?;
    lua.register_function("GetChatWindowChannels", get_chat_window_channels)?;
    lua.register_function("GetChatWindowMessages", get_chat_window_messages)?;
    lua.register_function("RedockChatWindows", redock_chat_windows)?;
    lua.register_function("ResetChatWindows", reset_chat_windows)?;
    lua.register_function("ResetChatColors", reset_chat_colors)?;
    lua.register_function("GetChatWindowInfo", get_chat_window_info)?;
    lua.register_function("SetChatWindowName", set_chat_window_name)?;
    lua.register_function("SetChatWindowShown", set_chat_window_shown)?;
    lua.register_function("SetChatWindowDocked", set_chat_window_docked)?;
    lua.register_function(
        "GetChatWindowSavedDimensions",
        get_chat_window_saved_dimensions,
    )?;
    lua.register_function(
        "SetChatWindowSavedDimensions",
        set_chat_window_saved_dimensions,
    )?;
    lua.register_function("GetChatWindowSavedPosition", get_chat_window_saved_position)?;
    lua.register_function("SetChatWindowSavedPosition", set_chat_window_saved_position)?;
    Ok(())
}
fn stack_i32(state: &mut LuaState, index: i32) -> Option<i32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    }
}

fn stack_f32(state: &mut LuaState, index: i32) -> Option<f32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as f32),
        _ => None,
    }
}

fn required_string(state: &mut LuaState, index: i32) -> Option<String> {
    Option::<String>::from_stack(state, index)
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
}

fn stack_truthy(state: &mut LuaState, index: i32, default: bool) -> bool {
    match stack_val(state, index) {
        Val::Nil => default,
        Val::Bool(b) => b,
        Val::Num(n) => n != 0.0,
        _ => true,
    }
}

fn window_entry<'a>(
    state: &'a mut LuaState,
    index: i32,
) -> LuaResult<std::cell::RefMut<'a, crate::lua_api::SimState>> {
    let mut st = borrow_state_mut(state)?;
    let modern = st.profile.source_family.is_mainline_family();
    st.gameplay
        .chat
        .windows
        .entry(index)
        .or_insert_with(|| ChatWindow::for_index(index, modern));
    Ok(st)
}

fn set_chat_window_alpha(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let alpha = stack_f32(state, 2).unwrap_or(1.0).clamp(0.0, 1.0);
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.alpha = alpha;
    }
    Ok(0)
}

fn set_chat_window_size(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let font_size = stack_f32(state, 2).unwrap_or(12.0).max(1.0);
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.font_size = font_size;
    }
    Ok(0)
}

fn set_chat_window_color(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let r = stack_f32(state, 2).unwrap_or(1.0).clamp(0.0, 1.0);
    let g = stack_f32(state, 3).unwrap_or(1.0).clamp(0.0, 1.0);
    let b = stack_f32(state, 4).unwrap_or(1.0).clamp(0.0, 1.0);
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.r = r;
        w.g = g;
        w.b = b;
    }
    Ok(0)
}

fn set_chat_window_locked(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let locked = stack_truthy(state, 2, true);
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.locked = locked;
    }
    Ok(0)
}

fn set_chat_window_uninteractable(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let uninteractable = stack_truthy(state, 2, true);
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.uninteractable = uninteractable;
    }
    Ok(0)
}

fn add_chat_window_channel(state: &mut LuaState) -> LuaResult<u32> {
    let (Some(index), Some(channel)) = (stack_i32(state, 1), required_string(state, 2)) else {
        return Ok(0);
    };
    let mut st = window_entry(state, index)?;
    let zone_channel = window_channel_zone_id(&st, &channel);
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        let is_new_channel = w.channel_names.insert(channel.clone());
        if is_new_channel {
            w.channels.push(channel);
        }
    }
    drop(st);
    // The original ChatFrame:AddChannel stores this return in zoneChannelList.
    state.push(zone_channel.map(Val::Num).unwrap_or(Val::Nil));
    Ok(1)
}

fn remove_chat_window_channel(state: &mut LuaState) -> LuaResult<u32> {
    let (Some(index), Some(channel)) = (stack_i32(state, 1), required_string(state, 2)) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(window) = sim.gameplay.chat.windows.get_mut(&index) {
        window.channel_names.remove(&channel);
        window.channels.retain(|name| name != &channel);
    }
    Ok(0)
}

fn add_chat_window_messages(state: &mut LuaState) -> LuaResult<u32> {
    let (Some(index), Some(group)) = (stack_i32(state, 1), required_string(state, 2)) else {
        return Ok(0);
    };
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index)
        && !w.messages.iter().any(|message| message == &group)
    {
        w.messages.push(group);
    }
    Ok(0)
}

fn remove_chat_window_messages(state: &mut LuaState) -> LuaResult<u32> {
    let (Some(index), Some(group)) = (stack_i32(state, 1), required_string(state, 2)) else {
        return Ok(0);
    };
    let mut st = window_entry(state, index)?;
    if let Some(w) = st.gameplay.chat.windows.get_mut(&index) {
        w.messages.retain(|message| message != &group);
    }
    Ok(0)
}

fn change_chat_color(state: &mut LuaState) -> LuaResult<u32> {
    let Some(channel) = required_string(state, 1) else {
        return Ok(0);
    };
    let r = stack_f32(state, 2).unwrap_or(1.0).clamp(0.0, 1.0);
    let g = stack_f32(state, 3).unwrap_or(1.0).clamp(0.0, 1.0);
    let b = stack_f32(state, 4).unwrap_or(1.0).clamp(0.0, 1.0);
    let mut st = borrow_state_mut(state)?;
    st.gameplay
        .chat
        .colors
        .insert(channel.to_uppercase(), (r, g, b));
    Ok(0)
}

fn set_chat_window_name(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let Some(name) = Option::<String>::from_stack(state, 2).ok().flatten() else {
        return Ok(0);
    };
    window_entry(state, index)?
        .gameplay
        .chat
        .windows
        .get_mut(&index)
        .unwrap()
        .name = name;
    Ok(0)
}

fn set_chat_window_shown(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let shown = matches!(stack_val(state, 2), Val::Bool(true));
    window_entry(state, index)?
        .gameplay
        .chat
        .windows
        .get_mut(&index)
        .unwrap()
        .shown = shown;
    Ok(0)
}

fn set_chat_window_docked(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let docked_index = stack_i32(state, 2);
    window_entry(state, index)?
        .gameplay
        .chat
        .windows
        .get_mut(&index)
        .unwrap()
        .docked_index = docked_index;
    Ok(0)
}

fn set_chat_window_saved_dimensions(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let width = stack_f32(state, 2);
    let height = stack_f32(state, 3);
    let mut sim = window_entry(state, index)?;
    let window = sim.gameplay.chat.windows.get_mut(&index).unwrap();
    window.saved_width = width;
    window.saved_height = height;
    Ok(0)
}

fn get_chat_window_saved_dimensions(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        state.push(Val::Nil);
        state.push(Val::Nil);
        return Ok(2);
    };
    let (width, height) = {
        let sim = borrow_state_mut(state)?;
        let window = sim.gameplay.chat.windows.get(&index);
        (
            window.and_then(|value| value.saved_width),
            window.and_then(|value| value.saved_height),
        )
    };
    state.push(width.map_or(Val::Nil, |n| Val::Num(n.into())));
    state.push(height.map_or(Val::Nil, |n| Val::Num(n.into())));
    Ok(2)
}

fn set_chat_window_saved_position(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let point = Option::<String>::from_stack(state, 2).ok().flatten();
    let x_offset = stack_f32(state, 3);
    let y_offset = stack_f32(state, 4);
    let mut sim = window_entry(state, index)?;
    let window = sim.gameplay.chat.windows.get_mut(&index).unwrap();
    window.saved_point = point;
    window.saved_x_offset = x_offset;
    window.saved_y_offset = y_offset;
    Ok(0)
}

fn get_chat_window_saved_position(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        state.push(Val::Nil);
        state.push(Val::Nil);
        state.push(Val::Nil);
        return Ok(3);
    };
    let (point, x_offset, y_offset) = {
        let sim = borrow_state_mut(state)?;
        let window = sim.gameplay.chat.windows.get(&index);
        (
            window.and_then(|value| value.saved_point.clone()),
            window.and_then(|value| value.saved_x_offset),
            window.and_then(|value| value.saved_y_offset),
        )
    };
    let point_value = point.map_or(Val::Nil, |value| create_string(state, &value));
    state.push(point_value);
    state.push(x_offset.map_or(Val::Nil, |n| Val::Num(n.into())));
    state.push(y_offset.map_or(Val::Nil, |n| Val::Num(n.into())));
    Ok(3)
}

fn get_chat_window_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(1);
    let window = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .chat
            .windows
            .get(&index)
            .cloned()
            .unwrap_or_else(|| {
                ChatWindow::for_index(index, sim.profile.source_family.is_mainline_family())
            })
    };
    let name = create_string(state, &window.name);
    state.push(name);
    for value in [window.font_size, window.r, window.g, window.b, window.alpha] {
        state.push(Val::Num(value.into()));
    }
    state.push(Val::Bool(window.shown));
    state.push(Val::Bool(window.locked));
    state.push(
        window
            .docked_index
            .map_or(Val::Nil, |index| Val::Num(index.into())),
    );
    state.push(Val::Bool(window.uninteractable));
    Ok(10)
}

fn get_chat_window_channels(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let channels = {
        let sim = borrow_state(state)?;
        chat_window_channel_rows(&sim, index)
    };
    let count = 2 * channels.len();
    state.ensure_stack(state.top + count);
    for (name, zone_id) in channels {
        let name = create_string(state, &name);
        state.push(name);
        state.push(Val::Num(zone_id));
    }
    Ok(count as u32)
}

fn chat_window_channel_rows(sim: &crate::lua_api::SimState, index: i32) -> Vec<(String, f64)> {
    let Some(window) = sim.gameplay.chat.windows.get(&index) else {
        return Vec::new();
    };
    window
        .channels
        .iter()
        .map(|name| {
            let zone_id = window_channel_zone_id(sim, name).unwrap_or(0.0);
            (name.clone(), zone_id)
        })
        .collect()
}

fn window_channel_zone_id(sim: &crate::SimState, name: &str) -> Option<f64> {
    sim.gameplay.chat.zone_ids.get(name).copied().map(f64::from)
}

fn get_chat_window_messages(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let messages = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .chat
            .windows
            .get(&index)
            .map(|window| window.messages.clone())
            .unwrap_or_default()
    };
    let count = messages.len() as u32;
    for group in messages {
        let value = create_string(state, &group);
        state.push(value);
    }
    Ok(count)
}

fn reset_chat_windows(state: &mut LuaState) -> LuaResult<u32> {
    let size = f32::from_stack(state, 1)?;
    let names = reset_window_names(state)?;
    {
        let mut sim = borrow_state_mut(state)?;
        restore_window_records(&mut sim, names, size);
        retail_defaults::restore_routing(&mut sim);
        if sim.profile.source_family == crate::SourceFamily::Mainline {
            retail_defaults::restore_palette(&mut sim);
        } else {
            sim.gameplay.chat.colors.clear();
        }
    }
    crate::lua_api::frame::event(state, "UPDATE_CHAT_WINDOWS", &[])?;
    Ok(0)
}

fn reset_window_names(state: &mut LuaState) -> LuaResult<Vec<String>> {
    let speech_enabled = borrow_state(state)?
        .world
        .cvars
        .get("speechToText")
        .map(String::as_str)
        == Some("1");
    let voice_enabled = {
        let sim = borrow_state(state)?;
        (speech_enabled && sim.gameplay.voice.transcribing) || sim.gameplay.voice.speak_for_me
    };
    let keys = if voice_enabled {
        &["GENERAL", "COMBAT_LOG", "VOICE"][..]
    } else {
        &["GENERAL", "COMBAT_LOG"][..]
    };
    Ok(keys
        .iter()
        .map(|key| {
            let value = state.get_global_val(key);
            crate::lua_api::methods::val_to_string(state, value).unwrap_or_default()
        })
        .collect())
}

fn restore_window_records(sim: &mut crate::lua_api::SimState, names: Vec<String>, size: f32) {
    sim.gameplay.chat.windows.clear();
    for (offset, name) in names.into_iter().enumerate() {
        let index = offset as i32 + 1;
        let mut window =
            ChatWindow::for_index(index, sim.profile.source_family.is_mainline_family());
        window.name = name;
        window.font_size = size;
        window.shown = true;
        window.docked_index = Some(index);
        sim.gameplay.chat.windows.insert(index, window);
    }
}

fn redock_chat_windows(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        let modern = sim.profile.source_family.is_mainline_family();
        let main = sim
            .gameplay
            .chat
            .windows
            .entry(1)
            .or_insert_with(|| ChatWindow::for_index(1, modern));
        main.docked_index = Some(1);
        main.saved_width = Some(430.0);
        main.saved_height = Some(120.0);
        for (&index, window) in &mut sim.gameplay.chat.windows {
            if (2..=10).contains(&index) && window.shown {
                window.docked_index = Some(index);
            }
        }
    }
    crate::lua_api::frame::event(state, "UPDATE_CHAT_WINDOWS", &[])?;
    Ok(0)
}

fn reset_chat_colors(state: &mut LuaState) -> LuaResult<u32> {
    retail_defaults::restore_palette(&mut *borrow_state_mut(state)?);
    crate::lua_api::frame::event(state, "UPDATE_CHAT_WINDOWS", &[])?;
    Ok(0)
}
