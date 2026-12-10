// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/mod.rs, GPL-3.0-only).
mod access_restrictions;
mod attribute_access;
mod button_anchor_hierarchy_anchors;
mod button_anchor_hierarchy_animations_fields;
mod button_anchor_hierarchy_animations_path;
mod button_anchor_hierarchy_animations_transforms;
mod button_anchor_hierarchy_animations_vertex_color;
mod button_anchor_hierarchy_buttons;
mod button_anchor_hierarchy_font_strings;
mod button_anchor_hierarchy_hierarchy;
mod button_anchor_hierarchy_shared;
mod button_anchor_hierarchy_textures;
mod core_state_alpha;
mod core_state_identity;
mod core_state_input;
mod core_state_region;
mod core_state_round_layout;
mod core_state_scale;
mod core_state_strata_level;
mod core_state_visibility;
mod map_frames;
mod methods_helpers;
mod methods_hierarchy;
mod quest_blob;
mod unit_position;
pub(super) use methods_hierarchy::recalculate_strata_level_pub as propagate_frame_order;
mod misc_alpha_gradient;
mod misc_bounds;
mod misc_drag_input;
pub(crate) use misc_drag_input::finish_movement;
pub(crate) use widgets_slider_colorselect::set_color_select_hsv;
mod misc_draw_layer;
mod misc_frame_buffer;
mod misc_frame_level;
mod misc_gamepad;
mod misc_group_timer;
mod misc_highlight;
pub(crate) use misc_highlight::collect_descendants;
mod misc_propagation;
mod misc_render_layers;
mod misc_secret;
mod script_support;
pub(crate) mod secret_origin;
mod text_attribute_event_attributes;
mod text_attribute_event_callbacks;
mod text_attribute_event_helpers;
mod text_attribute_event_rolesets;
mod text_attribute_event_text;
mod text_attribute_event_text_formatting;
mod text_attribute_event_text_style;
mod widgets_cooldown;
mod widgets_editbox;
mod widgets_editbox_history;
mod widgets_editbox_selection;
mod widgets_message_frame_add;
mod widgets_message_frame_callbacks;
mod widgets_message_frame_getters;
mod widgets_message_frame_scroll;
mod widgets_model;
mod widgets_model_actor_transmog;
mod widgets_model_model_scene;
mod widgets_model_model_scene_actors;
mod widgets_movie;
mod widgets_shared;
mod widgets_slider;
mod widgets_slider_checkbutton;
mod widgets_slider_colorselect;
mod widgets_slider_scroll_controller;
mod widgets_slider_thumb_texture;
mod widgets_statusbar;
mod widgets_texture_atlas;
mod widgets_texture_blocking_loads;
mod widgets_texture_color;
mod widgets_texture_coords;
mod widgets_texture_draw_shadow;
mod widgets_texture_radial;
mod widgets_texture_rotation_mask;
mod widgets_tooltip_owner;
use super::super::methods::*;
use crate::bridge::{FromStack, IntoStack, stack_val};
use lychee_lua_vm::{LuaResult, RustFn, Val, runtime_error, vm::state::LuaState};

fn frame_id(state: &LuaState, i: i32) -> LuaResult<u64> {
    frame_id_from_stack(state, i)
}
fn arg_bool(state: &LuaState, i: i32) -> bool {
    bool::from_stack(state, i).unwrap_or(false)
}
pub(crate) fn can_change_protected_state_for(state: &LuaState, id: u64) -> bool {
    super::sim(state).is_ok_and(|s| {
        s.widgets
            .get(id)
            .is_some_and(|f| !f.forbidden && (!f.is_protected || !s.world.in_combat))
    })
}
pub(crate) fn emit_addon_action_blocked(state: &mut LuaState, id: u64, op: &str) {
    if let Ok(mut s) = super::sim_mut(state) {
        s.coverage
            .security_violations
            .push(format!("frame {id}: {op}"));
    }
}
pub(super) fn register(state: &mut LuaState) -> LuaResult<u32> {
    let kind = String::from_stack(state, 1)?;
    let Val::Table(mt) = stack_val(state, 2) else {
        return Err(runtime_error("missing methods table"));
    };
    let methods: &[(&str, RustFn, u32)] = match kind.as_str() {
        "Animation" => &[
            (
                "GetControlPoints",
                button_anchor_hierarchy_animations_path::get_control_points,
                0,
            ),
            (
                "GetCurveType",
                button_anchor_hierarchy_animations_path::get_curve_type,
                0,
            ),
            (
                "GetDegrees",
                button_anchor_hierarchy_animations_transforms::get_degrees,
                0,
            ),
            (
                "GetFlipBookColumns",
                button_anchor_hierarchy_animations_fields::animation_get_flipbook_columns,
                0,
            ),
            (
                "GetFlipBookFrameHeight",
                button_anchor_hierarchy_animations_fields::animation_get_flipbook_frame_height,
                0,
            ),
            (
                "GetFlipBookFrameWidth",
                button_anchor_hierarchy_animations_fields::animation_get_flipbook_frame_width,
                0,
            ),
            (
                "GetFlipBookFrames",
                button_anchor_hierarchy_animations_fields::animation_get_flipbook_frames,
                0,
            ),
            (
                "GetFlipBookRows",
                button_anchor_hierarchy_animations_fields::animation_get_flipbook_rows,
                0,
            ),
            (
                "GetOffset",
                button_anchor_hierarchy_animations_transforms::get_offset,
                0,
            ),
            (
                "GetOrigin",
                button_anchor_hierarchy_animations_transforms::get_origin,
                0,
            ),
            (
                "GetRadians",
                button_anchor_hierarchy_animations_transforms::get_radians,
                0,
            ),
            (
                "GetScale",
                button_anchor_hierarchy_animations_transforms::get_scale,
                0,
            ),
            (
                "GetScaleFrom",
                button_anchor_hierarchy_animations_transforms::get_scale_from,
                0,
            ),
            (
                "GetScaleTo",
                button_anchor_hierarchy_animations_transforms::get_scale_to,
                0,
            ),
            (
                "SetCurveType",
                button_anchor_hierarchy_animations_path::set_curve_type,
                0,
            ),
            (
                "SetDegrees",
                button_anchor_hierarchy_animations_transforms::set_degrees,
                0,
            ),
            (
                "SetEndColor",
                button_anchor_hierarchy_animations_vertex_color::animation_set_end_color,
                0,
            ),
            (
                "SetFlipBookColumns",
                button_anchor_hierarchy_animations_fields::animation_set_flipbook_columns,
                0,
            ),
            (
                "SetFlipBookFrameHeight",
                button_anchor_hierarchy_animations_fields::animation_set_flipbook_frame_height,
                0,
            ),
            (
                "SetFlipBookFrameWidth",
                button_anchor_hierarchy_animations_fields::animation_set_flipbook_frame_width,
                0,
            ),
            (
                "SetFlipBookFrames",
                button_anchor_hierarchy_animations_fields::animation_set_flipbook_frames,
                0,
            ),
            (
                "SetFlipBookRows",
                button_anchor_hierarchy_animations_fields::animation_set_flipbook_rows,
                0,
            ),
            (
                "SetOffset",
                button_anchor_hierarchy_animations_transforms::set_offset,
                0,
            ),
            (
                "SetOrigin",
                button_anchor_hierarchy_animations_transforms::set_origin,
                0,
            ),
            (
                "SetRadians",
                button_anchor_hierarchy_animations_transforms::set_radians,
                0,
            ),
            (
                "SetScale",
                button_anchor_hierarchy_animations_transforms::set_scale,
                0,
            ),
            (
                "SetScaleFrom",
                button_anchor_hierarchy_animations_transforms::set_scale_from,
                0,
            ),
            (
                "SetScaleTo",
                button_anchor_hierarchy_animations_transforms::set_scale_to,
                0,
            ),
            (
                "SetStartColor",
                button_anchor_hierarchy_animations_vertex_color::animation_set_start_color,
                0,
            ),
        ],
        "Button" => &[
            (
                "CalculateAction",
                button_anchor_hierarchy_buttons::calculate_action,
                0,
            ),
            (
                "SetDisabledFontObject",
                button_anchor_hierarchy_buttons::set_disabled_font_object,
                0,
            ),
            (
                "GetDisabledFontObject",
                button_anchor_hierarchy_buttons::get_disabled_font_object,
                0,
            ),
            (
                "SetHighlightFontObject",
                button_anchor_hierarchy_buttons::set_highlight_font_object,
                0,
            ),
            (
                "GetHighlightFontObject",
                button_anchor_hierarchy_buttons::get_highlight_font_object,
                0,
            ),
            (
                "SetNormalFontObject",
                button_anchor_hierarchy_buttons::set_normal_font_object,
                0,
            ),
            (
                "GetNormalFontObject",
                button_anchor_hierarchy_buttons::get_normal_font_object,
                0,
            ),
            (
                "GetPushedTextOffset",
                button_anchor_hierarchy_buttons::get_pushed_text_offset,
                0,
            ),
            ("IsDown", button_anchor_hierarchy_buttons::is_down, 0),
            (
                "IsDownOver",
                button_anchor_hierarchy_buttons::is_down_over,
                0,
            ),
            ("IsOver", button_anchor_hierarchy_buttons::is_over, 0),
            (
                "RegisterForClicks",
                button_anchor_hierarchy_buttons::register_for_clicks,
                0,
            ),
            (
                "SetItemButtonScale",
                button_anchor_hierarchy_buttons::set_item_button_scale,
                0,
            ),
            (
                "SetPushedTextOffset",
                button_anchor_hierarchy_buttons::set_pushed_text_offset,
                0,
            ),
            (
                "ClearDisabledTexture",
                button_anchor_hierarchy_textures::clear_disabled_texture,
                0,
            ),
            (
                "ClearHighlightTexture",
                button_anchor_hierarchy_textures::clear_highlight_texture,
                0,
            ),
            (
                "ClearNormalTexture",
                button_anchor_hierarchy_textures::clear_normal_texture,
                0,
            ),
            (
                "ClearPushedTexture",
                button_anchor_hierarchy_textures::clear_pushed_texture,
                0,
            ),
            (
                "GetCheckedTexture",
                button_anchor_hierarchy_textures::get_checked_texture,
                0,
            ),
            (
                "GetDisabledCheckedTexture",
                button_anchor_hierarchy_textures::get_disabled_checked_texture,
                0,
            ),
            (
                "GetDisabledTexture",
                button_anchor_hierarchy_textures::get_disabled_texture,
                0,
            ),
            (
                "GetHighlightTexture",
                button_anchor_hierarchy_textures::get_highlight_texture,
                0,
            ),
            (
                "GetNormalTexture",
                button_anchor_hierarchy_textures::get_normal_texture,
                0,
            ),
            (
                "GetPushedTexture",
                button_anchor_hierarchy_textures::get_pushed_texture,
                0,
            ),
            (
                "SetLeftTexture",
                button_anchor_hierarchy_textures::set_left_texture,
                0,
            ),
            (
                "SetMiddleTexture",
                button_anchor_hierarchy_textures::set_middle_texture,
                0,
            ),
            (
                "SetRightTexture",
                button_anchor_hierarchy_textures::set_right_texture,
                0,
            ),
        ],
        "CheckButton" => &[
            (
                "GetChecked",
                widgets_slider_checkbutton::checkbutton_get_checked,
                0,
            ),
            (
                "SetChecked",
                widgets_slider_checkbutton::checkbutton_set_checked,
                0,
            ),
        ],
        "ColorSelect" => &[
            (
                "SetColorRGB",
                widgets_slider_colorselect::colorselect_set_color_rgb,
                0,
            ),
            (
                "GetColorAlpha",
                widgets_slider_colorselect::colorselect_get_color_alpha,
                0,
            ),
            (
                "GetColorHSV",
                widgets_slider_colorselect::colorselect_get_color_hsv,
                0,
            ),
            (
                "GetColorRGB",
                widgets_slider_colorselect::colorselect_get_color_rgb,
                0,
            ),
            (
                "SetColorAlpha",
                widgets_slider_colorselect::colorselect_set_color_alpha,
                0,
            ),
            (
                "SetColorHSV",
                widgets_slider_colorselect::colorselect_set_color_hsv,
                0,
            ),
        ],
        "ControlPoint" => &[
            (
                "GetMaxControlPointOrder",
                button_anchor_hierarchy_animations_path::get_max_control_point_order,
                0,
            ),
            (
                "GetOffset",
                button_anchor_hierarchy_animations_path::get_point_offset,
                0,
            ),
            (
                "GetOrder",
                button_anchor_hierarchy_animations_path::get_point_order,
                0,
            ),
            (
                "SetOffset",
                button_anchor_hierarchy_animations_path::set_point_offset,
                0,
            ),
            (
                "SetOrder",
                button_anchor_hierarchy_animations_path::set_point_order,
                0,
            ),
        ],
        "Cooldown" => &[
            (
                "SetCooldownFromDurationObject",
                widgets_cooldown::set_from_duration_object,
                0,
            ),
            ("SetCountdownFont", widgets_cooldown::set_countdown_font, 0),
            (
                "GetCountdownFontString",
                widgets_cooldown::get_countdown_font_string,
                0,
            ),
            (
                "GetCooldownDisplayDuration",
                widgets_cooldown::get_cooldown_display_duration,
                0,
            ),
            (
                "GetCooldownDuration",
                widgets_cooldown::get_cooldown_duration,
                0,
            ),
            ("GetCooldownTimes", widgets_cooldown::get_cooldown_times, 0),
            (
                "GetCountdownAbbrevThreshold",
                widgets_cooldown::get_countdown_abbrev_threshold,
                0,
            ),
            (
                "GetCountdownFormatter",
                widgets_cooldown::get_countdown_formatter,
                120005,
            ),
            (
                "GetCountdownMillisecondsThreshold",
                widgets_cooldown::get_countdown_milliseconds_threshold,
                0,
            ),
            ("GetDrawBling", widgets_cooldown::get_draw_bling, 0),
            ("GetDrawEdge", widgets_cooldown::get_draw_edge, 0),
            ("GetDrawSwipe", widgets_cooldown::get_draw_swipe, 0),
            ("GetEdgeScale", widgets_cooldown::get_edge_scale, 0),
            (
                "GetHideCountdownNumbers",
                widgets_cooldown::get_hide_countdown_numbers,
                0,
            ),
            (
                "GetMinimumCountdownDuration",
                widgets_cooldown::get_minimum_countdown_duration,
                0,
            ),
            ("GetReverse", widgets_cooldown::get_reverse, 0),
            (
                "GetUseAuraDisplayTime",
                widgets_cooldown::get_use_aura_display_time,
                0,
            ),
            ("IsPaused", widgets_cooldown::is_paused, 0),
            ("Pause", widgets_cooldown::pause, 0),
            ("Resume", widgets_cooldown::resume, 0),
            ("SetBlingTexture", widgets_cooldown::set_bling_texture, 0),
            (
                "SetCountdownAbbrevThreshold",
                widgets_cooldown::set_countdown_abbrev_threshold,
                0,
            ),
            (
                "SetCountdownMillisecondsThreshold",
                widgets_cooldown::set_countdown_milliseconds_threshold,
                0,
            ),
            ("SetDrawBling", widgets_cooldown::set_draw_bling, 0),
            ("SetDrawEdge", widgets_cooldown::set_draw_edge, 0),
            ("SetDrawSwipe", widgets_cooldown::set_draw_swipe, 0),
            ("SetEdgeColor", widgets_cooldown::set_edge_color, 0),
            ("SetEdgeScale", widgets_cooldown::set_edge_scale, 0),
            ("SetEdgeTexture", widgets_cooldown::set_edge_texture, 0),
            (
                "SetHideCountdownNumbers",
                widgets_cooldown::set_hide_countdown_numbers,
                0,
            ),
            (
                "SetMinimumCountdownDuration",
                widgets_cooldown::set_minimum_countdown_duration,
                0,
            ),
            ("SetReverse", widgets_cooldown::set_reverse, 0),
            ("SetSwipeColor", widgets_cooldown::set_swipe_color, 0),
            ("SetSwipeTexture", widgets_cooldown::set_swipe_texture, 0),
            ("SetTexCoordRange", widgets_cooldown::set_tex_coord_range, 0),
            (
                "SetUseAuraDisplayTime",
                widgets_cooldown::set_use_aura_display_time,
                0,
            ),
            (
                "SetUseCircularEdge",
                widgets_cooldown::set_use_circular_edge,
                0,
            ),
        ],
        "EditBox" => &[
            (
                "AddHistoryLine",
                widgets_editbox_history::add_history_line,
                0,
            ),
            (
                "ClearHighlightText",
                widgets_editbox_selection::clear_highlight_text,
                0,
            ),
            ("ClearHistory", widgets_editbox_history::clear_history, 0),
            (
                "GetAltArrowKeyMode",
                widgets_editbox::get_alt_arrow_key_mode,
                0,
            ),
            ("GetBlinkSpeed", widgets_editbox::get_blink_speed, 0),
            ("GetCursorPosition", widgets_editbox::get_cursor_position, 0),
            ("GetDesiredHeight", widgets_editbox::get_desired_height, 0),
            ("GetDesiredWidth", widgets_editbox::get_desired_width, 0),
            ("GetDisplayText", widgets_editbox::get_display_text, 0),
            ("GetHighlightColor", widgets_editbox::get_highlight_color, 0),
            (
                "GetHistoryLines",
                widgets_editbox_history::get_history_lines,
                0,
            ),
            ("GetInputLanguage", widgets_editbox::get_input_language, 0),
            ("GetMaxBytes", widgets_editbox::get_max_bytes, 0),
            ("GetMaxLetters", widgets_editbox::get_max_letters, 0),
            ("GetNumLetters", widgets_editbox::get_num_letters, 0),
            ("GetNumber", widgets_editbox::get_number, 0),
            (
                "GetScaledDesiredHeight",
                widgets_editbox::get_scaled_desired_height,
                0,
            ),
            (
                "GetScaledDesiredWidth",
                widgets_editbox::get_scaled_desired_width,
                0,
            ),
            ("GetSpacing", widgets_editbox::get_spacing, 0),
            ("GetTextInsets", widgets_editbox::get_text_insets, 0),
            (
                "GetUTF8CursorPosition",
                widgets_editbox::get_utf8_cursor_position,
                0,
            ),
            (
                "GetVisibleTextByteLimit",
                widgets_editbox::get_visible_text_byte_limit,
                0,
            ),
            ("HasText", widgets_editbox::has_text, 0),
            (
                "HighlightText",
                widgets_editbox_selection::highlight_text,
                0,
            ),
            ("IsAlphabeticOnly", widgets_editbox::is_alphabetic_only, 0),
            ("IsAutoFocus", widgets_editbox::is_auto_focus, 0),
            (
                "IsCountInvisibleLetters",
                widgets_editbox::is_count_invisible_letters,
                0,
            ),
            (
                "IsInIMECompositionMode",
                widgets_editbox::is_in_ime_composition_mode,
                0,
            ),
            ("IsMultiLine", widgets_editbox::is_multi_line, 0),
            ("IsNumeric", widgets_editbox::is_numeric, 0),
            (
                "IsNumericFullRange",
                widgets_editbox::is_numeric_full_range,
                0,
            ),
            ("IsPassword", widgets_editbox::is_password, 0),
            ("IsSecureText", widgets_editbox::is_secure_text, 0),
            ("ResetInputMode", widgets_editbox::reset_input_mode, 0),
            ("SetAlphabeticOnly", widgets_editbox::set_alphabetic_only, 0),
            (
                "SetAltArrowKeyMode",
                widgets_editbox::set_alt_arrow_key_mode,
                0,
            ),
            ("SetAutoFocus", widgets_editbox::set_auto_focus, 0),
            ("SetBlinkSpeed", widgets_editbox::set_blink_speed, 0),
            (
                "SetCountInvisibleLetters",
                widgets_editbox::set_count_invisible_letters,
                0,
            ),
            ("SetHighlightColor", widgets_editbox::set_highlight_color, 0),
            (
                "SetHistoryLines",
                widgets_editbox_history::set_history_lines,
                0,
            ),
            ("SetMaxBytes", widgets_editbox::set_max_bytes, 0),
            ("SetMaxLetters", widgets_editbox::set_max_letters, 0),
            ("SetMultiLine", widgets_editbox::set_multi_line, 0),
            ("SetNumeric", widgets_editbox::set_numeric, 0),
            (
                "SetNumericFullRange",
                widgets_editbox::set_numeric_full_range,
                0,
            ),
            ("SetPassword", widgets_editbox::set_password, 0),
            ("SetSecureText", widgets_editbox::set_secure_text, 0),
            (
                "SetSecurityDisablePaste",
                widgets_editbox::set_security_disable_paste,
                0,
            ),
            (
                "SetSecurityDisableSetText",
                widgets_editbox::set_security_disable_set_text,
                0,
            ),
            ("SetTextInsets", widgets_editbox::set_text_insets, 0),
            (
                "SetVisibleTextByteLimit",
                widgets_editbox::set_visible_text_byte_limit,
                0,
            ),
            (
                "ToggleInputLanguage",
                widgets_editbox::toggle_input_language,
                0,
            ),
        ],
        "FontString" => &[
            (
                "CanWordWrap",
                text_attribute_event_text_style::can_word_wrap,
                0,
            ),
            (
                "SetNonSpaceWrap",
                text_attribute_event_text_style::set_non_space_wrap,
                0,
            ),
            (
                "CanNonSpaceWrap",
                text_attribute_event_text_style::can_non_space_wrap,
                0,
            ),
            ("GetSpacing", widgets_editbox::get_spacing, 0),
            ("SetVertexColor", widgets_texture_color::set_vertex_color, 0),
            ("GetVertexColor", widgets_texture_color::get_vertex_color, 0),
            (
                "ApplyDefaultText",
                text_attribute_event_text_formatting::apply_default_text,
                0,
            ),
            (
                "GetFontHeight",
                text_attribute_event_text_formatting::get_font_height,
                0,
            ),
            (
                "GetIndentedWordWrap",
                text_attribute_event_text_style::get_indented_word_wrap,
                0,
            ),
            (
                "GetMaxLines",
                text_attribute_event_text_style::get_max_lines,
                0,
            ),
            (
                "GetScaleAnimationMode",
                text_attribute_event_text_style::get_scale_animation_mode,
                120000,
            ),
            (
                "GetShadowColor",
                text_attribute_event_text_style::get_shadow_color,
                0,
            ),
            (
                "GetShadowOffset",
                text_attribute_event_text_style::get_shadow_offset,
                0,
            ),
            (
                "GetSmoothScaling",
                text_attribute_event_text_style::get_smooth_scaling,
                120005,
            ),
            (
                "GetTextScale",
                text_attribute_event_text_style::get_text_scale,
                0,
            ),
            (
                "GetWordWrap",
                text_attribute_event_text_style::get_word_wrap,
                0,
            ),
            (
                "SetDesaturateEmbeddedTextures",
                text_attribute_event_text_style::set_desaturate_embedded_textures,
                120100,
            ),
            (
                "SetFixedColor",
                text_attribute_event_text_style::set_fixed_color,
                0,
            ),
            (
                "SetFontHeight",
                text_attribute_event_text_formatting::set_font_height,
                0,
            ),
            (
                "SetFontObjectsToTry",
                text_attribute_event_text_formatting::set_font_objects_to_try,
                0,
            ),
            (
                "SetFontString",
                button_anchor_hierarchy_font_strings::set_font_string,
                0,
            ),
            (
                "SetIndentedWordWrap",
                text_attribute_event_text_style::set_indented_word_wrap,
                0,
            ),
            (
                "SetMaxLines",
                text_attribute_event_text_style::set_max_lines,
                0,
            ),
            (
                "SetScaleAnimationMode",
                text_attribute_event_text_style::set_scale_animation_mode,
                120000,
            ),
            (
                "SetShadowColor",
                text_attribute_event_text_style::set_shadow_color,
                0,
            ),
            (
                "SetShadowOffset",
                text_attribute_event_text_style::set_shadow_offset,
                0,
            ),
            (
                "SetTextHeight",
                text_attribute_event_text_formatting::set_text_height,
                0,
            ),
            (
                "SetTextScale",
                text_attribute_event_text_style::set_text_scale,
                0,
            ),
            (
                "SetWordWrap",
                text_attribute_event_text_style::set_word_wrap,
                0,
            ),
            (
                "TryApplyDefaultText",
                text_attribute_event_text_formatting::try_apply_default_text,
                0,
            ),
        ],
        "Frame" => &[
            (
                "HasAnyForbiddenAspects",
                access_restrictions::has_any_forbidden_aspects,
                120000,
            ),
            (
                "HasAccessConstraints",
                access_restrictions::has_access_constraints,
                120000,
            ),
            (
                "GetOnUpdateMode",
                |s| {
                    let id = frame_id(s, 1)?;
                    let mode = borrow_state(s)?
                        .widgets
                        .get(id)
                        .map(|f| f.on_update_mode)
                        .unwrap_or_default();
                    mode.value().into_stack(s)
                },
                0,
            ),
            (
                "SetOnUpdateMode",
                |s| {
                    let id = frame_id(s, 1)?;
                    let mode = crate::c_api::on_update::OnUpdateMode::from_value(stack_val(s, 2))?;
                    let mut sim = borrow_state_mut(s)?;
                    if let Some(f) = sim.widgets.get_mut_layout(id) {
                        f.on_update_mode = mode;
                        sim.widgets.bump_visibility_epoch();
                    }
                    Ok(0)
                },
                0,
            ),
            (
                "CanPropagateMouseClicks",
                |s| misc_propagation::push_frame_bool(s, |f| f.propagate_mouse_clicks),
                0,
            ),
            (
                "CanPropagateMouseMotion",
                |s| misc_propagation::push_frame_bool(s, |f| f.propagate_mouse_motion),
                0,
            ),
            (
                "SetPropagateMouseMotion",
                |s| {
                    misc_propagation::set(s, "SetPropagateMouseMotion", |f, v| {
                        f.propagate_mouse_motion = v
                    })
                },
                0,
            ),
            (
                "SetPropagateMouseClicks",
                |s| {
                    misc_propagation::set(s, "SetPropagateMouseClicks", |f, v| {
                        f.propagate_mouse_clicks = v
                    })
                },
                0,
            ),
            (
                "GetRaisedFrameLevel",
                misc_frame_level::get_raised_frame_level,
                0,
            ),
            ("Lower", misc_frame_level::lower, 0),
            ("Raise", misc_frame_level::raise, 0),
            (
                "IsGamePadStickEnabled",
                misc_gamepad::is_game_pad_stick_enabled,
                0,
            ),
            (
                "IsGamePadButtonEnabled",
                misc_gamepad::is_game_pad_button_enabled,
                0,
            ),
            ("EnableGamePadStick", misc_gamepad::enable_game_pad_stick, 0),
            (
                "EnableGamePadButton",
                misc_gamepad::enable_game_pad_button,
                0,
            ),
            (
                "SetMouseClickEnabled",
                core_state_input::set_mouse_click_enabled,
                0,
            ),
            (
                "SetMouseMotionEnabled",
                core_state_input::set_mouse_motion_enabled,
                0,
            ),
            (
                "EnableMouseMotion",
                core_state_input::enable_mouse_motion,
                0,
            ),
            ("EnableMouseWheel", core_state_input::enable_mouse_wheel, 0),
            ("EnableKeyboard", core_state_input::enable_keyboard, 0),
            ("EnableMouse", core_state_input::enable_mouse, 0),
            (
                "SetPassThroughButtons",
                text_attribute_event_attributes::set_pass_through_buttons,
                0,
            ),
            (
                "SetHitRectInsets",
                text_attribute_event_attributes::set_hit_rect_insets,
                0,
            ),
            ("GetID", core_state_identity::get_id, 0),
            ("SetID", core_state_identity::set_id, 0),
            ("AbortDrag", misc_drag_input::abort_drag, 0),
            (
                "AddStaticEventMethod",
                text_attribute_event_callbacks::add_static_event_method,
                0,
            ),
            (
                "AdjustPointsOffset",
                button_anchor_hierarchy_anchors::adjust_points_offset,
                0,
            ),
            (
                "CanChangeAttribute",
                attribute_access::can_change_attribute,
                0,
            ),
            (
                "CanChangeProtectedState",
                text_attribute_event_attributes::can_change_protected_state,
                0,
            ),
            (
                "ClearPointsOffset",
                button_anchor_hierarchy_anchors::clear_points_offset,
                0,
            ),
            (
                "CollapsesLayout",
                core_state_visibility::collapses_layout,
                0,
            ),
            (
                "DesaturateHierarchy",
                misc_highlight::desaturate_hierarchy,
                0,
            ),
            ("DisableDrawLayer", misc_draw_layer::disable_draw_layer, 0),
            (
                "DoesClipChildren",
                text_attribute_event_attributes::does_clip_children,
                0,
            ),
            (
                "DoesHyperlinkPropagateToParent",
                misc_propagation::does_hyperlink_propagate_to_parent,
                0,
            ),
            ("EnableDrawLayer", misc_draw_layer::enable_draw_layer, 0),
            (
                "EnableRegenerateOnResponse",
                text_attribute_event_callbacks::enable_regenerate_on_response,
                0,
            ),
            (
                "ForceUpdateTimers",
                misc_group_timer::force_update_timers,
                0,
            ),
            (
                "GetAlphaGradient",
                misc_alpha_gradient::get_alpha_gradient,
                120000,
            ),
            ("GetBoundsRect", misc_bounds::get_bounds_rect, 0),
            ("GetClampRectInsets", misc_bounds::get_clamp_rect_insets, 0),
            ("GetDebugName", core_state_identity::get_debug_name, 0),
            (
                "GetDontSavePosition",
                misc_render_layers::get_dont_save_position,
                0,
            ),
            (
                "GetEffectivelyFlattensRenderLayers",
                misc_render_layers::get_effectively_flattens_render_layers,
                0,
            ),
            (
                "GetFlattensRenderLayers",
                misc_render_layers::get_flattens_render_layers,
                0,
            ),
            ("GetFrameLevel", core_state_strata_level::get_frame_level, 0),
            (
                "GetFrameStrata",
                core_state_strata_level::get_frame_strata,
                0,
            ),
            (
                "GetHighestFrameLevel",
                misc_frame_level::get_highest_frame_level,
                0,
            ),
            (
                "GetHitRectInsets",
                text_attribute_event_attributes::get_hit_rect_insets,
                0,
            ),
            (
                "GetMotionScriptsWhileDisabled",
                text_attribute_event_attributes::get_motion_scripts_while_disabled,
                0,
            ),
            (
                "GetNumPoints",
                button_anchor_hierarchy_anchors::get_num_points,
                0,
            ),
            ("GetOrCreateGroup", misc_group_timer::get_or_create_group, 0),
            (
                "GetParentKey",
                button_anchor_hierarchy_hierarchy::get_parent_key,
                0,
            ),
            (
                "GetPointByName",
                button_anchor_hierarchy_anchors::get_point_by_name,
                0,
            ),
            ("GetResizeBounds", misc_bounds::get_resize_bounds, 0),
            (
                "GetRoundLayoutToNearestPixel",
                core_state_round_layout::get_round_layout,
                0,
            ),
            (
                "GetSelectionText",
                text_attribute_event_callbacks::get_selection_text,
                0,
            ),
            ("GetTooltipIndex", misc_group_timer::get_tooltip_index, 0),
            ("GetWindow", misc_render_layers::get_window, 0),
            ("SetWindow", misc_render_layers::set_window, 0),
            (
                "HasAlphaGradient",
                misc_alpha_gradient::has_alpha_gradient,
                0,
            ),
            (
                "HasFixedFrameLevel",
                core_state_strata_level::has_fixed_frame_level,
                0,
            ),
            (
                "HasFixedFrameStrata",
                core_state_strata_level::has_fixed_frame_strata,
                0,
            ),
            ("HasSecretValues", misc_secret::has_secret_values, 0),
            (
                "InterceptStartDrag",
                misc_drag_input::intercept_start_drag,
                0,
            ),
            (
                "IsAnchoringRestricted",
                misc_secret::is_anchoring_restricted,
                0,
            ),
            (
                "IsClampedToScreen",
                misc_drag_input::is_clamped_to_screen,
                0,
            ),
            ("IsCollapsed", core_state_visibility::is_collapsed, 0),
            ("IsDragging", misc_drag_input::is_dragging, 0),
            ("IsFrameBuffer", misc_frame_buffer::is_frame_buffer, 0),
            ("IsHighlightLocked", misc_highlight::is_highlight_locked, 0),
            ("LockHighlight", misc_highlight::lock_highlight, 0),
            ("UnlockHighlight", misc_highlight::unlock_highlight, 0),
            (
                "SetHighlightLocked",
                misc_highlight::set_highlight_locked,
                0,
            ),
            (
                "IsIgnoringChildrenForBounds",
                misc_highlight::is_ignoring_children_for_bounds,
                0,
            ),
            (
                "IsKeyboardEnabled",
                core_state_input::is_keyboard_enabled,
                0,
            ),
            ("IsMenuOpen", core_state_visibility::is_menu_open, 0),
            (
                "IsMouseClickEnabled",
                core_state_input::is_mouse_click_enabled,
                0,
            ),
            ("IsMouseEnabled", core_state_input::is_mouse_enabled, 0),
            (
                "IsMouseMotionEnabled",
                core_state_input::is_mouse_motion_enabled,
                0,
            ),
            (
                "IsMouseWheelEnabled",
                core_state_input::is_mouse_wheel_enabled,
                0,
            ),
            ("IsMovable", misc_drag_input::is_movable, 0),
            (
                "IsPreventingSecretValues",
                misc_secret::is_preventing_secret_values,
                0,
            ),
            ("AddRoleset", text_attribute_event_rolesets::add_roleset, 0),
            (
                "SetRolesets",
                text_attribute_event_rolesets::set_rolesets,
                0,
            ),
            (
                "RemoveRoleset",
                text_attribute_event_rolesets::remove_roleset,
                0,
            ),
            (
                "GetRolesetNames",
                text_attribute_event_rolesets::get_roleset_names,
                0,
            ),
            ("IsResizable", misc_drag_input::is_resizable, 0),
            (
                "IsRolesetFiltered",
                text_attribute_event_rolesets::is_roleset_filtered,
                120100,
            ),
            ("IsToplevel", core_state_strata_level::is_toplevel, 0),
            ("IsUserPlaced", misc_drag_input::is_user_placed, 0),
            (
                "IsUsingParentLevel",
                misc_frame_level::is_using_parent_level,
                0,
            ),
            (
                "NotifyUpdate",
                text_attribute_event_callbacks::notify_update,
                0,
            ),
            (
                "RegisterBackgroundTexture",
                misc_group_timer::register_background_texture,
                0,
            ),
            (
                "RegisterCallback",
                text_attribute_event_callbacks::register_callback,
                0,
            ),
            (
                "RegisterFontString",
                misc_group_timer::register_font_string,
                0,
            ),
            (
                "RegisterFontStrings",
                misc_group_timer::register_font_strings,
                0,
            ),
            ("RegisterForDrag", misc_drag_input::register_for_drag, 0),
            ("RegisterForMouse", core_state_input::register_for_mouse, 0),
            (
                "RegisterForWidgetSet",
                misc_group_timer::register_for_widget_set,
                0,
            ),
            ("RegisterFrames", misc_group_timer::register_frames, 0),
            ("RotateTextures", misc_frame_buffer::rotate_textures, 0),
            (
                "SetAlertContainer",
                misc_group_timer::set_alert_container,
                0,
            ),
            ("SetClampRectInsets", misc_bounds::set_clamp_rect_insets, 0),
            (
                "SetClampedToScreen",
                misc_drag_input::set_clamped_to_screen,
                0,
            ),
            (
                "SetClipsChildren",
                text_attribute_event_attributes::set_clips_children,
                0,
            ),
            (
                "SetCollapsesLayout",
                core_state_visibility::set_collapses_layout,
                0,
            ),
            (
                "SetDefaultCallback",
                text_attribute_event_callbacks::set_default_callback,
                0,
            ),
            ("SetDefaultText", misc_group_timer::set_default_text, 0),
            (
                "SetDefaultText",
                text_attribute_event_callbacks::set_default_text,
                0,
            ),
            (
                "SetDontSavePosition",
                misc_render_layers::set_dont_save_position,
                0,
            ),
            (
                "SetFixedFrameLevel",
                core_state_strata_level::set_fixed_frame_level,
                0,
            ),
            (
                "SetFixedFrameStrata",
                core_state_strata_level::set_fixed_frame_strata,
                0,
            ),
            (
                "SetFlattensRenderLayers",
                text_attribute_event_attributes::set_flattens_render_layers,
                0,
            ),
            (
                "SetIgnoringChildrenForBounds",
                misc_highlight::set_ignoring_children_for_bounds,
                0,
            ),
            (
                "SetIsDefaultCallback",
                text_attribute_event_callbacks::set_is_default_callback,
                0,
            ),
            (
                "SetIsFrameBuffer",
                misc_frame_buffer::set_is_frame_buffer,
                0,
            ),
            (
                "SetItemButtonScale",
                misc_group_timer::set_item_button_scale,
                0,
            ),
            ("SetMaxResize", misc_bounds::set_max_resize, 0),
            ("SetMinResize", misc_bounds::set_min_resize, 0),
            (
                "SetMotionScriptsWhileDisabled",
                text_attribute_event_attributes::set_motion_scripts_while_disabled,
                0,
            ),
            ("SetMovable", misc_drag_input::set_movable, 0),
            (
                "SetOnClickHandler",
                text_attribute_event_callbacks::set_on_click_handler,
                0,
            ),
            (
                "SetOnEnterHandler",
                text_attribute_event_callbacks::set_on_enter_handler,
                0,
            ),
            ("SetOwningDialog", misc_group_timer::set_owning_dialog, 0),
            ("SetPointsOffset", misc_bounds::set_points_offset, 0),
            (
                "SetPreventSecretValues",
                misc_secret::set_prevent_secret_values,
                0,
            ),
            ("SetResizable", misc_drag_input::set_resizable, 0),
            ("SetResizeBounds", misc_bounds::set_resize_bounds, 0),
            (
                "SetRoundLayoutToNearestPixel",
                core_state_round_layout::set_round_layout,
                0,
            ),
            (
                "SetSelectionText",
                text_attribute_event_callbacks::set_selection_text,
                0,
            ),
            (
                "SetSelectionTranslator",
                misc_group_timer::set_selection_translator,
                0,
            ),
            (
                "SetSelectionTranslator",
                text_attribute_event_callbacks::set_selection_translator,
                0,
            ),
            (
                "SetUpdateCallback",
                text_attribute_event_callbacks::set_update_callback,
                0,
            ),
            ("SetUserPlaced", misc_drag_input::set_user_placed, 0),
            (
                "SetUsingParentLevel",
                misc_frame_level::set_using_parent_level,
                0,
            ),
            ("SetupMenu", text_attribute_event_callbacks::setup_menu, 0),
            (
                "ShouldButtonPassThrough",
                misc_gamepad::should_button_pass_through,
                0,
            ),
            ("StartMoving", misc_drag_input::start_moving, 0),
            ("StartSizing", misc_drag_input::start_sizing, 0),
            (
                "StopMovingOrSizing",
                misc_drag_input::stop_moving_or_sizing,
                0,
            ),
            (
                "UnregisterCallback",
                text_attribute_event_callbacks::unregister_callback,
                0,
            ),
            (
                "UnregisterForWidgetSet",
                misc_group_timer::unregister_for_widget_set,
                0,
            ),
            ("UpdateHeight", misc_group_timer::update_height, 0),
            (
                "UpdateItemContextMatching",
                misc_group_timer::update_item_context_matching,
                0,
            ),
            (
                "UpdateToMenuSelections",
                text_attribute_event_callbacks::update_to_menu_selections,
                0,
            ),
        ],
        "GameTooltip" => &[
            ("GetOwner", widgets_tooltip_owner::get_owner, 0),
            ("IsOwned", widgets_tooltip_owner::is_owned, 0),
        ],
        "Line" => &[
            (
                "SetStartPoint",
                button_anchor_hierarchy_anchors::set_start_point,
                0,
            ),
            (
                "SetEndPoint",
                button_anchor_hierarchy_anchors::set_end_point,
                0,
            ),
            (
                "GetEndPoint",
                button_anchor_hierarchy_anchors::get_end_point,
                0,
            ),
            (
                "GetStartPoint",
                button_anchor_hierarchy_anchors::get_start_point,
                0,
            ),
        ],
        "UnitPositionFrame" => &[
            ("ClearUnits", unit_position::clear_units, 0),
            ("AddUnit", unit_position::add_unit, 0),
            ("FinalizeUnits", unit_position::finalize_units, 0),
            ("SetUnitColor", unit_position::set_unit_color, 0),
            ("GetMouseOverUnits", unit_position::get_mouse_over_units, 0),
            (
                "GetPlayerPingScale",
                unit_position::get_player_ping_scale,
                0,
            ),
            (
                "SetPlayerPingTexture",
                unit_position::set_player_ping_texture,
                0,
            ),
            (
                "SetPlayerPingScale",
                unit_position::set_player_ping_scale,
                0,
            ),
            ("StartPlayerPing", unit_position::start_player_ping, 0),
            ("StopPlayerPing", unit_position::stop_player_ping, 0),
            ("SetUiMapID", unit_position::set_map_id, 0),
            ("GetUiMapID", unit_position::get_map_id, 0),
        ],
        "QuestPOIFrame" => &[
            ("SetFillTexture", quest_blob::set_fill_texture, 0),
            ("SetFillAlpha", quest_blob::set_fill_alpha, 0),
            ("SetBorderTexture", quest_blob::set_border_texture, 0),
            ("SetBorderAlpha", quest_blob::set_border_alpha, 0),
            ("SetBorderScalar", quest_blob::set_border_scalar, 0),
            ("SetMapID", quest_blob::set_map_id, 0),
            ("GetMapID", quest_blob::get_map_id, 0),
            ("DrawAll", quest_blob::draw_all, 0),
            ("DrawBlob", quest_blob::draw_blob, 0),
            ("DrawNone", quest_blob::draw_none, 0),
            ("UpdateMouseOverTooltip", quest_blob::mouse_over, 0),
        ],
        "MapFrame" => &[
            (
                "SetArchBlobInsideAlpha",
                map_frames::set_arch_blob_inside_alpha,
                0,
            ),
            (
                "SetArchBlobInsideTexture",
                map_frames::set_arch_blob_inside_texture,
                0,
            ),
            (
                "SetArchBlobOutsideAlpha",
                map_frames::set_arch_blob_outside_alpha,
                0,
            ),
            (
                "SetArchBlobOutsideTexture",
                map_frames::set_arch_blob_outside_texture,
                0,
            ),
            (
                "SetArchBlobRingAlpha",
                map_frames::set_arch_blob_ring_alpha,
                0,
            ),
            (
                "SetArchBlobRingScalar",
                map_frames::set_arch_blob_ring_scalar,
                0,
            ),
            (
                "SetArchBlobRingTexture",
                map_frames::set_arch_blob_ring_texture,
                0,
            ),
            ("SetBlipTexture", map_frames::set_blip_texture, 0),
            (
                "SetCorpsePOIArrowTexture",
                map_frames::set_corpse_poi_arrow_texture,
                0,
            ),
            ("SetPOIArrowTexture", map_frames::set_poi_arrow_texture, 0),
            (
                "SetQuestBlobInsideAlpha",
                map_frames::set_quest_blob_inside_alpha,
                0,
            ),
            (
                "SetQuestBlobInsideTexture",
                map_frames::set_quest_blob_inside_texture,
                0,
            ),
            (
                "SetQuestBlobOutsideAlpha",
                map_frames::set_quest_blob_outside_alpha,
                0,
            ),
            (
                "SetQuestBlobOutsideTexture",
                map_frames::set_quest_blob_outside_texture,
                0,
            ),
            (
                "SetQuestBlobRingAlpha",
                map_frames::set_quest_blob_ring_alpha,
                0,
            ),
            (
                "SetQuestBlobRingScalar",
                map_frames::set_quest_blob_ring_scalar,
                0,
            ),
            (
                "SetQuestBlobRingTexture",
                map_frames::set_quest_blob_ring_texture,
                0,
            ),
            (
                "SetStaticPOIArrowTexture",
                map_frames::set_static_poi_arrow_texture,
                0,
            ),
            (
                "SetTaskBlobInsideAlpha",
                map_frames::set_task_blob_inside_alpha,
                0,
            ),
            (
                "SetTaskBlobInsideTexture",
                map_frames::set_task_blob_inside_texture,
                0,
            ),
            (
                "SetTaskBlobOutsideAlpha",
                map_frames::set_task_blob_outside_alpha,
                0,
            ),
            (
                "SetTaskBlobOutsideTexture",
                map_frames::set_task_blob_outside_texture,
                0,
            ),
            (
                "SetTaskBlobRingAlpha",
                map_frames::set_task_blob_ring_alpha,
                0,
            ),
            (
                "SetTaskBlobRingScalar",
                map_frames::set_task_blob_ring_scalar,
                0,
            ),
            (
                "SetTaskBlobRingTexture",
                map_frames::set_task_blob_ring_texture,
                0,
            ),
            ("SetToDefaults", map_frames::set_to_defaults, 0),
        ],
        "MessageFrame" => &[
            ("AddMessage", widgets_message_frame_add::add_message, 0),
            ("GetNumMessages", widgets_message_frame_add::num_messages, 0),
            ("GetMessageInfo", widgets_message_frame_add::message_info, 0),
            ("Clear", widgets_message_frame_getters::clear_text, 0),
            (
                "AddOnDisplayRefreshedCallback",
                widgets_message_frame_callbacks::add_on_display_refreshed_callback,
                0,
            ),
            ("AtBottom", widgets_message_frame_scroll::at_bottom, 0),
            ("AtTop", widgets_message_frame_scroll::at_top, 0),
            (
                "BackFillMessage",
                widgets_message_frame_add::backfill_message,
                0,
            ),
            ("ClearText", widgets_message_frame_getters::clear_text, 0),
            (
                "GetFadeDuration",
                widgets_message_frame_getters::get_fade_duration,
                0,
            ),
            (
                "GetFadePower",
                widgets_message_frame_getters::get_fade_power,
                0,
            ),
            ("GetFading", widgets_message_frame_getters::get_fading, 0),
            (
                "GetIndentedWordWrap",
                widgets_message_frame_getters::get_indented_word_wrap,
                0,
            ),
            (
                "GetInsertMode",
                widgets_message_frame_getters::get_insert_mode,
                0,
            ),
            (
                "GetMaxLines",
                widgets_message_frame_getters::get_max_lines,
                0,
            ),
            (
                "GetMaxScrollRange",
                widgets_message_frame_scroll::get_max_scroll_range,
                0,
            ),
            (
                "GetScrollOffset",
                widgets_message_frame_scroll::get_scroll_offset,
                0,
            ),
            (
                "GetTimeVisible",
                widgets_message_frame_getters::get_time_visible,
                0,
            ),
            (
                "HasMessageByID",
                widgets_message_frame_getters::has_message_by_id,
                0,
            ),
            (
                "IsScrollAllowed",
                widgets_message_frame_scroll::is_scroll_allowed,
                0,
            ),
            (
                "IsTextCopyable",
                widgets_message_frame_getters::is_text_copyable,
                0,
            ),
            (
                "MarkDisplayDirty",
                widgets_message_frame_callbacks::mark_display_dirty,
                0,
            ),
            ("PageDown", widgets_message_frame_scroll::page_down, 0),
            ("PageUp", widgets_message_frame_scroll::page_up, 0),
            (
                "ResetAllFadeTimes",
                widgets_message_frame_callbacks::reset_all_fade_times,
                0,
            ),
            (
                "ResetMessageFadeByID",
                widgets_message_frame_callbacks::reset_message_fade_by_id,
                0,
            ),
            ("ScrollDown", widgets_message_frame_scroll::scroll_down, 0),
            (
                "ScrollToBottom",
                widgets_message_frame_scroll::scroll_to_bottom,
                0,
            ),
            (
                "ScrollToTop",
                widgets_message_frame_scroll::scroll_to_top,
                0,
            ),
            ("ScrollUp", widgets_message_frame_scroll::scroll_up, 0),
            (
                "SetFadeDuration",
                widgets_message_frame_getters::set_fade_duration,
                0,
            ),
            (
                "SetFadePower",
                widgets_message_frame_getters::set_fade_power,
                0,
            ),
            ("SetFading", widgets_message_frame_getters::set_fading, 0),
            (
                "SetIndentedWordWrap",
                widgets_message_frame_getters::set_indented_word_wrap,
                0,
            ),
            (
                "SetInsertMode",
                widgets_message_frame_getters::set_insert_mode,
                0,
            ),
            (
                "SetMaxLines",
                widgets_message_frame_getters::set_max_lines,
                0,
            ),
            (
                "SetOnLineRightClickedCallback",
                widgets_message_frame_callbacks::set_on_line_right_clicked_callback,
                0,
            ),
            (
                "SetOnScrollChangedCallback",
                widgets_message_frame_callbacks::set_on_scroll_changed_callback,
                0,
            ),
            (
                "SetOnTextCopiedCallback",
                widgets_message_frame_callbacks::set_on_text_copied_callback,
                0,
            ),
            (
                "SetScrollAllowed",
                widgets_message_frame_scroll::set_scroll_allowed,
                0,
            ),
            (
                "SetScrollOffset",
                widgets_message_frame_scroll::set_scroll_offset,
                0,
            ),
            (
                "SetTextCopyable",
                widgets_message_frame_getters::set_text_copyable,
                0,
            ),
            (
                "SetTimeVisible",
                widgets_message_frame_getters::set_time_visible,
                0,
            ),
        ],
        "Minimap" => &[
            ("GetIconScale", map_frames::get_icon_scale, 120100),
            ("GetPingPosition", map_frames::get_ping_position, 0),
            ("GetZoom", map_frames::get_zoom, 0),
            ("GetZoomLevels", map_frames::get_zoom_levels, 0),
            ("SetIconScale", map_frames::set_icon_scale, 120100),
            ("SetIconTexture", map_frames::set_minimap_icon_texture, 0),
            ("SetMaskTexture", map_frames::set_minimap_mask_texture, 0),
            (
                "SetPlayerTexture",
                map_frames::set_minimap_player_texture,
                0,
            ),
            ("UpdateBlips", map_frames::update_blips, 0),
        ],
        "PlayerModel" => &[("SetUnit", widgets_model::set_unit, 0)],
        "Model" => &[
            ("SetPortraitZoom", widgets_model::set_portrait_zoom, 0),
            (
                "SetCamDistanceScale",
                widgets_model::set_cam_distance_scale,
                0,
            ),
            (
                "ApplySpellVisualKit",
                widgets_model::apply_spell_visual_kit,
                0,
            ),
            ("CanSetUnit", widgets_model::can_set_unit, 0),
            ("ClearModel", widgets_model::clear_model, 0),
            (
                "ClearScene",
                widgets_model_model_scene_actors::scene_clear_scene,
                0,
            ),
            (
                "GetActorAtIndex",
                widgets_model_model_scene_actors::scene_get_actor_at_index,
                0,
            ),
            (
                "GetActorByTag",
                widgets_model_model_scene_actors::scene_get_actor_by_tag,
                0,
            ),
            ("GetCameraDistance", widgets_model::get_camera_distance, 0),
            ("GetCameraFacing", widgets_model::get_camera_facing, 0),
            (
                "GetCameraFarClip",
                widgets_model_model_scene::scene_get_camera_far_clip,
                0,
            ),
            (
                "GetCameraFieldOfView",
                widgets_model_model_scene::scene_get_camera_field_of_view,
                0,
            ),
            (
                "GetCameraForward",
                widgets_model_model_scene::scene_get_camera_forward,
                0,
            ),
            (
                "GetCameraNearClip",
                widgets_model_model_scene::scene_get_camera_near_clip,
                0,
            ),
            (
                "GetCameraPosition",
                widgets_model_model_scene::scene_get_camera_position,
                0,
            ),
            (
                "GetCameraRight",
                widgets_model_model_scene::scene_get_camera_right,
                0,
            ),
            ("GetCameraRoll", widgets_model::get_camera_roll, 0),
            ("GetCameraTarget", widgets_model::get_camera_target, 0),
            (
                "GetCameraUp",
                widgets_model_model_scene::scene_get_camera_up,
                0,
            ),
            ("GetDisplayInfo", widgets_model::get_display_info, 0),
            ("GetDoBlend", widgets_model::get_do_blend, 0),
            ("GetFacing", widgets_model::get_facing, 0),
            (
                "GetFogColor",
                widgets_model_model_scene::scene_get_fog_color,
                0,
            ),
            ("GetFogFar", widgets_model_model_scene::scene_get_fog_far, 0),
            (
                "GetFogNear",
                widgets_model_model_scene::scene_get_fog_near,
                0,
            ),
            (
                "GetItemTransmogInfo",
                widgets_model_actor_transmog::get_preview,
                0,
            ),
            (
                "GetItemTransmogInfoList",
                widgets_model_actor_transmog::get_preview_list,
                0,
            ),
            (
                "GetKeepModelOnHide",
                widgets_model::get_keep_model_on_hide,
                0,
            ),
            (
                "GetLightAmbientColor",
                widgets_model_model_scene::scene_get_light_ambient_color,
                0,
            ),
            (
                "GetLightDiffuseColor",
                widgets_model_model_scene::scene_get_light_diffuse_color,
                0,
            ),
            (
                "GetLightDirection",
                widgets_model_model_scene::scene_get_light_direction,
                0,
            ),
            (
                "GetLightPosition",
                widgets_model_model_scene::scene_get_light_position,
                0,
            ),
            (
                "GetLightType",
                widgets_model_model_scene::scene_get_light_type,
                0,
            ),
            ("GetModel", widgets_model::get_model, 0),
            ("GetModelAlpha", widgets_model::get_model_alpha, 0),
            ("GetModelFileID", widgets_model::get_model_file_id, 0),
            ("GetModelScale", widgets_model::get_model_scale, 0),
            (
                "GetNumActors",
                widgets_model_model_scene_actors::scene_get_num_actors,
                0,
            ),
            (
                "GetParticleOverrideScale",
                widgets_model::get_particle_override_scale,
                0,
            ),
            ("GetPaused", widgets_model_model_scene::scene_get_paused, 0),
            ("GetPitch", widgets_model::get_actor_pitch, 0),
            ("GetPosition", widgets_model::get_position, 0),
            ("GetRoll", widgets_model::get_actor_roll, 0),
            ("GetShadowEffect", widgets_model::get_shadow_effect, 0),
            ("GetSheathed", widgets_model_actor_transmog::get_sheathed, 0),
            (
                "GetViewInsets",
                widgets_model_model_scene_actors::scene_get_view_insets,
                0,
            ),
            ("GetYaw", widgets_model::get_actor_yaw, 0),
            ("HasAnimation", widgets_model::has_animation, 0),
            (
                "IsAllowOverlappedModels",
                widgets_model_model_scene_actors::scene_is_allow_overlapped_models,
                0,
            ),
            (
                "IsLightVisible",
                widgets_model_model_scene::scene_is_light_visible,
                0,
            ),
            ("PlayAnimKit", widgets_model::play_anim_kit, 0),
            ("RefreshCamera", widgets_model::refresh_camera, 0),
            ("RefreshUnit", widgets_model::refresh_unit, 0),
            (
                "SetAllowOverlappedModels",
                widgets_model_model_scene::scene_set_allow_overlapped_models,
                0,
            ),
            ("SetAnimation", widgets_model::set_animation, 0),
            (
                "SetAnimationBlendOperation",
                widgets_model::actor_set_animation_blend_operation,
                0,
            ),
            ("SetCameraDistance", widgets_model::set_camera_distance, 0),
            ("SetCameraFacing", widgets_model::set_camera_facing, 0),
            (
                "SetCameraFarClip",
                widgets_model_model_scene::scene_set_camera_far_clip,
                0,
            ),
            (
                "SetCameraFieldOfView",
                widgets_model_model_scene::scene_set_camera_field_of_view,
                0,
            ),
            (
                "SetCameraNearClip",
                widgets_model_model_scene::scene_set_camera_near_clip,
                0,
            ),
            (
                "SetCameraOrientationByAxisVectors",
                widgets_model_model_scene::scene_set_camera_orientation_by_axis_vectors,
                0,
            ),
            (
                "SetCameraPosition",
                widgets_model_model_scene::scene_set_camera_position,
                0,
            ),
            ("SetCameraRoll", widgets_model::set_camera_roll, 0),
            ("SetCameraTarget", widgets_model::set_camera_target, 0),
            ("SetCreature", widgets_model::set_creature, 0),
            ("SetDoBlend", widgets_model::set_do_blend, 0),
            ("SetFacing", widgets_model::set_facing, 0),
            (
                "SetFogColor",
                widgets_model_model_scene::scene_set_fog_color,
                0,
            ),
            ("SetFogFar", widgets_model_model_scene::scene_set_fog_far, 0),
            (
                "SetFogNear",
                widgets_model_model_scene::scene_set_fog_near,
                0,
            ),
            ("SetItem", widgets_model::set_item, 0),
            ("SetItemAppearance", widgets_model::set_item_appearance, 0),
            (
                "SetItemTransmogInfo",
                widgets_model_actor_transmog::set_preview,
                0,
            ),
            (
                "SetKeepModelOnHide",
                widgets_model::set_keep_model_on_hide,
                0,
            ),
            (
                "SetLightAmbientColor",
                widgets_model_model_scene::scene_set_light_ambient_color,
                0,
            ),
            (
                "SetLightDiffuseColor",
                widgets_model_model_scene::scene_set_light_diffuse_color,
                0,
            ),
            (
                "SetLightDirection",
                widgets_model_model_scene::scene_set_light_direction,
                0,
            ),
            (
                "SetLightPosition",
                widgets_model_model_scene::scene_set_light_position,
                0,
            ),
            (
                "SetLightType",
                widgets_model_model_scene::scene_set_light_type,
                0,
            ),
            (
                "SetLightVisible",
                widgets_model_model_scene::scene_set_light_visible,
                0,
            ),
            ("SetModel", widgets_model::set_model, 0),
            ("SetModelAlpha", widgets_model::set_model_alpha, 0),
            (
                "SetModelByCreatureDisplayID",
                widgets_model::set_model_by_creature_display_id,
                0,
            ),
            ("SetModelScale", widgets_model::set_model_scale, 0),
            (
                "SetParticleOverrideScale",
                widgets_model::set_particle_override_scale,
                0,
            ),
            (
                "SetParticlesEnabled",
                widgets_model::set_particles_enabled,
                0,
            ),
            ("SetPitch", widgets_model::set_actor_pitch, 0),
            ("SetPosition", widgets_model::set_position, 0),
            (
                "SetResetCallback",
                widgets_model_model_scene_actors::scene_set_reset_callback,
                0,
            ),
            ("SetRoll", widgets_model::set_actor_roll, 0),
            ("SetRotation", widgets_model::set_rotation, 0),
            ("SetSequence", widgets_model::set_sequence, 0),
            ("SetSequenceTime", widgets_model::set_sequence_time, 0),
            ("SetShadowEffect", widgets_model::set_shadow_effect, 0),
            ("SetSheathed", widgets_model_actor_transmog::set_sheathed, 0),
            (
                "SetSheathedCategory",
                widgets_model_actor_transmog::set_sheathe_category,
                0,
            ),
            ("SetUseGBuffer", widgets_model::set_use_gbuffer, 0),
            (
                "SetViewInsets",
                widgets_model_model_scene_actors::scene_set_view_insets,
                0,
            ),
            (
                "SetViewTranslation",
                widgets_model_model_scene::scene_set_view_translation,
                0,
            ),
            ("SetYaw", widgets_model::set_actor_yaw, 0),
            ("StopAnimKit", widgets_model::stop_anim_kit, 0),
            (
                "TakeActor",
                widgets_model_model_scene_actors::scene_take_actor,
                0,
            ),
            (
                "TransformCameraSpaceToModelSpace",
                widgets_model::transform_camera_space_to_model_space,
                0,
            ),
            ("UndressSlot", widgets_model_actor_transmog::undress_slot, 0),
        ],
        "MovieFrame" => &[("EnableSubtitles", widgets_movie::enable_subtitles, 0)],
        "Region" => &[
            (
                "GetObjectTable",
                |s| {
                    let id = frame_id_from_stack(s, 1)?;
                    let object = crate::lua_api::methods::get_or_create_frame_fields(s, id);
                    object.into_stack(s)
                },
                0,
            ),
            ("HasScript", script_support::has_script, 0),
            (
                "SetRoundLayoutToNearestPixel",
                core_state_round_layout::set_round_layout,
                0,
            ),
            (
                "GetRoundLayoutToNearestPixel",
                core_state_round_layout::get_round_layout,
                0,
            ),
            ("SetAlphaGradient", misc_alpha_gradient::set, 0),
            ("ClearAlphaGradient", misc_alpha_gradient::clear, 0),
            (
                "HasAlphaGradient",
                misc_alpha_gradient::has_alpha_gradient,
                0,
            ),
            (
                "GetAlphaGradient",
                misc_alpha_gradient::get_alpha_gradient,
                120000,
            ),
            ("SetToDefaults", map_frames::set_to_defaults, 0),
            (
                "GetParentKey",
                button_anchor_hierarchy_hierarchy::get_parent_key,
                0,
            ),
            (
                "SetParentKey",
                button_anchor_hierarchy_hierarchy::set_parent_key,
                0,
            ),
            (
                "ClearParentKey",
                button_anchor_hierarchy_hierarchy::clear_parent_key,
                0,
            ),
            (
                "GetPointByName",
                button_anchor_hierarchy_anchors::get_point_by_name,
                0,
            ),
            (
                "CanBeAccessedInContext",
                access_restrictions::can_be_accessed_in_context,
                120000,
            ),
            (
                "HasAnyAccessRestrictions",
                access_restrictions::has_any_access_restrictions,
                120000,
            ),
            (
                "AddAccessRestrictions",
                access_restrictions::add_access_restrictions,
                120000,
            ),
            (
                "GetAccessRestrictions",
                access_restrictions::get_access_restrictions,
                120000,
            ),
            ("GetAlpha", core_state_alpha::get_alpha, 0),
            (
                "GetEffectiveAlpha",
                core_state_alpha::get_effective_alpha,
                0,
            ),
            (
                "GetEffectiveScale",
                core_state_scale::get_effective_scale,
                0,
            ),
            (
                "GetIgnoreParentAlpha",
                core_state_alpha::get_ignore_parent_alpha,
                0,
            ),
            (
                "GetIgnoreParentScale",
                core_state_scale::get_ignore_parent_scale,
                0,
            ),
            ("GetScale", core_state_scale::get_scale, 0),
            ("Intersects", core_state_region::intersects, 0),
            (
                "IsDrawLayerEnabled",
                core_state_region::is_draw_layer_enabled,
                0,
            ),
            (
                "IsIgnoringParentAlpha",
                core_state_alpha::is_ignoring_parent_alpha,
                0,
            ),
            (
                "IsIgnoringParentScale",
                core_state_scale::is_ignoring_parent_scale,
                0,
            ),
            ("IsObjectLoaded", core_state_region::is_object_loaded, 0),
            ("IsRectValid", core_state_region::is_rect_valid, 0),
            (
                "SetAlphaFromBoolean",
                core_state_alpha::set_alpha_from_boolean,
                0,
            ),
            (
                "SetDrawLayerEnabled",
                core_state_region::set_draw_layer_enabled,
                0,
            ),
            (
                "SetIgnoreParentAlpha",
                core_state_alpha::set_ignore_parent_alpha,
                0,
            ),
            (
                "SetIgnoreParentScale",
                core_state_scale::set_ignore_parent_scale,
                0,
            ),
            ("SetScale", core_state_scale::set_scale, 0),
            ("StopAnimating", core_state_region::stop_animating, 0),
        ],
        "Slider" => &[
            (
                "GetHorizontalScrollRange",
                widgets_slider::get_horizontal_scroll_range,
                0,
            ),
            (
                "GetMinMaxValues",
                widgets_slider::shared_get_min_max_values,
                0,
            ),
            (
                "GetObeyStepOnDrag",
                widgets_slider::get_obey_step_on_drag,
                0,
            ),
            ("GetOrientation", widgets_slider::get_orientation, 0),
            (
                "GetPanExtentPercentage",
                widgets_slider_scroll_controller::get_pan_extent_percentage,
                0,
            ),
            ("GetScrollChild", widgets_slider::get_scroll_child, 0),
            (
                "GetScrollPercentage",
                widgets_slider_scroll_controller::get_scroll_percentage,
                0,
            ),
            ("GetStepsPerPage", widgets_slider::get_steps_per_page, 0),
            (
                "GetThumbTexture",
                widgets_slider_thumb_texture::get_thumb_texture,
                0,
            ),
            ("GetValue", widgets_slider::shared_get_value, 0),
            ("GetValueStep", widgets_slider::get_value_step, 0),
            (
                "GetVerticalScrollRange",
                widgets_slider::get_vertical_scroll_range,
                0,
            ),
            (
                "GetVisibleExtentPercentage",
                widgets_slider_scroll_controller::get_visible_extent_percentage,
                0,
            ),
            (
                "SetObeyStepOnDrag",
                widgets_slider::set_obey_step_on_drag,
                0,
            ),
            ("SetOrientation", widgets_slider::set_orientation, 0),
            (
                "SetPanExtentPercentage",
                widgets_slider_scroll_controller::set_pan_extent_percentage,
                0,
            ),
            ("SetStepsPerPage", widgets_slider::set_steps_per_page, 0),
            (
                "SetVisibleExtentPercentage",
                widgets_slider_scroll_controller::set_visible_extent_percentage,
                0,
            ),
        ],
        "StatusBar" => &[
            ("SetOrientation", widgets_statusbar::set_orientation, 0),
            ("GetOrientation", widgets_statusbar::get_orientation, 0),
            ("GetFillStyle", widgets_statusbar::get_fill_style, 0),
            (
                "GetInterpolatedValue",
                widgets_statusbar::get_interpolated_value,
                0,
            ),
            ("GetRenderMode", widgets_statusbar::get_render_mode, 120100),
            (
                "GetRotatesTexture",
                widgets_statusbar::get_rotates_texture,
                0,
            ),
            (
                "GetStatusBarColor",
                widgets_statusbar::get_status_bar_color,
                0,
            ),
            (
                "GetStatusBarDesaturated",
                widgets_statusbar::get_status_bar_desaturated,
                0,
            ),
            (
                "GetStatusBarDesaturation",
                widgets_statusbar::get_status_bar_desaturation,
                0,
            ),
            (
                "GetStatusBarTexture",
                widgets_statusbar::get_status_bar_texture,
                0,
            ),
            ("GetTimerDuration", widgets_statusbar::get_timer_duration, 0),
            ("IsInterpolating", widgets_statusbar::is_interpolating, 0),
            (
                "IsStatusBarDesaturated",
                widgets_statusbar::is_status_bar_desaturated,
                0,
            ),
            ("SetColorFill", widgets_statusbar::set_color_fill, 0),
            ("SetFillStyle", widgets_statusbar::set_fill_style, 0),
            ("SetRenderMode", widgets_statusbar::set_render_mode, 120100),
            ("SetReverseFill", widgets_statusbar::set_reverse_fill, 0),
            (
                "SetRotatesTexture",
                widgets_statusbar::set_rotates_texture,
                0,
            ),
            (
                "SetStatusBarColor",
                widgets_statusbar::set_status_bar_color,
                0,
            ),
            (
                "SetStatusBarDesaturated",
                widgets_statusbar::set_desaturated,
                0,
            ),
            (
                "SetStatusBarDesaturation",
                widgets_statusbar::set_desaturation,
                0,
            ),
            (
                "SetToTargetValue",
                widgets_statusbar::set_to_target_value,
                0,
            ),
        ],
        "Texture" => &[
            (
                "SetTextureSliceMargins",
                widgets_texture_coords::set_texture_slice_margins,
                0,
            ),
            ("SetTexCoord", widgets_texture_coords::set_tex_coord, 0),
            ("SetBlendMode", widgets_texture_coords::set_blend_mode, 0),
            (
                "AddMaskTexture",
                button_anchor_hierarchy_hierarchy::add_mask_texture,
                0,
            ),
            (
                "GetMaskTexture",
                button_anchor_hierarchy_hierarchy::get_mask_texture,
                0,
            ),
            (
                "GetNumMaskTextures",
                button_anchor_hierarchy_hierarchy::get_num_mask_textures,
                0,
            ),
            (
                "RemoveMaskTexture",
                button_anchor_hierarchy_hierarchy::remove_mask_texture,
                0,
            ),
            (
                "ClearRadialProgressBar",
                widgets_texture_radial::clear_radial_progress_bar,
                120100,
            ),
            ("ClearSVG", widgets_texture_radial::clear_svg, 120100),
            (
                "ClearTextureSlice",
                widgets_texture_coords::clear_texture_slice,
                0,
            ),
            (
                "ClearVertexOffsets",
                widgets_texture_coords::clear_vertex_offsets,
                0,
            ),
            ("GetAtlas", widgets_texture_atlas::get_atlas, 0),
            ("GetBlendMode", widgets_texture_coords::get_blend_mode, 0),
            (
                "GetDesaturation",
                widgets_texture_color::get_desaturation,
                0,
            ),
            (
                "GetDrawLayer",
                widgets_texture_draw_shadow::get_draw_layer,
                0,
            ),
            ("GetHorizTile", widgets_texture_coords::get_horiz_tile, 0),
            (
                "GetRadialProgressBarEndOffset",
                widgets_texture_radial::get_radial_progress_bar_end_offset,
                120100,
            ),
            (
                "GetRadialProgressBarFeather",
                widgets_texture_radial::get_radial_progress_bar_feather,
                120100,
            ),
            (
                "GetRadialProgressBarPercent",
                widgets_texture_radial::get_radial_progress_bar_percent,
                120100,
            ),
            (
                "GetRadialProgressBarReverse",
                widgets_texture_radial::get_radial_progress_bar_reverse,
                120100,
            ),
            (
                "GetRadialProgressBarStartOffset",
                widgets_texture_radial::get_radial_progress_bar_start_offset,
                120100,
            ),
            (
                "GetRotation",
                widgets_texture_rotation_mask::get_rotation,
                0,
            ),
            (
                "GetSVGFileID",
                widgets_texture_radial::get_svg_file_id,
                120100,
            ),
            (
                "GetShadowColor",
                widgets_texture_draw_shadow::get_shadow_color,
                0,
            ),
            (
                "GetShadowOffset",
                widgets_texture_draw_shadow::get_shadow_offset,
                0,
            ),
            ("GetTexCoord", widgets_texture_coords::get_tex_coord, 0),
            (
                "GetTexelSnappingBias",
                widgets_texture_coords::get_texel_snapping_bias,
                0,
            ),
            (
                "GetTextureFileID",
                widgets_texture_atlas::get_texture_file_id,
                0,
            ),
            (
                "GetTextureFilePath",
                widgets_texture_atlas::get_texture_file_path,
                0,
            ),
            (
                "GetTextureSliceMargins",
                widgets_texture_coords::get_texture_slice_margins,
                0,
            ),
            (
                "GetTextureSliceMode",
                widgets_texture_coords::get_texture_slice_mode,
                0,
            ),
            ("GetThickness", widgets_texture_coords::get_thickness, 0),
            ("GetVertTile", widgets_texture_coords::get_vert_tile, 0),
            ("GetVertexColor", widgets_texture_color::get_vertex_color, 0),
            (
                "GetVertexOffset",
                widgets_texture_coords::get_vertex_offset,
                0,
            ),
            ("HasSVG", widgets_texture_radial::has_svg, 120100),
            (
                "IsBlockingLoadRequested",
                widgets_texture_blocking_loads::is_blocking_load_requested,
                0,
            ),
            ("IsDesaturated", widgets_texture_color::is_desaturated, 0),
            (
                "IsSnappingToPixelGrid",
                widgets_texture_coords::is_snapping_to_pixel_grid,
                0,
            ),
            ("ResetTexCoord", widgets_texture_coords::reset_tex_coord, 0),
            (
                "SetBlockingLoadsRequested",
                widgets_texture_blocking_loads::set_blocking_loads_requested,
                0,
            ),
            (
                "SetColorTexture",
                widgets_texture_color::set_color_texture,
                0,
            ),
            ("SetDesaturated", widgets_texture_color::set_desaturated, 0),
            (
                "SetDesaturation",
                widgets_texture_color::set_desaturation,
                0,
            ),
            (
                "SetDrawLayer",
                widgets_texture_draw_shadow::set_draw_layer,
                0,
            ),
            (
                "SetGradient",
                widgets_texture_rotation_mask::set_gradient,
                0,
            ),
            ("SetHorizTile", widgets_texture_coords::set_horiz_tile, 0),
            (
                "SetRadialProgressBarEndOffset",
                widgets_texture_radial::set_radial_progress_bar_end_offset,
                120100,
            ),
            (
                "SetRadialProgressBarFeather",
                widgets_texture_radial::set_radial_progress_bar_feather,
                120100,
            ),
            (
                "SetRadialProgressBarPercent",
                widgets_texture_radial::set_radial_progress_bar_percent,
                120100,
            ),
            (
                "SetRadialProgressBarReverse",
                widgets_texture_radial::set_radial_progress_bar_reverse,
                120100,
            ),
            (
                "SetRadialProgressBarStartOffset",
                widgets_texture_radial::set_radial_progress_bar_start_offset,
                120100,
            ),
            ("SetRadians", widgets_texture_rotation_mask::set_rotation, 0),
            (
                "SetRotation",
                widgets_texture_rotation_mask::set_rotation,
                0,
            ),
            ("SetSVG", widgets_texture_radial::set_svg, 120100),
            (
                "SetSecurityDisableSetText",
                widgets_texture_draw_shadow::set_security_disable_set_text,
                0,
            ),
            (
                "SetShadowColor",
                widgets_texture_draw_shadow::set_shadow_color,
                0,
            ),
            (
                "SetShadowOffset",
                widgets_texture_draw_shadow::set_shadow_offset,
                0,
            ),
            (
                "SetSnapToPixelGrid",
                widgets_texture_coords::set_snap_to_pixel_grid,
                0,
            ),
            (
                "SetSpriteSheetCell",
                widgets_texture_rotation_mask::set_sprite_sheet_cell,
                0,
            ),
            (
                "SetTexelSnappingBias",
                widgets_texture_coords::set_texel_snapping_bias,
                0,
            ),
            (
                "SetTextureSliceMode",
                widgets_texture_coords::set_texture_slice_mode,
                0,
            ),
            ("SetThickness", widgets_texture_coords::set_thickness, 0),
            ("SetVertTile", widgets_texture_coords::set_vert_tile, 0),
            ("SetVertexColor", widgets_texture_color::set_vertex_color, 0),
            (
                "SetVertexColorFromBoolean",
                widgets_texture_color::set_vertex_color_from_boolean,
                120000,
            ),
            (
                "SetVertexOffset",
                widgets_texture_coords::set_vertex_offset,
                0,
            ),
            (
                "SetVisualRadialProgressBarMode",
                widgets_texture_radial::set_visual_radial_progress_bar_mode,
                120100,
            ),
            ("SetVisuals", widgets_texture_rotation_mask::set_visuals, 0),
        ],
        _ => &[],
    };
    for &(name, func, version) in methods {
        let enabled = {
            let s = super::sim(state)?;
            version == 0
                || (s.profile.source_family == crate::SourceFamily::Mainline
                    && s.profile.interface_version >= version)
        };
        if enabled {
            crate::bridge::table_set_rust_fn(state, mt, name, func)?;
        }
    }
    Ok(0)
}
