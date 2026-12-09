// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/message_frame/add.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::message_frame::Message;

pub(super) fn backfill_message(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text = match super::widgets_shared::opt_string(state, 2) {
        Some(t) => t,
        None => return Ok(0),
    };
    let r = super::widgets_shared::opt_f32(state, 3).unwrap_or(1.0);
    let g = super::widgets_shared::opt_f32(state, 4).unwrap_or(1.0);
    let b = super::widgets_shared::opt_f32(state, 5).unwrap_or(1.0);
    let a = super::widgets_shared::opt_f32(state, 6).unwrap_or(1.0);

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
        r: super::widgets_shared::opt_f32(state, 3).unwrap_or(1.0),
        g: super::widgets_shared::opt_f32(state, 4).unwrap_or(1.0),
        b: super::widgets_shared::opt_f32(state, 5).unwrap_or(1.0),
        a: super::widgets_shared::opt_f32(state, 6).unwrap_or(1.0),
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
