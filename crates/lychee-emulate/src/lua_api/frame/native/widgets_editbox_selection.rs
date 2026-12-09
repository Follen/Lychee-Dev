// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/editbox/selection.rs, GPL-3.0-only).
use super::*;

pub(super) fn highlight_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let start = super::widgets_shared::val_to_f64(stack_val(state, 2)) as i32;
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
            super::widgets_editbox::char_offset(text, start) as i32,
            super::widgets_editbox::char_offset(text, end) as i32,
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
