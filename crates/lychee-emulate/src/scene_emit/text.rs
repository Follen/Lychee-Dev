// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (sim-render/inline_markup, wow_markup and iced_app text widget renderers, GPL-3.0-only).
use super::{Lookup, rgba, scissor};
use crate::layout::char_to_byte_index;
use crate::{
    scene::{FocusedEditBoxOverlay, TextColorSpan},
    widget::{Frame, TextOutline, WidgetType},
    *,
};

fn text_run(f: &Frame, rect: UiRect, clip: [i32; 4], before_run: usize) -> TextDrawRun {
    TextDrawRun {
        frame_id: f.id,
        rect,
        scissor_rect: clip,
        before_run,
        text: String::new(),
        font_key: f.font.clone().unwrap_or_else(|| "default".into()),
        font_height: (f.font_size * f.effective_scale * f.text_scale as f32).max(1.),
        line_spacing: f.text_line_spacing * f.effective_scale,
        color: rgba(f.text_color, f.effective_alpha),
        color_spans: vec![],
        shadow_color: rgba(f.shadow_color, f.effective_alpha),
        shadow_offset: [
            f.shadow_offset.0 * f.effective_scale,
            -f.shadow_offset.1 * f.effective_scale,
        ],
        justify_h: f.justify_h.as_h_str().into(),
        justify_v: f.justify_v.as_v_str().into(),
        outline: match f.font_outline {
            TextOutline::None => FontOutlineMode::None,
            TextOutline::Outline => FontOutlineMode::Outline,
            TextOutline::ThickOutline => FontOutlineMode::ThickOutline,
        },
        monochrome: false,
        word_wrap: f.word_wrap
            && (f.widget_type != WidgetType::FontString || f.text_width_is_constrained()),
        inline_icons: vec![],
    }
}

fn icon(
    s: &SimState,
    body: &str,
    atlas: bool,
    font: f32,
    scale: f32,
    index: u32,
    lookup: &mut Lookup<'_>,
) -> Option<SceneInlineIcon> {
    let mut parts = body.trim_start_matches(':').split(':');
    let path = parts.next()?.trim();
    if path.is_empty() {
        return None;
    }
    let mut numbers = parts.map(|p| p.parse::<f32>().unwrap_or(0.));
    let h = numbers.next().unwrap_or(0.);
    let w = numbers.next();
    let height = if h > 0. { h * scale } else { font };
    let width = match w {
        Some(w) if w > 0. && h <= 0. => w * height,
        Some(w) if w > 0. => w * scale,
        Some(_) => font,
        None => height,
    };
    let mut uv_rect = [0., 0., 1., 1.];
    let texture_srv_id = if atlas {
        if let DataLookup::Found { value, .. } = s.data_provider.atlas_by_name(path) {
            uv_rect = [
                value.left_tex_coord,
                value.top_tex_coord,
                value.right_tex_coord,
                value.bottom_tex_coord,
            ];
            if value.file.is_empty() {
                lookup.resolve(&format!("filedataid:{}", value.file_data_id))
            } else {
                lookup.resolve(&value.file)
            }
        } else {
            lookup.resolve(&format!("atlas:{path}"))
        }
    } else {
        let mut n = numbers.skip(2);
        if let (Some(tw), Some(th), Some(l), Some(r), Some(t), Some(b)) =
            (n.next(), n.next(), n.next(), n.next(), n.next(), n.next())
            && tw > 0.
            && th > 0.
        {
            uv_rect = [l / tw, t / th, r / tw, b / th];
        }
        lookup.resolve(path)
    }?;
    Some(SceneInlineIcon {
        utf16_index: index,
        width,
        height,
        uv_rect,
        texture_srv_id,
    })
}

fn markup(s: &SimState, raw: &str, run: &mut TextDrawRun, scale: f32, lookup: &mut Lookup<'_>) {
    parse_markup(s, raw, run, scale, lookup, usize::MAX);
}

// Translate an editing position in the source to a UTF-8 position in the displayed text.
// Formatting escapes have zero width and each complete inline image occupies one slot.
fn parse_markup(
    s: &SimState,
    mut raw: &str,
    run: &mut TextDrawRun,
    scale: f32,
    lookup: &mut Lookup<'_>,
    source_cursor: usize,
) -> usize {
    let source_len = raw.len();
    let mut rendered_cursor = None;
    let mut index = 0;
    let mut active = None;
    let close = |active: &mut Option<(u32, [f32; 4])>, end: u32, run: &mut TextDrawRun| {
        if let Some((start, color)) = active.take()
            && start < end
        {
            run.color_spans.push(TextColorSpan {
                start,
                length: end - start,
                color,
            });
        }
    };
    while !raw.is_empty() {
        let plain = raw.find('|').unwrap_or(raw.len());
        let offset = source_len - raw.len();
        if rendered_cursor.is_none() && source_cursor <= offset + plain {
            rendered_cursor = Some(run.text.len() + source_cursor.saturating_sub(offset));
        }
        run.text.push_str(&raw[..plain]);
        index += raw[..plain].encode_utf16().count() as u32;
        raw = &raw[plain..];
        if raw.is_empty() {
            break;
        }
        match raw.as_bytes().get(1) {
            Some(b'c')
                if raw
                    .get(2..10)
                    .is_some_and(|v| v.bytes().all(|b| b.is_ascii_hexdigit())) =>
            {
                close(&mut active, index, run);
                let argb = u32::from_str_radix(&raw[2..10], 16).unwrap().to_be_bytes();
                active = Some((
                    index,
                    [
                        argb[1] as f32 / 255.,
                        argb[2] as f32 / 255.,
                        argb[3] as f32 / 255.,
                        run.color[3] * argb[0] as f32 / 255.,
                    ],
                ));
                raw = &raw[10..];
                continue;
            }
            Some(b'r') => {
                close(&mut active, index, run);
                raw = &raw[2..];
                continue;
            }
            Some(b'T' | b'A') => {
                let atlas = raw.as_bytes()[1] == b'A';
                if let Some(end) = raw[2..].find(if atlas { "|a" } else { "|t" }) {
                    if let Some(ic) = icon(
                        s,
                        &raw[2..2 + end],
                        atlas,
                        run.font_height,
                        scale,
                        index,
                        lookup,
                    ) {
                        run.inline_icons.push(ic);
                    }
                    run.text.push('\u{fffc}');
                    index += 1;
                    raw = &raw[end + 4..];
                    continue;
                }
            }
            Some(b'|') => {
                raw = &raw[1..];
            }
            Some(b'n') => {
                run.text.push('\n');
                index += 1;
                raw = &raw[2..];
                continue;
            }
            _ => {}
        }
        run.text.push('|');
        index += 1;
        raw = &raw[1..];
    }
    close(&mut active, index, run);
    rendered_cursor.unwrap_or(run.text.len())
}
pub(crate) fn edit_content(f: &Frame, rect: UiRect) -> UiRect {
    let (l, r, t, b) = f.editbox_text_insets;
    let k = f.effective_scale;
    let l = if l > 0. { l * k } else { 4. };
    let r = if r > 0. { r * k } else { 4. };
    UiRect::new(
        rect.x + l,
        rect.y + t * k,
        (rect.width - l - r).max(0.),
        (rect.height - (t + b) * k).max(0.),
    )
}

pub(crate) fn edit_caret(
    s: &SimState,
    f: &Frame,
    rect: UiRect,
    text: &str,
    cursor: usize,
) -> UiRect {
    let source_cursor = char_to_byte_index(text, cursor);
    let mut formatted;
    let (text, byte_cursor) = if text.contains('|') {
        formatted = text_run(f, rect, scissor(rect), 0);
        let pos = parse_markup(
            s,
            text,
            &mut formatted,
            f.effective_scale,
            &mut |_: &str| None,
            source_cursor,
        );
        (formatted.text.as_str(), pos)
    } else {
        (text, source_cursor)
    };
    let req = TextMeasureRequest {
        text,
        font_key: f.font.as_deref().unwrap_or("default"),
        font_height: (f.font_size * f.effective_scale * f.text_scale as f32).max(1.),
        line_spacing: f.text_line_spacing * f.effective_scale,
        justify_h: f.justify_h,
        max_width: Some(rect.width),
        word_wrap: f.editbox_multi_line && f.word_wrap,
    };
    let metrics = s.text_measurer.measure(&req);
    let mut caret = s.text_measurer.caret(&req, byte_cursor);
    let y = rect.height - metrics.height;
    caret.x += rect.x.round();
    caret.y += (rect.y
        + match f.justify_v.as_v_str() {
            "MIDDLE" => y / 2.,
            "BOTTOM" => y,
            _ => 0.,
        })
    .round();
    caret
}
fn bounded_clip(rect: UiRect, clip: [i32; 4]) -> [i32; 4] {
    let r = scissor(rect);
    [
        clip[0].max(r[0]),
        clip[1].max(r[1]),
        clip[2].min(r[2]),
        clip[3].min(r[3]),
    ]
}
pub(super) fn emit(
    s: &SimState,
    f: &Frame,
    rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) -> Option<FocusedEditBoxOverlay> {
    let mut run = text_run(f, rect, clip, list.runs.len());
    match f.widget_type {
        WidgetType::EditBox => {
            let (text, cursor) = f.editbox_display(s.profile.source_family);
            let displayed = text.unwrap_or_default();
            markup(s, &displayed, &mut run, f.effective_scale, lookup);
            run.rect = edit_content(f, rect);
            run.scissor_rect = bounded_clip(run.rect, clip);
            run.word_wrap &= f.editbox_multi_line;
            let overlay = f.editbox_focused.then(|| {
                let p = f.editbox_presentation.as_deref();
                let (a, b) = f
                    .editbox_highlight_range
                    .unwrap_or((f.editbox_cursor_pos, f.editbox_cursor_pos));
                FocusedEditBoxOverlay {
                    frame_id: f.id,
                    rect: run.rect,
                    scissor_rect: run.scissor_rect,
                    text: f.text.clone().unwrap_or_default(),
                    font_key: run.font_key.clone(),
                    font_height: run.font_height,
                    multi_line: f.editbox_multi_line,
                    cursor_char: f.editbox_cursor_pos.max(0) as usize,
                    highlight_start: a.max(0) as usize,
                    highlight_end: b.max(0) as usize,
                    color: run.color,
                    preedit_text: p.map_or_else(String::new, |v| v.preedit_text.clone()),
                    preedit_cursor: p.map_or(0, |v| v.preedit_cursor),
                    caret_rect: Some(edit_caret(s, f, run.rect, &displayed, cursor)),
                }
            });
            if !run.text.is_empty() {
                list.text_runs.push(run);
            }
            return overlay;
        }
        WidgetType::FontString => {
            markup(
                s,
                f.text.as_deref().unwrap_or(""),
                &mut run,
                f.effective_scale,
                lookup,
            );
            if !run.text.is_empty() {
                if let Some(tint) = f.vertex_color {
                    let tint = rgba(tint, 1.);
                    for color in std::iter::once(&mut run.color)
                        .chain(run.color_spans.iter_mut().map(|span| &mut span.color))
                    {
                        for (channel, factor) in color.iter_mut().zip(tint) {
                            *channel *= factor;
                        }
                    }
                }
                list.text_runs.push(run);
            }
        }
        WidgetType::MessageFrame => {
            let data = s.message_frames.get(&f.id)?;
            let h = (run.font_height * 1.25).max(1.);
            let rows = (rect.height / h).ceil() as usize;
            let end = data
                .messages
                .len()
                .saturating_sub(data.scroll_offset.max(0) as usize);
            let messages = &data.messages[end.saturating_sub(rows)..end];
            for (i, msg) in messages.iter().enumerate() {
                let mut row = run.clone();
                row.rect.y += if data.insert_mode == "TOP" {
                    i as f32 * h
                } else {
                    rect.height - (messages.len() - i) as f32 * h
                };
                row.rect.height = h;
                row.scissor_rect = bounded_clip(rect, clip);
                let fade = if data.fading {
                    let age = s.clock.seconds()
                        - msg.timestamp.max(data.override_fade_timestamp)
                        - data.time_visible;
                    if age <= 0. {
                        1.
                    } else {
                        (1. - age / data.fade_duration.max(0.001)).clamp(0., 1.) as f32
                    }
                } else {
                    1.
                };
                row.color = [msg.r, msg.g, msg.b, msg.a * fade * f.effective_alpha];
                if row.color[3] > 0. {
                    markup(s, &msg.text, &mut row, f.effective_scale, lookup);
                    list.text_runs.push(row);
                }
            }
        }
        WidgetType::SimpleHTML => {
            list.text_runs.extend(
                html_rows(s, f, rect, clip, list.runs.len(), lookup)
                    .into_iter()
                    .map(|(row, _)| row),
            );
        }
        WidgetType::GameTooltip => {
            let data = s.tooltips.get(&f.id)?;
            let h = run.font_height * 1.25;
            let mut y = rect.y + 6.;
            for line in &data.lines {
                for (text, (r, g, b), justify) in [
                    (Some(line.left_text.as_str()), line.left_color, "LEFT"),
                    (line.right_text.as_deref(), line.right_color, "RIGHT"),
                ] {
                    if let Some(text) = text {
                        let mut row = run.clone();
                        row.rect = UiRect::new(
                            rect.x + 8. + line.inset,
                            y,
                            rect.width - 16. - line.inset,
                            h,
                        );
                        row.color = [r, g, b, f.effective_alpha];
                        row.justify_h = justify.into();
                        row.word_wrap = line.wrap;
                        markup(s, text, &mut row, f.effective_scale, lookup);
                        list.text_runs.push(row);
                    }
                }
                y += h;
            }
        }
        _ => {}
    }
    None
}

fn html_rows(
    s: &SimState,
    f: &Frame,
    rect: UiRect,
    clip: [i32; 4],
    before_run: usize,
    lookup: &mut Lookup<'_>,
) -> Vec<(TextDrawRun, crate::lua_api::simple_html::document::Block)> {
    let mut y = rect.y;
    let mut rows = Vec::new();
    for block in
        crate::lua_api::simple_html::document::parse_document(f.text.as_deref().unwrap_or(""))
    {
        let mut row = text_run(f, rect, clip, before_run);
        let style = f
            .simple_html
            .as_ref()
            .and_then(|html| html.text_styles.get(&block.role));
        if let Some(st) = style {
            row.font_key = st.font.clone().unwrap_or(row.font_key);
            row.font_height = st.font_size * f.effective_scale;
            let (r, g, b, a) = st.text_color;
            row.color = [r, g, b, a * f.effective_alpha];
            row.justify_h.clone_from(&st.justify_h);
        }
        markup(s, &block.text, &mut row, f.effective_scale, lookup);
        let height = s
            .text_measurer
            .measure(&TextMeasureRequest {
                text: &row.text,
                font_key: &row.font_key,
                font_height: row.font_height,
                line_spacing: row.line_spacing,
                justify_h: crate::widget::TextJustify::from_wow_str(&row.justify_h),
                max_width: Some(rect.width),
                word_wrap: true,
            })
            .height;
        row.rect = UiRect::new(rect.x, y, rect.width, height);
        row.scissor_rect = bounded_clip(rect, clip);
        row.justify_v = "TOP".into();
        y += height + style.map_or(0., |st| st.spacing * f.effective_scale);
        rows.push((row, block));
    }
    rows
}

pub(crate) fn clicked_link(
    s: &SimState,
    id: u64,
    down: UiPoint,
    up: UiPoint,
) -> Option<(String, String)> {
    let f = s.widgets.get(id)?;
    if f.widget_type != WidgetType::SimpleHTML
        || f.simple_html
            .as_ref()
            .is_some_and(|d| !d.hyperlinks_enabled)
    {
        return None;
    }
    let rect = super::screen_rect(s, f);
    for (row, block) in html_rows(s, f, rect, scissor(rect), 0, &mut |_: &str| None) {
        if !row.rect.contains(down) || !row.rect.contains(up) {
            continue;
        }
        let req = TextMeasureRequest {
            text: &row.text,
            font_key: &row.font_key,
            font_height: row.font_height,
            line_spacing: row.line_spacing,
            justify_h: crate::widget::TextJustify::from_wow_str(&row.justify_h),
            max_width: Some(row.rect.width),
            word_wrap: true,
        };
        for link in block.anchors {
            let mut hit_down = false;
            let mut hit_up = false;
            // Markup can change the byte position in the displayed block.
            let mut prefix = row.clone();
            prefix.text.clear();
            prefix.color_spans.clear();
            prefix.inline_icons.clear();
            markup(
                s,
                &block.text[..link.range.start],
                &mut prefix,
                f.effective_scale,
                &mut |_: &str| None,
            );
            let start = prefix.text.len();
            prefix.text.clear();
            markup(
                s,
                &block.text[link.range],
                &mut prefix,
                f.effective_scale,
                &mut |_: &str| None,
            );
            for (offset, ch) in prefix.text.char_indices() {
                let i = start + offset;
                let a = s.text_measurer.caret(&req, i);
                let b = s.text_measurer.caret(&req, i + ch.len_utf8());
                let width = if a.y == b.y {
                    (a.x - b.x).abs()
                } else {
                    rect.width - a.x
                };
                let cell = UiRect::new(
                    row.rect.x.round() + a.x.min(if a.y == b.y { b.x } else { a.x }),
                    row.rect.y + a.y,
                    width,
                    a.height,
                );
                hit_down |= cell.contains(down);
                hit_up |= cell.contains(up);
            }
            if hit_down && hit_up {
                return Some((link.target, link.label));
            }
        }
    }
    None
}
