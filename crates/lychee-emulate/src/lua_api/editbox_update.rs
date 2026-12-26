// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/editbox_update.rs, GPL-3.0-only).
use super::{frame, sim, sim_mut};
use crate::{TextMeasureRequest, widget::editbox::EditBoxLayoutInput};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

pub(crate) fn flush(state: &mut LuaState) -> LuaResult<()> {
    let mut ids = sim(state)?.widgets.iter_editbox_ids().collect::<Vec<_>>();
    ids.sort_unstable();
    for id in ids {
        let mut s = sim_mut(state)?;
        let family = s.profile.source_family;
        let f = s.widgets.get(id).unwrap();
        let has_text_change = f
            .editbox_presentation
            .as_ref()
            .is_some_and(|p| p.has_text_change(false));
        let size = s.widgets.resolved_size(id);
        let cached = f
            .editbox_presentation
            .as_ref()
            .and_then(|p| p.input.as_ref())
            .is_some_and(|i| i.matches_frame(f, size, family));
        if cached && !has_text_change {
            continue;
        }
        let mut changed_cursor = None;
        if !cached {
            let input = EditBoxLayoutInput::from_frame(f, size, family);
            let text = input.text.as_deref().unwrap_or_default();
            let end = crate::layout::char_to_byte_index(text, input.cursor);
            let (left, top, width, _) = input.settings.content_bounds();
            let measured = s.text_measurer.measure(&TextMeasureRequest {
                text: &text[..end],
                font_key: input.font.as_deref().unwrap_or(""),
                font_height: input.settings.font_size,
                line_spacing: input.settings.spacing,
                justify_h: input.settings.justify_h,
                max_width: Some(width),
                word_wrap: input.settings.word_wrap,
                inline_icons: &[],
            });
            let last_line = text[..end].rsplit('\n').next().unwrap_or_default();
            let line = s.text_measurer.measure(&TextMeasureRequest {
                text: last_line,
                font_key: input.font.as_deref().unwrap_or(""),
                font_height: input.settings.font_size,
                line_spacing: input.settings.spacing,
                justify_h: input.settings.justify_h,
                max_width: Some(width),
                word_wrap: input.settings.word_wrap,
                inline_icons: &[],
            });
            let height = input.settings.font_size.max(1.);
            let cursor = (
                left + line.width,
                -top - (measured.height - height).max(0.),
                1.,
                height,
            );
            let pres = s
                .widgets
                .get_mut_layout(id)
                .unwrap()
                .editbox_presentation_mut();
            if pres.cursor_geometry != Some(cursor) {
                pres.cursor_geometry = Some(cursor);
                changed_cursor = Some(cursor);
            }
            pres.input = Some(input);
        }
        let changed = if has_text_change {
            s.widgets
                .get_mut_layout(id)
                .unwrap()
                .editbox_presentation_mut()
                .take_text_change(false)
        } else {
            None
        };
        drop(s);
        if let Some(user) = changed {
            frame::fire(state, id, "OnTextChanged", &[Val::Bool(user)])?;
        }
        if let Some((x, y, w, h)) = changed_cursor {
            frame::fire(
                state,
                id,
                "OnCursorChanged",
                &[x, y, w, h].map(|v| Val::Num(v.into())),
            )?;
        }
    }
    Ok(())
}
