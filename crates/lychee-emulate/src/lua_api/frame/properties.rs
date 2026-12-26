// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/mod.rs, GPL-3.0-only).
use super::*;
use crate::bridge::IntoStack;

// ForbiddenAspect values are published in ForbiddenAspectConstantsDocumentation.
pub(super) fn check_script_binding(state: &mut LuaState) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state) {
        let id = super::super::methods::frame_id_from_stack(state, 1)?;
        if sim(state)?
            .widgets
            .get(id)
            .is_some_and(|f| f.forbidden_aspects & 2 != 0)
        {
            return Err(runtime_error("forbidden aspect: ScriptBindings"));
        }
    }
    Ok(0)
}
pub(super) fn get_forbidden_aspects(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::methods::frame_id_from_stack(state, 1)?;
    let mask = sim(state)?.widgets.get(id).unwrap().forbidden_aspects;
    state.push(Val::Num(mask as f64));
    Ok(1)
}
// Secret aspects used by Retail aura display elements.
pub(super) fn add_secret_aspect(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::methods::frame_id_from_stack(state, 1)?;
    let mask = u32::from_stack(state, 2)?;
    const SUPPORTED: u32 = 8 | 32 | 128 | 2048 | 8192 | 16384 | 32768;
    if mask & !SUPPORTED != 0 {
        return Err(runtime_error(format!(
            "unsupported secret aspect mask {mask}"
        )));
    }
    let mut host = sim_mut(state)?;
    let frame = host
        .widgets
        .get_mut(id)
        .ok_or_else(|| runtime_error("unknown frame"))?;
    if !frame.prevent_secret_values {
        frame.explicit_secret_aspects |= mask;
    }
    Ok(0)
}
pub(super) fn has_secret_aspect(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::methods::frame_id_from_stack(state, 1)?;
    let filter = if state.top == state.base + 1 {
        u32::MAX
    } else {
        u32::from_stack(state, 2)?
    };
    let has = sim(state)?
        .widgets
        .get(id)
        .is_some_and(|f| f.explicit_secret_aspects & filter != 0);
    state.push(Val::Bool(has));
    Ok(1)
}
pub(super) const REMOVE_SECRET_ASPECTS: u64 = 512;
pub(super) const CHANGE_PARENT: u64 = 1024;

pub(super) fn layout_script_allowed(state: &mut LuaState) -> LuaResult<u32> {
    let frame = id(state, stack_val(state, 1))?;
    let restricted = sim(state)?.widgets.get(frame).is_some_and(|f| {
        f.forbidden_aspects & crate::widget::UNTRUSTED_LAYOUT_SCRIPT_EXECUTION != 0
    });
    let callback = stack_val(state, 2);
    let allowed = !restricted
        || matches!(callback, Val::Function(f) if lychee_lua_vm::stdlib::taint::get_closure_taint(state, f).is_none());
    allowed.into_stack(state)
}

pub(super) fn inheritable_aspects(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::super::methods::frame_id_from_stack(state, 1)?;
    let path = u32::from_stack(state, 2)?;
    let host = sim(state)?;
    let f = host.widgets.get(index).unwrap();
    let mask = match path {
        0 => f.inheritable_forbidden_aspects_parent,
        1 => f.inheritable_forbidden_aspects_layout,
        _ => return Err(runtime_error("invalid ScriptObjectPropagationPath")),
    };
    drop(host);
    state.push(Val::Num(mask as f64));
    Ok(1)
}

pub(super) fn require_aspect_absent(
    state: &LuaState,
    id: u64,
    mask: u64,
    name: &str,
) -> LuaResult<()> {
    if !lychee_lua_vm::api::state_is_secure(state)
        && sim(state)?
            .widgets
            .get(id)
            .is_some_and(|f| f.forbidden_aspects & mask != 0)
    {
        return Err(runtime_error(format!("forbidden aspect: {name}")));
    }
    Ok(())
}
pub(super) fn add_forbidden_aspects(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::methods::frame_id_from_stack(state, 1)?;
    let mut mask = 0;
    for index in 2..=(state.top - state.base) as i32 {
        mask |= u32::from_stack(state, index)? as u64;
    }
    let layout = crate::widget::UNTRUSTED_LAYOUT_SCRIPT_EXECUTION;
    if mask & !(3 | layout | REMOVE_SECRET_ASPECTS | CHANGE_PARENT) != 0 {
        return Err(runtime_error(format!(
            "unsupported forbidden aspect mask {mask}"
        )));
    }
    if mask != 0 {
        let mut host = sim_mut(state)?;
        if mask & layout != 0 {
            host.widgets.restrict_layout_scripts(id);
        }
        host.widgets.get_mut(id).unwrap().forbidden_aspects |= mask | 1;
    }
    Ok(0)
}
pub(super) fn guard(state: &mut LuaState) -> LuaResult<u32> {
    let index = id(state, stack_val(state, 1))?;
    let sim = sim(state)?;
    let f = sim
        .widgets
        .get(index)
        .ok_or_else(|| runtime_error("unknown frame"))?;
    if (f.forbidden && !lychee_lua_vm::api::state_is_secure(state))
        || f.full_lockdown
        || !f.access_allowed
        || f.is_protected && sim.world.in_combat
    {
        return Err(runtime_error("protected frame operation"));
    }
    Ok(0)
}
pub(super) fn mouse_over(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::super::methods::frame_id_from_stack(state, 1)?;
    let offset = |slot: i32| -> LuaResult<f32> {
        Ok(Option::<f64>::from_stack(state, slot)?.unwrap_or(0.0) as f32)
    };
    let offsets = (offset(2)?, offset(3)?, offset(4)?, offset(5)?);
    let over = sim(state)?.is_mouse_over(index, offsets);
    state.push(Val::Bool(over));
    Ok(1)
}
pub(super) fn visibility(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::super::methods::frame_id_from_stack(state, 1)?;
    let explicit_set = matches!(stack_val(state, 3), Val::Bool(true));
    if explicit_set || !stack_val(state, 2).is_nil() {
        guard(state)?;
        let value = stack_val(state, 2);
        let secret = lychee_lua_vm::table_security::is_secret_value(state, value);
        let value = lychee_lua_vm::table_security::unwrap_secret(state, value)?;
        let shown = !matches!(value, Val::Bool(false) | Val::Nil);
        if secret
            && sim(state)?
                .widgets
                .get(index)
                .is_some_and(|f| f.prevent_secret_values)
        {
            return Err(runtime_error("widget prevents secret values"));
        }
        sim_mut(state)?.widgets.get_mut(index).unwrap().secret_shown = secret;
        let ids = {
            let s = sim(state)?;
            if s.widgets.get(index).is_some_and(|f| f.visible == shown) {
                Vec::new()
            } else {
                let mut ids = native::collect_descendants(&s.widgets, index, false);
                ids.sort_unstable();
                ids.into_iter()
                    .map(|id| (id, s.widgets.is_ancestor_visible(id)))
                    .collect()
            }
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
    let f = sim.widgets.get(index).unwrap();
    let shown = f.visible;
    let secret = f.secret_shown || f.explicit_secret_aspects & 32 != 0;
    let mut parent = f.parent_id;
    let mut secret_visible = secret;
    while let Some(f) = parent.and_then(|id| sim.widgets.get(id)) {
        secret_visible |= f.secret_shown || f.explicit_secret_aspects & 32 != 0;
        parent = f.parent_id;
    }
    drop(sim);
    let first = if secret {
        lychee_lua_vm::table_security::wrap_host_secret_bool(state, shown)
    } else {
        Val::Bool(shown)
    };
    state.push(first);
    let second = if secret_visible {
        lychee_lua_vm::table_security::wrap_host_secret_bool(state, visible)
    } else {
        Val::Bool(visible)
    };
    state.push(second);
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

fn set_changed<T: PartialEq>(field: &mut T, value: T) -> bool {
    let changed = *field != value;
    *field = value;
    changed
}

pub(super) fn property(state: &mut LuaState) -> LuaResult<u32> {
    let index = id(state, stack_val(state, 1))?;
    let key = String::from_stack(state, 2)?;
    if key == "Forbidden" && !stack_val(state, 3).is_nil() {
        if lychee_lua_vm::api::state_is_secure(state)
            || sim(state)?.profile.source_family.is_classic_family()
        {
            let first_seal = sim(state)?.widgets.get(index).is_some_and(|f| !f.forbidden);
            if first_seal
                && lychee_lua_vm::api::state_is_secure(state)
                && let Some(c) = super::attributes::caller(state)
            {
                let owner = c.proto.clone();
                sim_mut(state)?.attribute_owners.insert(index, owner);
            }
            sim_mut(state)?
                .widgets
                .get_mut(index)
                .ok_or_else(|| runtime_error("unknown frame"))?
                .forbidden = true;
        }
        return Ok(0);
    }
    if !matches!(key.as_str(), "Forbidden" | "Protected") && !frame_accessible(state, index)? {
        return Err(runtime_error("frame is forbidden"));
    }
    let set = state.top - state.base >= 3;
    if set {
        guard(state)?;
    } else {
        let aspect = match key.as_str() {
            "BarValue" | "BarMin" | "BarMax" => 16384,
            "CooldownStart" | "CooldownDuration" | "CooldownRemaining" => 32768,
            "Alpha" | "EffectiveAlpha" => 128,
            _ => 0,
        };
        if aspect != 0 {
            native::secret_origin::require_aspect_readable(state, index, aspect)?;
        }
    }
    if set && matches!(key.as_str(), "Width" | "Height") {
        let raw = stack_val(state, 3);
        let value = lychee_lua_vm::table_security::unwrap_secret(state, raw)?;
        let next = match value {
            Val::Num(n) => n as f32,
            _ => return Err(runtime_error("expected number")),
        };
        let mut sim = sim_mut(state)?;
        let f = sim.widgets.get_mut_layout(index).unwrap();
        let changed = if key == "Width" {
            let auto_cleared = std::mem::replace(&mut f.width_is_text_auto, false);
            set_changed(&mut f.width, next) || auto_cleared
        } else {
            let auto_cleared = std::mem::replace(&mut f.height_is_text_auto, false);
            set_changed(&mut f.height, next) || auto_cleared
        };
        if changed {
            sim.widgets.mark_rect_dirty(index);
        }
        return Ok(0);
    }
    if set && matches!(key.as_str(), "Atlas" | "Texture" | "StatusBarTextureAsset") {
        let raw = stack_val(state, 3);
        let secret = lychee_lua_vm::table_security::is_secret_value(state, raw);
        if secret
            && sim(state)?
                .widgets
                .get(index)
                .is_some_and(|f| f.prevent_secret_values)
        {
            return Err(runtime_error("widget prevents secret values"));
        }
        let raw = lychee_lua_vm::table_security::unwrap_secret(state, raw)?;
        return apply_atlas_or_texture_from_stack(state, index, &key, raw, secret);
    }
    if key == "Text" {
        if set {
            let raw = stack_val(state, 3);
            let secret = lychee_lua_vm::table_security::is_secret_value(state, raw);
            let value = lychee_lua_vm::table_security::unwrap_secret(state, raw)?;
            let text = match value {
                Val::Nil => None,
                Val::Str(_) => val_to_string(state, value),
                Val::Num(n) => Some(n.to_string()),
                _ => return Err(runtime_error("expected text")),
            };
            let mut h = sim_mut(state)?;
            let f = h.widgets.get_mut_layout(index).unwrap();
            if f.widget_type == WidgetType::EditBox
                && f.editbox_security_disable_set_text
                && !lychee_lua_vm::api::state_is_secure(state)
            {
                return Err(runtime_error("protected edit box text"));
            }
            if secret && f.prevent_secret_values {
                return Err(runtime_error("widget prevents secret values"));
            }
            if f.text == text && f.secret_text == secret {
                return Ok(0);
            }
            f.text = text;
            f.secret_text = secret;
            if f.widget_type == WidgetType::EditBox {
                f.mark_editbox_text_changed(Some(false));
            }
            h.widgets.mark_rect_dirty(index);
            return Ok(0);
        }
        let h = sim(state)?;
        let f = h.widgets.get(index).unwrap();
        let secret = f.secret_text || f.explicit_secret_aspects & 8 != 0;
        let text = f
            .text
            .clone()
            .or_else(|| (f.widget_type == crate::widget::WidgetType::EditBox).then(String::new));
        drop(h);
        let val = text.map_or(Val::Nil, |value| create_string(state, &value));
        let result = if secret {
            lychee_lua_vm::table_security::wrap_secret(state, val)?
        } else {
            val
        };
        return result.into_stack(state);
    }
    if matches!(
        key.as_str(),
        "StringWidth"
            | "StringHeight"
            | "LineHeight"
            | "NumLines"
            | "Truncated"
            | "UnboundedStringWidth"
            | "FitText"
    ) {
        native::secret_origin::require_readable(
            state,
            sim(state)?
                .widgets
                .get(index)
                .is_some_and(|f| f.secret_text || f.explicit_secret_aspects & 8 != 0),
        )?;
    }
    if set && key == "FitText" {
        let mut s = sim_mut(state)?;
        let frame = s
            .widgets
            .get(index)
            .ok_or_else(|| runtime_error("unknown font string"))?;
        let width = crate::layout::font_string_metrics(
            frame,
            frame.text.as_deref().unwrap_or_default(),
            None,
            s.text_measurer.as_ref(),
        )
        .width;
        if let Some(frame) = s.widgets.get_mut(index) {
            frame.width = width;
            frame.width_is_text_auto = true;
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
            "CooldownStart" | "CooldownDuration" | "CooldownRemaining" => {
                native::secret_origin::require_timing_readable(state, index)?
            }
            "Atlas" => native::secret_origin::require_texture_readable(state, index)?,
            _ => {}
        }
    }
    let mut sim = sim_mut(state)?;
    macro_rules! set_fields{
        ($frame:ident,$($name:literal:$field:ident:$ty:ty),* $(,)?)=>{match key.as_str(){
            $($name=>{
                let next = <$ty>::from_stack(state,3)?;
                Some(set_changed(&mut $frame.$field, next))
            },)*
            _=>None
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
            "Spacing":text_line_spacing:f32,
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
            .get_mut_layout(index)
            .ok_or_else(|| runtime_error("unknown frame"))?;
        let mut changed = match frame_fields!(set_fields, f) {
            Some(c) => c,
            None => match key.as_str() {
                "FontFlags" => {
                    let flags = String::from_stack(state, 3)?;
                    let outline = crate::widget::TextOutline::from_wow_str(&flags);
                    let upper = flags.to_ascii_uppercase();
                    let mono = upper.contains("MONOCHROME");
                    let slug = upper.contains("SLUG");
                    let c = f.font_outline != outline
                        || f.font_monochrome != mono
                        || f.font_slug != slug;
                    f.font_outline = outline;
                    f.font_monochrome = mono;
                    f.font_slug = slug;
                    c
                }
                "JustifyH" | "JustifyV" => {
                    let value =
                        crate::widget::TextJustify::from_wow_str(&String::from_stack(state, 3)?);
                    if key == "JustifyH" {
                        set_changed(&mut f.justify_h, value)
                    } else {
                        set_changed(&mut f.justify_v, value)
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
                        set_changed(&mut f.text_color, c)
                    } else {
                        set_changed(&mut f.shadow_color, c)
                    }
                }
                "ShadowOffset" => {
                    let next = (f32::from_stack(state, 3)?, f32::from_stack(state, 4)?);
                    set_changed(&mut f.shadow_offset, next)
                }
                "Enabled" => {
                    let enabled = bool::from_stack(state, 3)?;
                    let diff = !matches!(
                        f.attributes.get("__enabled"),
                        Some(crate::widget::AttributeValue::Boolean(prev)) if *prev == enabled
                    );
                    f.attributes.insert(
                        "__enabled".into(),
                        crate::widget::AttributeValue::Boolean(enabled),
                    );
                    diff
                }
                "ButtonState" => {
                    let next =
                        u8::from(String::from_stack(state, 3)?.eq_ignore_ascii_case("PUSHED"));
                    set_changed(&mut f.button_state, next)
                }
                "FrameStrata" => {
                    let next = crate::widget::FrameStrata::from_str(&String::from_stack(state, 3)?)
                        .ok_or_else(|| runtime_error("invalid strata"))?;
                    set_changed(&mut f.frame_strata, next)
                }
                "DrawLayer" => {
                    let next = crate::widget::DrawLayer::from_str(&String::from_stack(state, 3)?)
                        .ok_or_else(|| runtime_error("invalid draw layer"))?;
                    set_changed(&mut f.draw_layer, next)
                }
                _ => return Err(runtime_error("read-only frame property")),
            },
        };
        if key == "Width" && f.width_is_text_auto {
            f.width_is_text_auto = false;
            changed = true;
        }
        if key == "Height" && f.height_is_text_auto {
            f.height_is_text_auto = false;
            changed = true;
        }
        if key == "FrameLevel" || key == "FrameStrata" {
            if key == "FrameLevel" {
                f.has_fixed_frame_level = true;
            } else {
                f.has_fixed_frame_strata = true;
            }
            if changed {
                native::propagate_frame_order(&mut sim.widgets, index);
                if sim.widgets.is_ancestor_visible(index) {
                    sim.widgets.bump_hit_epoch();
                }
            }
        } else if !changed {
            return Ok(0);
        } else if matches!(key.as_str(), "Alpha" | "IgnoreParentAlpha") {
            sim.widgets.sync_property_subtree(index);
        } else if matches!(key.as_str(), "Scale" | "IgnoreParentScale") {
            sim.widgets.sync_property_subtree(index);
            sim.widgets.mark_rect_dirty(index);
        } else if matches!(key.as_str(), "VerticalScroll" | "HorizontalScroll") {
            sim.widgets.mark_scroll_dirty(index);
        } else if matches!(
            key.as_str(),
            "Width"
                | "Height"
                | "Font"
                | "FontSize"
                | "FontFlags"
                | "WordWrap"
                | "Spacing"
                | "Value"
                | "Min"
                | "Max"
                | "ValueStep"
                | "Orientation"
                | "CursorPosition"
                | "MultiLine"
                | "Password"
                | "Focus"
        ) {
            sim.widgets.mark_rect_dirty(index);
        } else if matches!(
            key.as_str(),
            "Mouse"
                | "Wheel"
                | "Keyboard"
                | "PropagateKeyboardInput"
                | "Movable"
                | "Resizable"
                | "ClampedToScreen"
                | "UserPlaced"
                | "Toplevel"
        ) {
            if sim.widgets.is_ancestor_visible(index) {
                sim.widgets.bump_hit_epoch();
            }
        } else {
            sim.widgets.mark_visual_dirty(index);
        }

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
        "Protected" => push!((f.is_protected, f.is_protected)),
        "Forbidden" => push!(f.forbidden),
        "StringWidth"
        | "StringHeight"
        | "LineHeight"
        | "UnboundedStringWidth"
        | "NumLines"
        | "Truncated" => {
            let unbounded = matches!(key.as_str(), "LineHeight" | "UnboundedStringWidth");
            let text = if key == "LineHeight" {
                "M"
            } else {
                f.text.as_deref().unwrap_or("")
            };
            let bound_width = if !unbounded && f.text_width_is_constrained() {
                if f.has_pinned_horizontal_span() {
                    let resolved = crate::layout::compute_frame_rect(
                        &sim.widgets,
                        index,
                        sim.viewport.width,
                        sim.viewport.height,
                    )
                    .width
                        / f.effective_scale.max(f32::EPSILON);
                    (resolved > 0.).then_some(resolved)
                } else if f.width > 0. {
                    Some(f.width)
                } else {
                    None
                }
            } else {
                None
            };
            let m = crate::layout::font_string_metrics(
                f,
                text,
                bound_width,
                sim.text_measurer.as_ref(),
            );
            match key.as_str() {
                "StringWidth" | "UnboundedStringWidth" => push!(m.width),
                "NumLines" => {
                    let empty = text.is_empty()
                        || crate::scene_emit::text::strip_for_measure(
                            text,
                            f.font_size.max(1.),
                            f.effective_scale.max(f32::EPSILON),
                        )
                        .0
                        .is_empty();
                    push!(if empty { 0 } else { m.line_count })
                }
                "Truncated" => push!(
                    f.max_lines != 0 && m.line_count > f.max_lines
                        || bound_width.is_some_and(
                            |w| (!f.word_wrap || f.max_lines == 1) && m.width > w + 0.5
                        )
                ),
                _ => push!(m.height),
            }
        }
        _ => Err(runtime_error("unknown frame property")),
    }
}

pub(crate) fn apply_atlas_to_frame(
    s: &mut crate::lua_api::SimState,
    index: u64,
    atlas_name: &str,
    use_atlas_size: bool,
) -> bool {
    let atlas = match s.data_provider.atlas_by_name(atlas_name) {
        crate::DataLookup::Found { value, .. } => value,
        _ => return false,
    };
    let slice = match s.data_provider.atlas_slice(&atlas.name) {
        crate::DataLookup::Found { value, .. } => Some(value),
        _ => None,
    };
    let Some(f) = s.widgets.get_mut_visual(index) else {
        return false;
    };
    f.color_texture = None;
    f.texture_source_dimensions = Some((atlas.width, atlas.height));
    f.horiz_tile = atlas.tiles_horizontally;
    f.vert_tile = atlas.tiles_vertically;
    f.wrap_h = if atlas.tiles_horizontally {
        crate::scene::TexWrapMode::Repeat
    } else {
        crate::scene::TexWrapMode::Clamp
    };
    f.wrap_v = if atlas.tiles_vertically {
        crate::scene::TexWrapMode::Repeat
    } else {
        crate::scene::TexWrapMode::Clamp
    };
    if let Some(slice) = slice {
        f.texture_slice_margins = (
            slice.left as f32,
            slice.right as f32,
            slice.top as f32,
            slice.bottom as f32,
        );
        f.texture_slice_mode = i32::from(slice.tiled);
    }
    f.texture = Some(atlas.file);
    f.atlas = Some(atlas_name.to_owned());
    f.texture_file_data_id = Some(atlas.file_data_id.into());
    f.tex_coords = Some((
        atlas.left_tex_coord,
        atlas.right_tex_coord,
        atlas.top_tex_coord,
        atlas.bottom_tex_coord,
    ));
    f.atlas_tex_coords = f.tex_coords;
    if use_atlas_size {
        f.width = atlas.width as f32;
        f.height = atlas.height as f32;
    }
    s.widgets.mark_rect_dirty(index);
    true
}

fn apply_atlas_or_texture_from_stack(
    state: &mut LuaState,
    index: u64,
    key: &str,
    raw: Val,
    secret: bool,
) -> LuaResult<u32> {
    let text = if let Val::Str(_) = raw {
        val_to_string(state, raw)
    } else {
        None
    };
    let use_atlas_size = bool::from_stack(state, 4).unwrap_or(false);
    let mut s = sim_mut(state)?;
    if key != "Texture"
        && let Some(name) = text.as_deref()
    {
        if apply_atlas_to_frame(&mut s, index, name, use_atlas_size) {
            if let Some(f) = s.widgets.get_mut_visual(index) {
                f.secret_texture = secret;
            }
            return Ok(0);
        }
        if key == "Atlas" {
            return Ok(0);
        }
    }
    let h_wrap = if key == "Texture" {
        Option::<String>::from_stack(state, 4).ok().flatten()
    } else {
        None
    };
    let v_wrap = if key == "Texture" {
        Option::<String>::from_stack(state, 5).ok().flatten()
    } else {
        None
    };
    let filter_mode = if key == "Texture" {
        Option::<String>::from_stack(state, 6).ok().flatten()
    } else {
        None
    };
    let f = s.widgets.get_mut_visual(index).unwrap();
    f.secret_texture = secret;
    f.color_texture = None;
    f.texture_source_dimensions = None;
    f.atlas = None;
    f.texture = None;
    f.texture_file_data_id = None;
    f.atlas_tex_coords = None;
    if let Val::Num(n) = raw {
        f.texture_file_data_id = Some(n as i64);
    } else {
        f.texture = text;
    }
    if let Some(hw) = h_wrap {
        let m = crate::scene::TexWrapMode::from_wow_str(&hw);
        f.wrap_h = m;
        f.horiz_tile = m == crate::scene::TexWrapMode::Repeat;
    }
    if let Some(vw) = v_wrap {
        let m = crate::scene::TexWrapMode::from_wow_str(&vw);
        f.wrap_v = m;
        f.vert_tile = m == crate::scene::TexWrapMode::Repeat;
    }
    if let Some(fm) = filter_mode {
        f.tex_filter = crate::scene::TexFilterMode::from_wow_str(&fm);
    }
    s.widgets.mark_rect_dirty(index);
    Ok(0)
}
