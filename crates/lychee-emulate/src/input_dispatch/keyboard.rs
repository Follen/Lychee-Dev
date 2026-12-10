// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/key_dispatch, GPL-3.0-only).
use super::{ClipboardPort, focused};
use crate::lua_api::{
    frame,
    globals::bindings,
    methods::{self, create_string},
    sim, sim_mut,
};
use crate::{
    HostInputEvent, SourceFamily,
    layout::char_to_byte_index,
    scene_emit::enabled,
    widget::{Frame, WidgetType},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

pub(crate) fn selection(f: &Frame) -> (usize, usize) {
    let count = f.text.as_deref().unwrap_or_default().chars().count();
    let pos = f.editbox_cursor_pos;
    let (a, b) = f.editbox_highlight_range.unwrap_or((pos, pos));
    (
        (a.min(b).max(0) as usize).min(count),
        (a.max(b).max(0) as usize).min(count),
    )
}
fn replace(f: &mut Frame, range: (usize, usize), insert: &str) -> bool {
    if f.editbox_numeric && !insert.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let text = f.text.as_deref().unwrap_or_default();
    let (a, b) = (
        char_to_byte_index(text, range.0),
        char_to_byte_index(text, range.1),
    );
    let mut next = text.to_owned();
    next.replace_range(a..b, insert);
    if f.editbox_max_letters > 0 && next.chars().count() > f.editbox_max_letters as usize
        || f.editbox_max_bytes > 0 && next.len() > f.editbox_max_bytes as usize
    {
        return false;
    }
    let changed = next != text;
    f.text = Some(next);
    f.editbox_cursor_pos = (range.0 + insert.chars().count()) as i32;
    f.editbox_highlight_range = None;
    if changed {
        f.mark_editbox_text_changed(Some(true));
    }
    changed
}
pub(super) fn clear_preedit(f: &mut Frame) {
    if let Some(p) = f.editbox_presentation.as_mut() {
        p.preedit_text.clear();
        p.preedit_cursor = 0;
    }
    f.editbox_in_ime_composition_mode = false;
}
fn shortcut(f: &mut Frame, key: &str, clipboard: &mut dyn ClipboardPort) -> bool {
    let text = f.text.as_deref().unwrap_or_default();
    let (a, b) = selection(f);
    match key {
        "A" => {
            let end = text.chars().count() as i32;
            f.editbox_highlight_range = Some((0, end));
            f.editbox_cursor_pos = end;
        }
        "C" | "X" if a < b && !f.editbox_password && !f.editbox_secure_text && !f.secret_text => {
            let ok =
                clipboard.write(&text[char_to_byte_index(text, a)..char_to_byte_index(text, b)]);
            if key == "X" && ok {
                return replace(f, (a, b), "");
            }
        }
        "V" if !f.editbox_security_disable_paste => {
            if let Some(v) = clipboard.read() {
                return replace(f, (a, b), &v);
            }
        }
        _ => {}
    }
    false
}
fn edit_key(f: &mut Frame, key: &str, shift: bool, wrath: bool) -> bool {
    let n = f.text.as_deref().unwrap_or_default().chars().count();
    let pos = (f.editbox_cursor_pos.max(0) as usize).min(n);
    let (a, b) = selection(f);
    let next = match key {
        "LEFT" if !shift && a != b => a,
        "RIGHT" if !shift && a != b => b,
        "LEFT" => pos.saturating_sub(1),
        "RIGHT" => (pos + 1).min(n),
        "HOME" => 0,
        "END" => n,
        "BACKSPACE" | "DELETE" => {
            let range = if a != b {
                (a, b)
            } else if key == "BACKSPACE" {
                (pos.saturating_sub(1), pos)
            } else {
                (pos, (pos + 1).min(n))
            };
            return replace(f, range, "");
        }
        "UP" | "DOWN" if wrath => {
            if let Some(value) = f.recall_wrath_history(key == "UP") {
                return replace(f, (0, n), &value);
            }
            return false;
        }
        _ => return false,
    };
    let anchor = if pos == b { a } else { b };
    f.editbox_highlight_range = (shift && anchor != next).then_some((anchor as i32, next as i32));
    f.editbox_cursor_pos = next as i32;
    false
}
pub(super) fn dispatch(
    state: &mut LuaState,
    event: &HostInputEvent,
    clipboard: &mut dyn ClipboardPort,
) -> LuaResult<bool> {
    let mut s = sim_mut(state)?;
    if matches!(event, HostInputEvent::FocusLost) {
        let id = s
            .widgets
            .iter_editbox_ids()
            .find(|&id| s.widgets.get(id).is_some_and(|f| f.editbox_focused));
        drop(s);
        if let Some(id) = id {
            super::set_focus(state, id, false)?;
        }
        return Ok(id.is_some());
    }
    let Some(id) = focused(&s) else {
        drop(s);
        return dispatch_frames(state, event);
    };
    let wrath = s.profile.source_family == SourceFamily::WrathTitan;
    let f = s.widgets.get_mut(id).unwrap();
    if f.forbidden || f.is_fully_locked_down() {
        return Ok(false);
    }
    let mut changed = false;
    let (script, arg) = match event {
        HostInputEvent::ImePreedit { text, cursor } => {
            let p = f.editbox_presentation_mut();
            p.preedit_text.clone_from(text);
            p.preedit_cursor = (*cursor).min(text.chars().count());
            f.editbox_in_ime_composition_mode = true;
            return Ok(true);
        }
        HostInputEvent::ImeCancel => {
            clear_preedit(f);
            return Ok(true);
        }
        HostInputEvent::CharInput { text } | HostInputEvent::ImeCommit { text } => {
            changed = replace(f, selection(f), text);
            clear_preedit(f);
            ("OnChar", Some(text.as_str()))
        }
        HostInputEvent::KeyDown {
            key, shift, ctrl, ..
        } => {
            let token = key.to_ascii_uppercase();
            changed = if *ctrl {
                shortcut(f, &token, clipboard)
            } else {
                edit_key(f, &token, *shift, wrath)
            };
            ("OnKeyDown", Some(key.as_str()))
        }
        HostInputEvent::KeyUp { key, .. } => ("OnKeyUp", Some(key.as_str())),
        _ => return Ok(false),
    };
    drop(s);
    if changed {
        crate::lua_api::editbox_update::flush(state)?;
    }
    if let Some(arg) = arg {
        let val = create_string(state, arg);
        frame::fire(state, id, script, &[val])?;
        if script == "OnKeyDown" {
            if arg.eq_ignore_ascii_case("TAB") {
                frame::fire(state, id, "OnTabPressed", &[])?;
                crate::lua_api::editbox_update::flush(state)?;
            }
            if arg.eq_ignore_ascii_case("ENTER") {
                frame::fire(state, id, "OnEnterPressed", &[])?
            }
            if arg.eq_ignore_ascii_case("ESCAPE") {
                frame::fire(state, id, "OnEscapePressed", &[])?
            }
        }
    } else {
        frame::fire(state, id, script, &[])?;
    }
    Ok(true)
}
fn dispatch_frames(state: &mut LuaState, event: &HostInputEvent) -> LuaResult<bool> {
    let (key, shift, ctrl, alt) = match event {
        HostInputEvent::KeyDown {
            key,
            shift,
            ctrl,
            alt,
        }
        | HostInputEvent::KeyUp {
            key,
            shift,
            ctrl,
            alt,
        } => (key, *shift, *ctrl, *alt),
        _ => return Ok(false),
    };
    let down = matches!(event, HostInputEvent::KeyDown { .. });
    let script = if down { "OnKeyDown" } else { "OnKeyUp" };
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
        let s = sim(state)?;
        if s.widgets
            .get(id)
            .is_some_and(|f| f.keyboard_enabled && !f.propagate_keyboard_input)
            || focused(&s).is_some()
        {
            return Ok(true);
        }
    }
    let chord = bindings::format_chord(key, shift, ctrl, alt);
    let action = bindings::resolve_binding(&*sim(state)?, &chord);
    let Some(action) = action.as_deref() else {
        return if down && key == "/" && !ctrl && !alt {
            ui_binding(state, "binding", "/")
        } else {
            Ok(false)
        };
    };
    if let Some(target) = action.strip_prefix("CLICK ") {
        let (name, button) = target.split_once(':').unwrap_or((target, "LeftButton"));
        return click_binding(state, name, button, down);
    }
    if let Some(name) = action_button(action) {
        return click_binding(state, &name, "LeftButton", down);
    }
    if !down {
        return Ok(false);
    }
    let handler = match action {
        "TOGGLEGAMEMENU" => return ui_binding(state, "escape", ""),
        "OPENCHAT" => "ENTER",
        "OPENCHATSLASH" => "OPENCHATSLASH",
        "TOGGLEBACKPACK" => "ToggleBackpack",
        "OPENALLBAGS" => "ToggleAllBags",
        "TOGGLECHARACTER0" => "ToggleCharacter",
        "TOGGLESPELLBOOK" => "ToggleSpellBook",
        "TOGGLETALENTS" => "ToggleTalentFrame",
        "TOGGLEWORLDMAP" => "ToggleWorldMap",
        "TOGGLEQUESTLOG" => "ToggleQuestLog",
        _ => return Ok(false),
    };
    ui_binding(state, "binding", handler)
}

fn action_button(action: &str) -> Option<String> {
    let (bar, slot) = action.rsplit_once("BUTTON")?;
    let name = match bar {
        "ACTION" | "BONUSACTION" => "ActionButton",
        "MULTIACTIONBAR1" => "MultiBarBottomLeftButton",
        "MULTIACTIONBAR2" => "MultiBarBottomRightButton",
        "MULTIACTIONBAR3" => "MultiBarRightButton",
        "MULTIACTIONBAR4" => "MultiBarLeftButton",
        _ => return None,
    };
    match slot {
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10" | "11" | "12" => {
            Some(format!("{name}{slot}"))
        }
        _ => None,
    }
}

fn click_binding(state: &mut LuaState, name: &str, button: &str, down: bool) -> LuaResult<bool> {
    let s = sim(state)?;
    let Some(f) = s.widgets.get_by_name(name) else {
        return Ok(false);
    };
    if !matches!(f.widget_type, WidgetType::Button | WidgetType::CheckButton)
        || !enabled(f)
        || f.forbidden
        || f.is_fully_locked_down()
    {
        return Ok(false);
    }
    let on_down = s
        .cvars
        .get(&s.world, &*s.data_provider, "ActionButtonUseKeyDown")
        .is_none_or(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    if down != on_down {
        return Ok(false);
    }
    let edge = if down { "Down" } else { "Up" };
    let specific = format!("{button}{edge}");
    let any = format!("Any{edge}");
    if !f
        .registered_click_buttons
        .iter()
        .any(|mask| mask.eq_ignore_ascii_case(&specific) || mask.eq_ignore_ascii_case(&any))
    {
        return Ok(false);
    }
    let id = f.id;
    drop(s);
    let object = frame::reference(state, id);
    let invoke = methods::registry_get(state, "frame.xml");
    let call = create_string(state, "call");
    let click = create_string(state, "Click");
    let button = create_string(state, button);
    methods::call_function_state(
        state,
        invoke,
        &[call, object, click, button, Val::Bool(down)],
    )?;
    Ok(true)
}

fn ui_binding(state: &mut LuaState, op: &str, arg: &str) -> LuaResult<bool> {
    let invoke = methods::registry_get(state, "frame.xml");
    let op = create_string(state, op);
    let arg = create_string(state, arg);
    Ok(matches!(
        methods::call_function_state(state, invoke, &[op, arg])?,
        Val::Bool(true)
    ))
}
