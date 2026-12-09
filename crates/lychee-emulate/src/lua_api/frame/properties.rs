// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/mod.rs, GPL-3.0-only).
use super::*;
use crate::bridge::IntoStack;

pub(super) fn guard(state: &mut LuaState) -> LuaResult<u32> {
    let index = id(state, stack_val(state, 1))?;
    let sim = sim(state)?;
    let f = sim
        .widgets
        .get(index)
        .ok_or_else(|| runtime_error("unknown frame"))?;
    if f.forbidden || f.full_lockdown || !f.access_allowed || f.is_protected && sim.world.in_combat
    {
        return Err(runtime_error("protected frame operation"));
    }
    Ok(0)
}
pub(super) fn visibility(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::super::methods::frame_id_from_stack(state, 1)?;
    if !stack_val(state, 2).is_nil() {
        guard(state)?;
        let shown = bool::from_stack(state, 2)?;
        let ids = {
            let s = sim(state)?;
            s.widgets
                .iter_ids()
                .map(|id| (id, s.widgets.is_ancestor_visible(id)))
                .collect::<Vec<_>>()
        };
        sim_mut(state)?.widgets.set_visible(index, shown);
        for (id, was) in ids {
            let now = sim(state)?.widgets.is_ancestor_visible(id);
            if now != was {
                sim_mut(state)?.top_level_visibility(id, now);
                fire(state, id, if now { "OnShow" } else { "OnHide" }, &[])?;
            }
        }
    }
    let sim = sim(state)?;
    let visible = sim.widgets.is_ancestor_visible(index);
    let shown = sim.widgets.get(index).unwrap().visible;
    drop(sim);
    state.push(Val::Bool(shown));
    state.push(Val::Bool(visible));
    Ok(2)
}
pub(super) fn get_point(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::super::methods::frame_id_from_stack(state, 1)?;
    let n = Option::<i32>::from_stack(state, 2)?.unwrap_or(1);
    let sim = sim(state)?;
    let f = sim.widgets.get(index).unwrap();
    let Some(a) = f.anchors.get(n.saturating_sub(1) as usize).cloned() else {
        return Ok(0);
    };
    let target = a.relative_to_id.map(|i| i as u64).or(f.parent_id);
    drop(sim);
    let first = create_string(state, a.point.as_str());
    let second = target.map_or(Val::Nil, |id| reference(state, id));
    let third = create_string(state, a.relative_point.as_str());
    for v in [
        first,
        second,
        third,
        Val::Num(a.x_offset.into()),
        Val::Num(a.y_offset.into()),
    ] {
        state.push(v);
    }
    Ok(5)
}

pub(super) fn property(state: &mut LuaState) -> LuaResult<u32> {
    let index = id(state, stack_val(state, 1))?;
    let key = String::from_stack(state, 2)?;
    if key != "Forbidden" && key != "Protected" {
        super::super::methods::frame_id_from_stack(state, 1)?;
    }
    let set = state.top - state.base >= 3;
    if set {
        guard(state)?;
    }
    if set && (key == "Atlas" || key == "Texture") {
        let raw = stack_val(state, 3);
        if lychee_lua_vm::table_security::is_secret_value(state, raw) {
            return Err(runtime_error("secret texture argument"));
        }
        let text = if let Val::Str(_) = raw {
            val_to_string(state, raw)
        } else {
            None
        };
        let mut s = sim_mut(state)?;
        let atlas = if key == "Atlas" {
            text.as_deref()
                .and_then(|n| match s.data_provider.atlas_by_name(n) {
                    crate::DataLookup::Found { value, .. } => Some(value),
                    _ => None,
                })
        } else {
            None
        };
        let slice = atlas
            .as_ref()
            .and_then(|a| match s.data_provider.atlas_slice(&a.name) {
                crate::DataLookup::Found { value, .. } => Some(value),
                _ => None,
            });
        let f = s.widgets.get_mut_visual(index).unwrap();
        if key == "Atlas" && text.is_some() && atlas.is_none() {
            return Ok(0);
        }
        f.color_texture = None;
        f.texture_source_dimensions = None;
        f.atlas = None;
        f.texture = None;
        f.texture_file_data_id = None;
        f.atlas_tex_coords = None;
        if let Some(a) = atlas {
            f.texture_source_dimensions = Some((a.width, a.height));
            f.horiz_tile = a.tiles_horizontally;
            f.vert_tile = a.tiles_vertically;
            if let Some(slice) = slice {
                f.texture_slice_margins = (
                    slice.left as f32,
                    slice.right as f32,
                    slice.top as f32,
                    slice.bottom as f32,
                );
                f.texture_slice_mode = i32::from(slice.tiled);
            }
            f.texture = Some(a.file);
            f.atlas = text;
            f.texture_file_data_id = Some(a.file_data_id.into());
            f.tex_coords = Some((
                a.left_tex_coord,
                a.right_tex_coord,
                a.top_tex_coord,
                a.bottom_tex_coord,
            ));
            f.atlas_tex_coords = f.tex_coords;
            if bool::from_stack(state, 4).unwrap_or(false) {
                f.width = a.width as f32;
                f.height = a.height as f32;
            }
        } else if let Val::Num(n) = raw {
            f.texture_file_data_id = Some(n as i64);
        } else {
            f.texture = text;
        }
        s.widgets.mark_rect_dirty(index);
        return Ok(0);
    }
    if !set && key == "Texture" {
        native::secret_origin::require_texture_readable(state, index)?;
        let num = sim(state)?
            .widgets
            .get(index)
            .and_then(|f| f.texture_file_data_id);
        if let Some(num) = num {
            return (num as f64).into_stack(state);
        }
    }
    if !set && (key == "Width" || key == "Height") {
        native::secret_origin::require_geometry_readable(state, index)?;
        let mut s = sim_mut(state)?;
        s.resolve_rect_if_dirty(index);
        let (w, h) = s.widgets.resolved_size(index);
        drop(s);
        return if key == "Width" { w } else { h }.into_stack(state);
    }
    if !set {
        match key.as_str() {
            "Width" | "Height" => native::secret_origin::require_geometry_readable(state, index)?,
            "CooldownRemaining" => native::secret_origin::require_timing_readable(state, index)?,
            "Texture" | "Atlas" => native::secret_origin::require_texture_readable(state, index)?,
            _ => {}
        }
    }
    let mut sim = sim_mut(state)?;
    macro_rules! set_fields{
        ($frame:ident,$($name:literal:$field:ident:$ty:ty),* $(,)?)=>{match key.as_str(){
            $($name=>{ $frame.$field=<$ty>::from_stack(state,3)?; true },)*
            _=>false
        }}
    }
    macro_rules! get_fields{
        ($frame:ident,$($name:literal:$field:ident:$ty:ty),* $(,)?)=>{match key.as_str(){
            $($name=>{let v=$frame.$field.clone();drop(sim);return v.into_stack(state);},)*
            _=>{}
        }}
    }
    macro_rules! frame_fields{
        ($method:ident,$frame:ident)=>{$method!($frame,
            "Width":width:f32,
            "Height":height:f32,
            "Scale":scale:f32,
            "Alpha":alpha:f32,
            "FrameLevel":frame_level:i32,
            "Text":text:Option<String>,
            "Texture":texture:Option<String>,
            "Atlas":atlas:Option<String>,
            "Font":font:Option<String>,
            "FontSize":font_size:f32,
            "Mouse":mouse_enabled:bool,
            "Wheel":mouse_wheel_enabled:bool,
            "Keyboard":keyboard_enabled:bool,
            "PropagateKeyboardInput":propagate_keyboard_input:bool,
            "Movable":movable:bool,
            "Resizable":resizable:bool,
            "ClampedToScreen":clamped_to_screen:bool,
            "UserPlaced":user_placed:bool,
            "Rotation":rotation:f32,
            "WordWrap":word_wrap:bool,
            "IgnoreParentScale":ignore_parent_scale:bool,
            "IgnoreParentAlpha":ignore_parent_alpha:bool,
            "Toplevel":toplevel:bool,
            "Value":slider_value:f64,
            "Min":slider_min:f64,
            "Max":slider_max:f64,
            "ValueStep":slider_step:f64,
            "Orientation":slider_orientation:String,
            "CursorPosition":editbox_cursor_pos:i32,
            "MaxLetters":editbox_max_letters:i32,
            "MaxBytes":editbox_max_bytes:i32,
            "MultiLine":editbox_multi_line:bool,
            "AutoFocus":editbox_auto_focus:bool,
            "Numeric":editbox_numeric:bool,
            "Password":editbox_password:bool,
            "Focus":editbox_focused:bool,
            "VerticalScroll":scroll_vertical:f64,
            "HorizontalScroll":scroll_horizontal:f64,
            "MaskTexture":minimap_mask_texture:Option<String>,
            "PlayerTexture":minimap_player_texture:Option<String>,
            "BlipTexture":minimap_blip_texture:Option<String>,
            "IconTexture":minimap_icon_texture:Option<String>,
            "CooldownStart":cooldown_start:f64,
            "CooldownDuration":cooldown_duration:f64,
            "DrawSwipe":cooldown_draw_swipe:bool,
            "DrawEdge":cooldown_draw_edge:bool,
            "DrawBling":cooldown_draw_bling:bool,
            "Reverse":cooldown_reverse:bool,
            "HideCountdownNumbers":cooldown_hide_countdown:bool,
            "BarValue":statusbar_value:f64,
            "BarMin":statusbar_min:f64,
            "BarMax":statusbar_max:f64,
            "ReverseFill":statusbar_reverse_fill:bool,
        )}
    }
    if set {
        let f = sim
            .widgets
            .get_mut(index)
            .ok_or_else(|| runtime_error("unknown frame"))?;
        if key == "Text"
            && f.widget_type == WidgetType::EditBox
            && f.editbox_security_disable_set_text
            && !lychee_lua_vm::api::state_is_secure(state)
        {
            return Err(runtime_error("protected edit box text"));
        }
        if !frame_fields!(set_fields, f) {
            match key.as_str() {
                "FontFlags" => {
                    f.font_outline =
                        crate::widget::TextOutline::from_wow_str(&String::from_stack(state, 3)?);
                }
                "JustifyH" | "JustifyV" => {
                    let value =
                        crate::widget::TextJustify::from_wow_str(&String::from_stack(state, 3)?);
                    if key == "JustifyH" {
                        f.justify_h = value
                    } else {
                        f.justify_v = value
                    }
                }
                "TextColor" | "ShadowColor" => {
                    let c = crate::widget::Color::new(
                        f32::from_stack(state, 3)?,
                        f32::from_stack(state, 4)?,
                        f32::from_stack(state, 5)?,
                        Option::<f32>::from_stack(state, 6)?.unwrap_or(1.),
                    );
                    if key == "TextColor" {
                        f.text_color = c
                    } else {
                        f.shadow_color = c
                    }
                }
                "ShadowOffset" => {
                    f.shadow_offset = (f32::from_stack(state, 3)?, f32::from_stack(state, 4)?);
                }
                "Enabled" => {
                    f.attributes.insert(
                        "__enabled".into(),
                        crate::widget::AttributeValue::Boolean(bool::from_stack(state, 3)?),
                    );
                }
                "ButtonState" => {
                    f.button_state =
                        u8::from(String::from_stack(state, 3)?.eq_ignore_ascii_case("PUSHED"));
                }
                "FrameStrata" => {
                    f.frame_strata =
                        crate::widget::FrameStrata::from_str(&String::from_stack(state, 3)?)
                            .ok_or_else(|| runtime_error("invalid strata"))?
                }
                "DrawLayer" => {
                    f.draw_layer =
                        crate::widget::DrawLayer::from_str(&String::from_stack(state, 3)?)
                            .ok_or_else(|| runtime_error("invalid draw layer"))?
                }
                _ => return Err(runtime_error("read-only frame property")),
            }
        }
        if key == "Width" {
            f.width_is_text_auto = false;
        }
        if key == "Height" {
            f.height_is_text_auto = false;
        }
        if key == "Text" && f.widget_type == WidgetType::EditBox {
            f.mark_editbox_text_changed(Some(false));
        }
        if key == "FrameLevel" || key == "FrameStrata" {
            if key == "FrameLevel" {
                f.has_fixed_frame_level = true;
            } else {
                f.has_fixed_frame_strata = true;
            }
            native::propagate_frame_order(&mut sim.widgets, index);
        } else if matches!(
            key.as_str(),
            "Alpha" | "Scale" | "IgnoreParentScale" | "IgnoreParentAlpha"
        ) {
            let p = f.parent_id.and_then(|p| sim.widgets.get(p));
            let (a, s) = p.map_or((1., 1.), |f| (f.effective_alpha, f.effective_scale));
            sim.widgets.propagate_effective_alpha(index, a);
            sim.widgets.propagate_effective_scale(index, s);
        }
        sim.widgets.mark_rect_dirty(index);

        return Ok(0);
    }
    let f = sim
        .widgets
        .get(index)
        .ok_or_else(|| runtime_error("unknown frame"))?;
    frame_fields!(get_fields, f);
    macro_rules! push {
        ($v:expr) => {{
            let v = $v;
            drop(sim);
            v.into_stack(state)
        }};
    }
    match key.as_str() {
        "JustifyH" => push!(f.justify_h.as_h_str().to_owned()),
        "JustifyV" => push!(f.justify_v.as_v_str().to_owned()),
        "TextColor" | "ShadowColor" => {
            let c = if key == "TextColor" {
                f.text_color
            } else {
                f.shadow_color
            };
            push!((c.r as f64, c.g as f64, c.b as f64, c.a as f64))
        }
        "ShadowOffset" => push!((f.shadow_offset.0 as f64, f.shadow_offset.1 as f64)),
        "MouseOver" => push!(sim.is_hovered(index)),
        "Enabled" => push!(crate::scene_emit::enabled(f)),
        "ButtonState" => push!(if f.button_state == 1 || sim.is_pressed(index) {
            "PUSHED".to_owned()
        } else {
            "NORMAL".to_owned()
        }),
        "CooldownRemaining" => push!(f.cooldown_remaining_seconds(sim.clock.seconds())),
        "ObjectType" => push!(f.object_type_name.clone()),
        "Name" => push!(f.name.clone()),
        "FrameStrata" => push!(f.frame_strata.as_str().to_string()),
        "DrawLayer" => push!(f.draw_layer.as_str().to_string()),
        "NumPoints" => push!(f.anchors.len() as i32),
        "EffectiveAlpha" => push!(f.effective_alpha),
        "EffectiveScale" => push!(f.effective_scale),
        "Protected" => push!(f.is_protected),
        "Forbidden" => push!(f.forbidden),
        "StringWidth" | "StringHeight" => {
            let req = crate::TextMeasureRequest {
                text: f.text.as_deref().unwrap_or(""),
                font_key: f.font.as_deref().unwrap_or(""),
                font_height: f.font_size,
                max_width: f.text_width_is_constrained().then_some(f.width),
                word_wrap: f.word_wrap,
            };
            let m = sim.text_measurer.measure(&req);
            push!(if key == "StringWidth" {
                m.width
            } else {
                m.height
            })
        }
        _ => Err(runtime_error("unknown frame property")),
    }
}
