// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/widget/editbox.rs, GPL-3.0-only).
//! EditBox presentation retained between dirty-state flushes.

use super::{Frame, TextJustify};
use crate::layout::char_to_byte_index;
use crate::{SourceFamily, TextMeasureRequest, TextMeasurer, TextMetrics};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EditBoxLayoutSettings {
    pub font_size: f32,
    pub width: f32,
    pub height: f32,
    pub insets: (f32, f32, f32, f32),
    pub word_wrap: bool,
    pub justify_h: TextJustify,
    pub justify_v: TextJustify,
    pub spacing: f32,
    pub smooth_scaling: bool,
    pub scale: f32,
    pub password: bool,
}

impl EditBoxLayoutSettings {
    fn from_frame(frame: &Frame, size: (f32, f32), family: SourceFamily) -> Self {
        Self {
            font_size: frame.font_size * frame.effective_scale,
            width: size.0,
            height: size.1,
            insets: frame.editbox_text_insets,
            word_wrap: frame.editbox_multi_line && frame.word_wrap && !frame.width_is_text_auto,
            justify_h: frame.justify_h,
            justify_v: frame.justify_v,
            spacing: frame.text_line_spacing * frame.effective_scale,
            smooth_scaling: frame.font_string_smooth_scaling,
            scale: frame.effective_scale,
            password: is_password(frame, family),
        }
    }

    /// Preserve the existing EditBox content padding used by the renderer.
    pub fn content_bounds(self) -> (f32, f32, f32, f32) {
        let (left, right, top, bottom) = self.insets;
        let left = if left > 0.0 { left } else { 4.0 };
        let right = if right > 0.0 { right } else { 4.0 };
        (
            left,
            top,
            (self.width - left - right).max(0.0),
            (self.height - top - bottom).max(0.0),
        )
    }
}

#[derive(Debug)]
pub(crate) struct EditBoxLayoutInput {
    pub text: Option<String>,
    pub font: Option<String>,
    pub cursor: usize,
    pub settings: EditBoxLayoutSettings,
}

impl EditBoxLayoutInput {
    pub fn from_frame(frame: &Frame, size: (f32, f32), family: SourceFamily) -> Self {
        let (text, cursor) = frame.editbox_display(family);
        Self {
            text,
            font: frame.font.clone(),
            cursor,
            settings: EditBoxLayoutSettings::from_frame(frame, size, family),
        }
    }

    pub fn matches_frame(&self, frame: &Frame, size: (f32, f32), family: SourceFamily) -> bool {
        let (text, cursor) = frame.editbox_display(family);
        let same_text = self.text == text;
        let same_font = self.font == frame.font;
        let same_cursor = self.cursor == cursor;
        let same_settings = self.settings == EditBoxLayoutSettings::from_frame(frame, size, family);
        same_text && same_font && same_cursor && same_settings
    }

    pub fn storage_estimate_bytes(&self) -> usize {
        self.text.as_ref().map_or(0, String::capacity)
            + self.font.as_ref().map_or(0, String::capacity)
    }
}

#[derive(Debug, Default)]
pub struct EditBoxPresentation {
    pub(crate) input: Option<EditBoxLayoutInput>,
    /// Uncommitted IME composition shown at the insertion point.
    pub preedit_text: String,
    /// Cursor within the composition, counted in Unicode scalar values.
    pub preedit_cursor: usize,
    /// Intrinsic multiline extent in unscaled frame units, only in a scroll subtree.
    pub(crate) scroll_content_height: Option<f32>,
    /// Frame-local x/y/width/height; y is negative below the frame's top edge.
    pub(crate) cursor_geometry: Option<(f32, f32, f32, f32)>,
    text_changed: bool,
    user_input: bool,
}

impl EditBoxPresentation {
    pub(crate) fn mark_text_changed(&mut self, user_input: Option<bool>) {
        self.text_changed = true;
        if let Some(user_input) = user_input {
            self.user_input = user_input;
        }
    }

    pub(crate) fn has_text_change(&self, defer_user_input: bool) -> bool {
        let deferred = defer_user_input && self.user_input;
        self.text_changed && !deferred
    }

    pub(crate) fn take_text_change(&mut self, defer_user_input: bool) -> Option<bool> {
        if !self.has_text_change(defer_user_input) {
            return None;
        }
        self.text_changed = false;
        Some(std::mem::take(&mut self.user_input))
    }

    pub fn storage_estimate_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .input
                .as_ref()
                .map_or(0, EditBoxLayoutInput::storage_estimate_bytes)
            + self.preedit_text.capacity()
    }
}

fn is_password(frame: &Frame, family: SourceFamily) -> bool {
    family == SourceFamily::WrathTitan && frame.editbox_password
}

impl Frame {
    /// Visible text and scalar cursor, including IME composition before it is committed.
    pub fn editbox_display(&self, family: SourceFamily) -> (Option<String>, usize) {
        let committed = self.text.as_deref().unwrap_or_default();
        let start = char_to_byte_index(committed, self.editbox_cursor_pos.max(0) as usize);
        let (preedit, cursor) = self
            .editbox_presentation
            .as_ref()
            .map_or(("", 0), |p| (p.preedit_text.as_str(), p.preedit_cursor));
        if self.text.is_none() && preedit.is_empty() {
            return (None, 0);
        }
        let composed = format!("{}{}{}", &committed[..start], preedit, &committed[start..]);
        let caret_byte = start + char_to_byte_index(preedit, cursor);
        if is_password(self, family) {
            // Wrath masks each encoded byte with one ASCII star.
            (Some("*".repeat(composed.len())), caret_byte)
        } else {
            let caret = composed[..caret_byte].chars().count();
            (Some(composed), caret)
        }
    }

    pub fn measure_editbox_text(
        &self,
        family: SourceFamily,
        size: (f32, f32),
        measurer: &dyn TextMeasurer,
    ) -> TextMetrics {
        let input = EditBoxLayoutInput::from_frame(self, size, family);
        let (_, _, width, _) = input.settings.content_bounds();
        measurer.measure(&TextMeasureRequest {
            text: input.text.as_deref().unwrap_or_default(),
            font_key: input.font.as_deref().unwrap_or_default(),
            font_height: input.settings.font_size,
            line_spacing: input.settings.spacing,
            justify_h: input.settings.justify_h,
            max_width: Some(width),
            word_wrap: input.settings.word_wrap,
            inline_icons: &[],
        })
    }

    pub fn editbox_presentation_mut(&mut self) -> &mut EditBoxPresentation {
        self.editbox_presentation
            .get_or_insert_with(Default::default)
    }

    pub(crate) fn mark_editbox_text_changed(&mut self, user_input: Option<bool>) {
        self.editbox_presentation_mut()
            .mark_text_changed(user_input);
    }
}
