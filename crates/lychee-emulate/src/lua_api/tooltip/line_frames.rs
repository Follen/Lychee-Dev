// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/tooltip/line_frames.rs, GPL-3.0-only).
use super::super::{frame, sim, sim_mut};
use crate::widget::Color;
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

pub(super) fn get(state: &mut LuaState, owner: u64, index: u32, right: bool) -> LuaResult<Val> {
    let Some(row) = index.checked_sub(1).map(|r| r as usize) else {
        return Ok(Val::Nil);
    };
    let s = sim(state)?;
    let Some(t) = s.tooltips.get(&owner) else {
        return Ok(Val::Nil);
    };
    let Some(line) = t.lines.get(row) else {
        return Ok(Val::Nil);
    };
    let (text, (r, g, b)) = if right {
        (line.right_text.clone(), line.right_color)
    } else {
        (Some(line.left_text.clone()), line.left_color)
    };
    let cache = if right {
        &t.right_line_ids
    } else {
        &t.left_line_ids
    };
    let name = s
        .widgets
        .get(owner)
        .and_then(|w| w.name.as_ref())
        .map(|name| format!("{name}Text{}{index}", if right { "Right" } else { "Left" }));
    let existing = t
        .font_string_pairs
        .get(row)
        .map(|(l, r)| if right { *r } else { *l })
        .or_else(|| {
            cache
                .get(row)
                .copied()
                .filter(|id| s.widgets.get(*id).is_some())
        })
        .or_else(|| {
            let id = s.widgets.get_id_by_name(name.as_deref()?)?;
            s.widgets
                .get(id)
                .filter(|f| {
                    f.parent_id == Some(owner)
                        && f.widget_type == crate::widget::WidgetType::FontString
                })
                .map(|_| id)
        });
    drop(s);
    let id = match existing {
        Some(id) => id,
        None => frame::allocate(state, "FontString", name, Some(owner))?.0,
    };
    let mut s = sim_mut(state)?;
    let data = s.tooltips.get_mut(&owner).unwrap();
    let cache = if right {
        &mut data.right_line_ids
    } else {
        &mut data.left_line_ids
    };
    if row >= cache.len() {
        cache.resize(row + 1, 0);
    }
    cache[row] = id;
    let has_text = text.is_some();
    if let Some(widget) = s.widgets.get_mut_visual(id) {
        widget.text = text;
        widget.text_color = Color::rgb(r, g, b);
    }
    s.widgets.set_visible(id, has_text);
    drop(s);
    Ok(frame::reference(state, id))
}
