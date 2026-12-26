// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/text/simple_html.rs, GPL-3.0-only).
pub mod document;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{
    borrow_state, borrow_state_mut, create_string, create_table, table_set, table_set_num,
};
use crate::lua_api::simple_html::document::parse_document;
use crate::widget::WidgetType;
use crate::widget::types::simple_html::{SimpleHtmlData, TextStyle};
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::Val;
use lychee_lua_vm::vm::state::LuaState;
use std::collections::HashMap;

#[derive(Clone)]
struct SimpleHtmlTextDataSnapshot {
    hyperlink_format: String,
    hyperlinks_enabled: bool,
    text_styles: HashMap<String, TextStyle>,
    default_alignment: String,
}

pub(crate) fn is_simple_html_frame(state: &LuaState, id: u64) -> bool {
    borrow_state(state)
        .ok()
        .and_then(|sim| {
            sim.widgets
                .get(id)
                .map(|frame| frame.widget_type == WidgetType::SimpleHTML)
        })
        .unwrap_or(false)
}

pub(crate) fn with_simple_html_data_mut<R>(
    state: &mut LuaState,
    id: u64,
    f: impl FnOnce(&mut SimpleHtmlData) -> R,
) -> Option<R> {
    if !is_simple_html_frame(state, id) {
        return None;
    }
    let mut sim = borrow_state_mut(state).ok()?;
    let frame = sim.widgets.get_mut_visual(id)?;
    let data = frame.simple_html.get_or_insert_with(Default::default);
    Some(f(data))
}

pub(crate) fn measure_document_height(state: &LuaState, id: u64) -> f32 {
    let Ok(sim) = borrow_state(state) else {
        return 0.;
    };
    let Some(frame) = sim.widgets.get(id) else {
        return 0.;
    };
    let width = sim.widgets.resolved_size(id).0;
    let text = frame.text.as_deref().unwrap_or_default();
    parse_document(text)
        .iter()
        .map(|block| {
            let style = frame
                .simple_html
                .as_ref()
                .and_then(|h| h.text_styles.get(&block.role));
            let font_height = style.map_or(frame.font_size, |s| s.font_size).max(1.);
            let (stripped, icons) = crate::scene_emit::text::strip_for_measure(
                &block.text,
                font_height,
                frame.effective_scale.max(f32::EPSILON),
            );
            let metrics = sim.text_measurer.measure(&crate::TextMeasureRequest {
                text: &stripped,
                font_key: style
                    .and_then(|s| s.font.as_deref())
                    .or(frame.font.as_deref())
                    .unwrap_or_default(),
                font_height,
                line_spacing: frame.text_line_spacing,
                justify_h: frame.justify_h,
                max_width: (width > 0.).then_some(width),
                word_wrap: true,
                inline_icons: &icons,
            });
            metrics.height + style.map_or(0., |s| s.spacing)
        })
        .sum()
}

fn simple_html_style<'a>(data: &'a mut SimpleHtmlData, text_type: &str) -> &'a mut TextStyle {
    data.text_styles.entry(text_type.to_string()).or_default()
}

pub(crate) fn get_simple_html_font(
    state: &mut LuaState,
    id: u64,
    text_type: String,
) -> Option<(String, f32, String)> {
    with_simple_html_data_mut(state, id, |data| {
        let style = simple_html_style(data, &text_type);
        let font = style
            .font
            .clone()
            .unwrap_or_else(|| "Fonts\\FRIZQT__.TTF".to_string());
        let flags = style.font_object.clone().unwrap_or_default();
        (font, style.font_size, flags)
    })
}

pub(crate) fn set_simple_html_font(
    state: &mut LuaState,
    id: u64,
    text_type: String,
    font: Option<String>,
    size: Option<f32>,
    flags: Option<String>,
) {
    let _ = with_simple_html_data_mut(state, id, |data| {
        let style = simple_html_style(data, &text_type);
        if let Some(font) = font {
            style.font = Some(font);
        }
        if let Some(size) = size {
            style.font_size = size;
        }
        if let Some(flags) = flags {
            style.font_object = Some(flags);
        }
    });
}

pub(crate) fn get_simple_html_text_color(
    state: &mut LuaState,
    id: u64,
    text_type: String,
) -> Option<(f32, f32, f32, f32)> {
    with_simple_html_data_mut(state, id, |data| {
        simple_html_style(data, &text_type).text_color
    })
}

pub(crate) fn set_simple_html_text_color(
    state: &mut LuaState,
    id: u64,
    text_type: String,
    color: (f32, f32, f32, f32),
) {
    let _ = with_simple_html_data_mut(state, id, |data| {
        simple_html_style(data, &text_type).text_color = color;
    });
}

pub(crate) fn build_simple_html_text_data(
    state: &mut LuaState,
    id: u64,
    text: Option<String>,
) -> Val {
    let Some(snapshot) = capture_simple_html_text_data(state, id) else {
        return Val::Nil;
    };

    build_simple_html_text_data_table(state, &snapshot, text)
}

fn build_simple_html_text_data_table(
    state: &mut LuaState,
    snapshot: &SimpleHtmlTextDataSnapshot,
    text: Option<String>,
) -> Val {
    let table = create_table(state);
    write_simple_html_text_data_fields(state, table, snapshot, text.as_deref());
    write_simple_html_content_nodes(state, table, snapshot, text.as_deref().unwrap_or_default());
    let styles = build_simple_html_text_styles_table(state, &snapshot.text_styles);
    table_set(state, table, "textStyles", styles);
    table
}

fn capture_simple_html_text_data(
    state: &mut LuaState,
    id: u64,
) -> Option<SimpleHtmlTextDataSnapshot> {
    let default_alignment = borrow_state(state)
        .ok()?
        .widgets
        .get(id)?
        .justify_h
        .as_h_str()
        .to_string();
    with_simple_html_data_mut(state, id, |data| SimpleHtmlTextDataSnapshot {
        hyperlink_format: data.hyperlink_format.clone(),
        hyperlinks_enabled: data.hyperlinks_enabled,
        text_styles: data.text_styles.clone(),
        default_alignment,
    })
}

fn write_simple_html_text_data_fields(
    state: &mut LuaState,
    table: Val,
    snapshot: &SimpleHtmlTextDataSnapshot,
    text: Option<&str>,
) {
    let hyperlink_format = create_string(state, &snapshot.hyperlink_format);
    table_set(state, table, "hyperlinkFormat", hyperlink_format);
    table_set(
        state,
        table,
        "hyperlinksEnabled",
        Val::Bool(snapshot.hyperlinks_enabled),
    );
    if let Some(text) = text {
        let text_value = create_string(state, text);
        table_set(state, table, "text", text_value);
    }
}

fn write_simple_html_content_nodes(
    state: &mut LuaState,
    table: Val,
    snapshot: &SimpleHtmlTextDataSnapshot,
    text: &str,
) {
    let Val::Table(table_ref) = table else {
        return;
    };
    for (index, block) in parse_document(text).into_iter().enumerate() {
        let node = create_table(state);
        let text_value = create_string(state, &block.text);
        let type_value = create_string(state, &block.role.to_ascii_uppercase());
        let alignment = snapshot
            .text_styles
            .get(&block.role)
            .map(|style| style.justify_h.as_str())
            .unwrap_or(&snapshot.default_alignment);
        let align_value = create_string(state, alignment);
        table_set(state, node, "text", text_value);
        table_set(state, node, "type", type_value);
        table_set(state, node, "align", align_value);
        table_set_num(state, table_ref, (index + 1) as f64, node);
    }
}

fn build_simple_html_text_styles_table(
    state: &mut LuaState,
    text_styles: &HashMap<String, TextStyle>,
) -> Val {
    let styles = create_table(state);
    for (text_type, style) in text_styles {
        let style_table = build_simple_html_style_table(state, style);
        table_set(state, styles, text_type.as_str(), style_table);
    }
    styles
}

fn build_simple_html_style_table(state: &mut LuaState, style: &TextStyle) -> Val {
    let style_table = create_table(state);
    let font_value = style
        .font
        .as_ref()
        .map(|font| create_string(state, font))
        .unwrap_or(Val::Nil);
    table_set(state, style_table, "font", font_value);
    table_set(
        state,
        style_table,
        "fontSize",
        Val::Num(style.font_size as f64),
    );
    style_table
}

pub(crate) fn method(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::methods::frame_id_from_stack(state, 1)?;
    let op = String::from_stack(state, 2)?;
    let arg = stack_val(state, 3);
    match op.as_str() {
        "GetContentHeight" => measure_document_height(state, id).into_stack(state),
        "GetTextData" => {
            let text = borrow_state(state)?
                .widgets
                .get(id)
                .and_then(|f| f.text.clone());
            let obj = build_simple_html_text_data(state, id, text);
            obj.into_stack(state)
        }
        "GetHyperlinkFormat" => {
            let v = with_simple_html_data_mut(state, id, |d| d.hyperlink_format.clone());
            v.into_stack(state)
        }
        "SetHyperlinkFormat" => {
            let format = String::from_stack(state, 3)?;
            with_simple_html_data_mut(state, id, |d| d.hyperlink_format = format);
            Ok(0)
        }
        "GetHyperlinksEnabled" => {
            let v = with_simple_html_data_mut(state, id, |d| d.hyperlinks_enabled);
            v.into_stack(state)
        }
        "SetHyperlinksEnabled" => {
            with_simple_html_data_mut(state, id, |d| {
                d.hyperlinks_enabled = !matches!(arg, Val::Nil | Val::Bool(false))
            });
            Ok(0)
        }
        "SetFont" => {
            let role = String::from_stack(state, 3)?;
            let path = String::from_stack(state, 4)?;
            let size = f32::from_stack(state, 5)?;
            let flags = Option::<String>::from_stack(state, 6)?;
            set_simple_html_font(state, id, role, Some(path), Some(size), flags);
            true.into_stack(state)
        }
        "GetFont" => {
            let role = String::from_stack(state, 3)?;
            let v = get_simple_html_font(state, id, role);
            v.map_or(Ok(0), |values| values.into_stack(state))
        }
        "SetTextColor" => {
            let role = String::from_stack(state, 3)?;
            let color = (
                f32::from_stack(state, 4)?,
                f32::from_stack(state, 5)?,
                f32::from_stack(state, 6)?,
                Option::<f32>::from_stack(state, 7)?.unwrap_or(1.),
            );
            set_simple_html_text_color(state, id, role, color);
            Ok(0)
        }
        "GetTextColor" => {
            let role = String::from_stack(state, 3)?;
            let v = get_simple_html_text_color(state, id, role);
            v.map_or(Ok(0), |values| values.into_stack(state))
        }
        _ => Err(lychee_lua_vm::runtime_error("invalid SimpleHTML method")),
    }
}
