use super::*;
use crate::widget::Color;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/atlas.rs, GPL-3.0-only).

pub(super) fn get_texture_file_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_texture_readable(state, id)?;
    let file_id = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.texture_file_data_id);
    match file_id {
        Some(file_id) => state.push(Val::Num(file_id as f64)),
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn get_texture_file_path(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_texture_readable(state, id)?;
    let path = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.texture.clone());
    match path {
        Some(path) => {
            let path_val = create_string(state, &path);
            state.push(path_val);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn get_atlas(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_texture_readable(state, id)?;
    let atlas = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.atlas.clone());
    match atlas {
        Some(atlas) => {
            let atlas_val = create_string(state, &atlas);
            state.push(atlas_val);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/blocking_loads.rs, GPL-3.0-only).

frame_bool_prop!(
    blocking_loads_requested,
    is_blocking_load_requested,
    set_blocking_loads_requested
);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/color.rs, GPL-3.0-only).

pub(super) fn set_color_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(color) = widgets_shared::rgba_from_stack(state, 2) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.color_texture = Some(color);
        clear_texture_sources(frame);
    }
    Ok(0)
}

pub(super) fn clear_texture_sources(frame: &mut crate::widget::Frame) {
    frame.secret_texture = false;
    frame.texture = None;
    frame.texture_source_dimensions = None;
    frame.texture_file_data_id = None;
    frame.atlas = None;
    frame.atlas_tex_coords = None;
}

pub(super) fn set_vertex_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let secret =
        (2..=5).any(|i| lychee_lua_vm::table_security::is_secret_value(state, stack_val(state, i)));
    let color = if secret {
        if borrow_state(state)?
            .widgets
            .get(id)
            .is_some_and(|f| f.prevent_secret_values)
        {
            return Err(runtime_error("widget prevents secret values"));
        }
        let mut channels = [1.0; 4];
        for (offset, channel) in channels.iter_mut().enumerate() {
            let value = lychee_lua_vm::table_security::unwrap_secret(
                state,
                stack_val(state, 2 + offset as i32),
            )?;
            match value {
                Val::Num(n) => *channel = n as f32,
                Val::Nil if offset == 3 => {}
                _ => return Err(runtime_error("expected a color channel")),
            }
        }
        crate::widget::Color::new(channels[0], channels[1], channels[2], channels[3])
    } else if let Some(color) = widgets_shared::rgba_from_stack(state, 2) {
        color
    } else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let changed = sim
        .widgets
        .get(id)
        .map(|frame| frame.vertex_color != Some(color) || frame.secret_vertex_color != secret)
        .unwrap_or(false);
    if changed && let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.secret_vertex_color = secret;
        frame.vertex_color = Some(color);
    }
    Ok(0)
}

pub(super) fn set_vertex_color_from_boolean(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Val::Bool(condition) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error("boolean expected"));
    };
    // Simulator validation policy; native coercion and error order are unverified.
    let when_true = require_rgba_color(state, 3)?;
    let when_false = require_rgba_color(state, 4)?;
    let color = if condition { when_true } else { when_false };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.vertex_color = Some(color);
        frame.secret_vertex_color = false;
    }
    Ok(0)
}

pub(super) fn require_rgba_color(
    state: &mut LuaState,
    index: i32,
) -> LuaResult<crate::widget::Color> {
    let value = stack_val(state, index);
    if !matches!(value, Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error("color table expected"));
    }
    let mut channels = [0.0; 4];
    for (channel, name) in channels.iter_mut().zip(["r", "g", "b", "a"]) {
        let Val::Num(number) = table_get(state, value, name) else {
            return Err(lychee_lua_vm::runtime_error(
                "color must contain numeric RGBA channels",
            ));
        };
        *channel = number as f32;
    }
    Ok(crate::widget::Color::new(
        channels[0],
        channels[1],
        channels[2],
        channels[3],
    ))
}

pub(super) fn get_vertex_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 2048)?;
    let (r, g, b, a) = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.vertex_color)
        .map(|c| (c.r as f64, c.g as f64, c.b as f64, c.a as f64))
        .unwrap_or((1.0, 1.0, 1.0, 1.0));
    let secret = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|f| f.secret_vertex_color);
    if secret {
        for n in [r, g, b, a] {
            let value = lychee_lua_vm::table_security::wrap_host_secret_number(state, n);
            state.push(value);
        }
        Ok(4)
    } else {
        (r, g, b, a).into_stack(state)
    }
}

pub(super) fn set_desaturated(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturated = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    write_desaturated(&mut sim.widgets, id, desaturated);
    Ok(0)
}

pub(super) fn write_desaturated(
    widgets: &mut crate::widget::WidgetRegistry,
    id: u64,
    desaturated: bool,
) {
    let changed = widgets
        .get(id)
        .is_some_and(|frame| frame.desaturated != desaturated);
    if changed && let Some(frame) = widgets.get_mut_visual(id) {
        frame.desaturated = desaturated;
    }
}

frame_get!(is_desaturated, |f| f.desaturated);

pub(super) fn set_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturated = number_arg(state, 2) > 0.0;
    let mut sim = borrow_state_mut(state)?;
    write_desaturated(&mut sim.widgets, id, desaturated);
    Ok(0)
}

pub(super) fn get_desaturation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let desaturation = if borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.desaturated)
        .unwrap_or(false)
    {
        1.0
    } else {
        0.0
    };
    state.push(Val::Num(desaturation));
    Ok(1)
}

pub(super) fn color_from_table(state: &mut LuaState, val: Val) -> crate::widget::Color {
    let r = f32_from_table_field(state, val, "r");
    let g = f32_from_table_field(state, val, "g");
    let b = f32_from_table_field(state, val, "b");
    let a = f32_from_table_field_or(state, val, "a", 1.0);
    crate::widget::Color::new(r, g, b, a)
}

pub(super) fn f32_from_table_field(state: &mut LuaState, table: Val, key: &str) -> f32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as f32,
        _ => 0.0,
    }
}

pub(super) fn f32_from_table_field_or(
    state: &mut LuaState,
    table: Val,
    key: &str,
    default: f32,
) -> f32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as f32,
        _ => default,
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/coords.rs, GPL-3.0-only).

pub(super) fn get_blend_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.alpha_mode.clone())
        .unwrap_or_else(|| "BLEND".to_string());
    let mode_val = create_string(state, &mode);
    state.push(mode_val);
    Ok(1)
}

pub(super) fn apply_rect_tex_coords(frame: &mut crate::widget::Frame, rect: [f32; 4]) {
    frame.tex_coords = Some(remap_tex_coords(
        frame.atlas_tex_coords,
        rect[0],
        rect[1],
        rect[2],
        rect[3],
    ));
    frame.tex_coords_quad = None;
}

pub(super) fn remap_tex_coords(
    atlas_tex_coords: Option<(f32, f32, f32, f32)>,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
) -> (f32, f32, f32, f32) {
    if let Some((al, ar, at, ab)) = atlas_tex_coords {
        let aw = ar - al;
        let ah = ab - at;
        (
            al + left * aw,
            al + right * aw,
            at + top * ah,
            at + bottom * ah,
        )
    } else {
        (left, right, top, bottom)
    }
}

pub(super) fn get_tex_coord(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::secret_origin::require_aspect_readable(state, id, 8192)?;
    let sim = borrow_state(state)?;
    if let Some(frame) = sim.widgets.get(id) {
        if let Some(quad) = frame.tex_coords_quad {
            drop(sim);
            for value in quad {
                state.push(Val::Num(value as f64));
            }
            return Ok(8);
        }
        if let Some((left, right, top, bottom)) = frame.tex_coords {
            drop(sim);
            return push_rect_tex_coords_as_corners(state, left, right, top, bottom);
        }
    }
    drop(sim);
    push_rect_tex_coords_as_corners(state, 0.0, 1.0, 0.0, 1.0)
}

pub(super) fn push_rect_tex_coords_as_corners(
    state: &mut LuaState,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
) -> LuaResult<u32> {
    for value in [left, top, left, bottom, right, top, right, bottom] {
        state.push(Val::Num(value as f64));
    }
    Ok(8)
}

pub(super) fn reset_tex_coord(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.tex_coords = frame.atlas_tex_coords;
        frame.tex_coords_quad = None;
    }
    Ok(0)
}

frame_prop!(
    line_thickness,
    get_thickness,
    set_thickness,
    |state| number_arg(state, 2) as f32
);

pub(super) fn set_horiz_tile(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.horiz_tile = enabled;
        frame.wrap_h = if enabled {
            crate::scene::TexWrapMode::Repeat
        } else {
            crate::scene::TexWrapMode::Clamp
        };
    }
    Ok(0)
}

frame_get!(get_horiz_tile, |f| f.horiz_tile);

pub(super) fn set_vert_tile(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = strict_bool_arg(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.vert_tile = enabled;
        frame.wrap_v = if enabled {
            crate::scene::TexWrapMode::Repeat
        } else {
            crate::scene::TexWrapMode::Clamp
        };
    }
    Ok(0)
}

frame_get!(get_vert_tile, |f| f.vert_tile);

frame_visual_set!(
    set_texel_snapping_bias,
    |state| widgets_shared::opt_f32(state, 2).unwrap_or(0.0),
    |f, value| f.texel_snapping_bias = value.clamp(0.0, 1.0)
);

frame_get!(get_texel_snapping_bias, |f| f.texel_snapping_bias as f64);

pub(super) fn set_texture_slice_margins(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [left, top, right, bottom] =
        [2, 3, 4, 5].map(|i| widgets_shared::opt_f32(state, i).unwrap_or(0.).max(0.));
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        frame.texture_slice_margins = (left, right, top, bottom);
    }
    Ok(0)
}

pub(super) fn get_texture_slice_margins(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (left, right, top, bottom) = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.texture_slice_margins)
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    (left as f64, top as f64, right as f64, bottom as f64).into_stack(state)
}

frame_get!(get_texture_slice_mode, |f| f.texture_slice_mode as f64);

frame_bool_prop!(
    snap_to_pixel_grid,
    is_snapping_to_pixel_grid,
    set_snap_to_pixel_grid
);

pub(super) fn set_texture_slice_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = match stack_val(state, 2) {
        Val::Num(n) => n as i32,
        _ => 0,
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.texture_slice_mode = mode;
    }
    Ok(0)
}

pub(super) fn clear_texture_slice(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.texture_slice_margins = (0.0, 0.0, 0.0, 0.0);
        frame.texture_slice_mode = 0;
    }
    Ok(0)
}

pub(super) fn set_vertex_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let index = match stack_val(state, 2) {
        Val::Num(n) => n as usize,
        _ => return Ok(0),
    };
    if index == 0 || index > 4 {
        return Ok(0);
    }
    let x = widgets_shared::opt_f32(state, 3).unwrap_or(0.0);
    let y = widgets_shared::opt_f32(state, 4).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let offsets = frame.vertex_offsets.get_or_insert([(0.0, 0.0); 4]);
        offsets[index - 1] = (x, y);
    }
    Ok(0)
}

pub(super) fn get_vertex_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let index = match stack_val(state, 2) {
        Val::Num(n) => n as usize,
        _ => {
            state.push(Val::Num(0.0));
            state.push(Val::Num(0.0));
            return Ok(2);
        }
    };
    if index == 0 || index > 4 {
        state.push(Val::Num(0.0));
        state.push(Val::Num(0.0));
        return Ok(2);
    }
    let (x, y) = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.vertex_offsets)
        .map(|offsets| offsets[index - 1])
        .unwrap_or((0.0, 0.0));
    state.push(Val::Num(x as f64));
    state.push(Val::Num(y as f64));
    Ok(2)
}

pub(super) fn clear_vertex_offsets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.vertex_offsets = None;
    }
    Ok(0)
}

fn read_blend_mode(state: &mut LuaState) -> LuaResult<Option<String>> {
    let wrath = borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan;
    let mode_name = if wrath {
        crate::lua_api::wrath_arguments::convert_string(state, stack_val(state, 2))?
    } else {
        widgets_shared::opt_string(state, 2)
    };
    let Some(mode_name) = mode_name else {
        if wrath {
            return Err(lychee_lua_vm::runtime_error(
                "SetBlendMode: expected a blend token",
            ));
        }
        return Ok(None);
    };
    let normalized = mode_name.to_ascii_uppercase();
    let recognized = matches!(
        normalized.as_str(),
        "DISABLE" | "BLEND" | "ALPHAKEY" | "ADD" | "MOD"
    );
    if wrath && !recognized {
        return Err(lychee_lua_vm::runtime_error(
            "SetBlendMode: invalid blend token",
        ));
    }
    Ok(Some(normalized))
}
pub(super) fn set_blend_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(normalized) = read_blend_mode(state)? else {
        return Ok(0);
    };
    let blend_mode = crate::widget::BlendMode::from_token(&normalized);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.alpha_mode = Some(normalized);
        frame.blend_mode = blend_mode;
    }
    Ok(0)
}
fn read_wrath_tex_coords(state: &mut LuaState) -> LuaResult<Vec<f32>> {
    const MAX_COORDINATE: f64 = 10000.0;
    let count = state.top.saturating_sub(state.base).saturating_sub(1);
    if count != 4 && count != 8 {
        return Err(lychee_lua_vm::runtime_error(
            "SetTexCoord: expected four or eight coordinates",
        ));
    }
    (2..=count + 1)
        .map(|index| {
            let value = crate::bridge::stack_val(state, index as i32);
            let number =
                crate::lua_api::wrath_arguments::convert_number(state, value)?.unwrap_or(0.0);
            // Ordered comparisons deliberately retain NaN while rejecting infinity.
            if number.abs() > MAX_COORDINATE {
                return Err(lychee_lua_vm::runtime_error(
                    "SetTexCoord: coordinate outside allowed range",
                ));
            }
            Ok(number as f32)
        })
        .collect()
}
pub(super) fn set_tex_coord(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let coords = if borrow_state(state)?.profile.source_family == crate::SourceFamily::WrathTitan {
        read_wrath_tex_coords(state)?
    } else {
        (2..=9)
            .filter_map(|index| widgets_shared::opt_f32(state, index))
            .collect()
    };
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get_mut_visual(id) else {
        return Ok(0);
    };
    match coords.len() {
        4 => apply_rect_tex_coords(frame, [coords[0], coords[1], coords[2], coords[3]]),
        8 => apply_quad_tex_coords(
            frame,
            [
                coords[0], coords[1], coords[2], coords[3], coords[4], coords[5], coords[6],
                coords[7],
            ],
        ),
        _ => {}
    }
    Ok(0)
}
fn apply_quad_tex_coords(frame: &mut crate::widget::Frame, quad: [f32; 8]) {
    let left = quad[0].min(quad[2]).min(quad[4]).min(quad[6]);
    let right = quad[0].max(quad[2]).max(quad[4]).max(quad[6]);
    let top = quad[1].min(quad[3]).min(quad[5]).min(quad[7]);
    let bottom = quad[1].max(quad[3]).max(quad[5]).max(quad[7]);
    frame.tex_coords = Some(remap_tex_coords(
        frame.atlas_tex_coords,
        left,
        right,
        top,
        bottom,
    ));
    frame.tex_coords_quad = Some(quad);
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/draw_shadow.rs, GPL-3.0-only).

frame_visual_set!(
    set_security_disable_set_text,
    |state| strict_bool_arg(state, 2),
    |f, value| f.editbox_security_disable_set_text = value
);

pub(super) fn set_draw_layer(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(layer_name) = widgets_shared::opt_string(state, 2) else {
        return Ok(0);
    };
    let Some(draw_layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        return Ok(0);
    };
    let sub_level = match stack_val(state, 3) {
        Val::Num(value) => Some(value as i32),
        _ => None,
    };
    let mut sim = borrow_state_mut(state)?;
    let mut changed = false;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let layer_changed = frame.draw_layer != draw_layer;
        let sub_level_changed = sub_level.is_some_and(|value| frame.draw_sub_layer != value);
        if layer_changed {
            frame.draw_layer = draw_layer;
        }
        if let Some(sub_level) = sub_level
            && sub_level_changed
        {
            frame.draw_sub_layer = sub_level;
        }
        changed = layer_changed || sub_level_changed;
    }
    if changed {
        sim.widgets.mark_all_visual_dirty();
    }
    Ok(0)
}

pub(super) fn get_draw_layer(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (layer_name, sub_level) = sim
        .widgets
        .get(id)
        .map(|f| (f.draw_layer.as_str(), f.draw_sub_layer))
        .unwrap_or(("ARTWORK", 0));
    drop(sim);
    let s = create_string(state, layer_name);
    state.push(s);
    state.push(Val::Num(sub_level as f64));
    Ok(2)
}

pub(super) fn set_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = widgets_shared::opt_f32(state, 2).unwrap_or(0.0);
    let y = widgets_shared::opt_f32(state, 3).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_offset = (x, y);
    }
    Ok(0)
}

pub(super) fn get_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (x, y) = sim
        .widgets
        .get(id)
        .map(|frame| frame.shadow_offset)
        .unwrap_or((0.0, 0.0));
    drop(sim);
    (x as f64, y as f64).into_stack(state)
}

pub(super) fn set_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = widgets_shared::opt_f32(state, 2).unwrap_or(0.0);
    let g = widgets_shared::opt_f32(state, 3).unwrap_or(0.0);
    let b = widgets_shared::opt_f32(state, 4).unwrap_or(0.0);
    let a = widgets_shared::opt_f32(state, 5).unwrap_or(1.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_color = Color::new(r, g, b, a);
    }
    Ok(0)
}

pub(super) fn get_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let color = sim
        .widgets
        .get(id)
        .map(|frame| frame.shadow_color)
        .unwrap_or_else(|| Color::new(0.0, 0.0, 0.0, 1.0));
    drop(sim);
    (
        color.r as f64,
        color.g as f64,
        color.b as f64,
        color.a as f64,
    )
        .into_stack(state)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/radial.rs, GPL-3.0-only).

pub(super) fn fields(state: &mut LuaState) -> LuaResult<Val> {
    let id = frame_id_from_stack(state, 1)?;
    Ok(get_or_create_frame_fields(state, id))
}

pub(super) fn stack_number(state: &mut LuaState, index: i32) -> f64 {
    match crate::bridge::stack_val(state, index) {
        Val::Num(value) => value,
        _ => 0.0,
    }
}

pub(super) fn set_number(state: &mut LuaState, key: &'static str) -> LuaResult<u32> {
    let fields = fields(state)?;
    let value = stack_number(state, 2);
    table_set(state, fields, key, Val::Num(value));
    Ok(0)
}

pub(super) fn get_number(state: &mut LuaState, key: &'static str, default: f64) -> LuaResult<u32> {
    let fields = fields(state)?;
    match table_get(state, fields, key) {
        Val::Num(value) => state.push(Val::Num(value)),
        _ => state.push(Val::Num(default)),
    }
    Ok(1)
}

pub(super) fn clear_radial_progress_bar(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    for key in [
        "__radialProgressPercent",
        "__radialProgressStartOffset",
        "__radialProgressEndOffset",
        "__radialProgressFeather",
        "__radialProgressReverse",
    ] {
        table_set(state, fields, key, Val::Nil);
    }
    Ok(0)
}

pub(super) fn set_radial_progress_bar_reverse(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    table_set(
        state,
        fields,
        "__radialProgressReverse",
        Val::Bool(matches!(
            crate::bridge::stack_val(state, 2),
            Val::Bool(true)
        )),
    );
    Ok(0)
}

pub(super) fn get_radial_progress_bar_reverse(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    match table_get(state, fields, "__radialProgressReverse") {
        Val::Bool(value) => state.push(Val::Bool(value)),
        _ => state.push(Val::Bool(false)),
    }
    Ok(1)
}

pub(super) fn set_visual_radial_progress_bar_mode(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let mode = create_string(state, "radialProgressBar");
    table_set(state, fields, "__visualMode", mode);
    Ok(0)
}

pub(super) fn clear_svg(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    table_set(state, fields, "__svgFileID", Val::Nil);
    Ok(0)
}

pub(super) fn set_svg(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let file_id = match crate::bridge::stack_val(state, 2) {
        Val::Num(value) => Val::Num(value),
        Val::Str(value) => Val::Str(value),
        _ => Val::Nil,
    };
    table_set(state, fields, "__svgFileID", file_id);
    Ok(0)
}

pub(super) fn get_svg_file_id(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let file_id = table_get(state, fields, "__svgFileID");
    state.push(file_id);
    Ok(1)
}

pub(super) fn has_svg(state: &mut LuaState) -> LuaResult<u32> {
    let fields = fields(state)?;
    let file_id = table_get(state, fields, "__svgFileID");
    state.push(Val::Bool(!matches!(file_id, Val::Nil)));
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/rotation_mask.rs, GPL-3.0-only).

frame_visual_set!(
    set_rotation,
    |state| widgets_shared::opt_f32(state, 2).unwrap_or(0.0),
    |f, value| f.rotation = value
);

frame_get!(get_rotation, |f| f.rotation as f64);

pub(super) fn set_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let orientation =
        widgets_shared::opt_string(state, 2).unwrap_or_else(|| "VERTICAL".to_string());
    let vertical = !orientation.eq_ignore_ascii_case("HORIZONTAL");
    let min_val = stack_val(state, 3);
    let max_val = stack_val(state, 4);
    let min_color = color_from_table(state, min_val);
    let max_color = color_from_table(state, max_val);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.gradient = Some(crate::widget::Gradient {
            vertical,
            min_color,
            max_color,
        });
    }
    Ok(0)
}

pub(super) fn set_visuals(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let override_fn = table_get(state, fields, "SetVisuals");
    if matches!(override_fn, Val::Function(_)) {
        let arg_count = state.top.saturating_sub(state.base) as i32;
        let args: Vec<Val> = (1..=arg_count)
            .map(|index| stack_val(state, index))
            .collect();
        let _ = call_function_state(state, override_fn, &args)?;
        return Ok(0);
    }
    let visual_args = create_table(state);
    if let Val::Table(table_ref) = visual_args {
        let arg_count = state.top.saturating_sub(state.base) as i32;
        let values: Vec<Val> = (2..=arg_count)
            .map(|index| stack_val(state, index))
            .collect();
        if let Some(table) = state.gc.tables.get_mut(table_ref) {
            for (offset, value) in values.into_iter().enumerate() {
                let key = (offset + 1) as f64;
                let _ = table.raw_set(Val::Num(key), value, &state.gc.string_arena);
            }
        }
        state.gc.barrier_back(table_ref);
    }
    table_set(state, fields, "visualArgs", visual_args);
    Ok(0)
}

pub(super) fn positive_sprite_integer(value: Val, name: &str) -> LuaResult<f64> {
    match value {
        Val::Num(number) if number.is_finite() && number > 0.0 && number.fract() == 0.0 => {
            Ok(number)
        }
        _ => Err(lychee_lua_vm::runtime_error(format!(
            "SetSpriteSheetCell: {name} must be a finite positive integer"
        ))),
    }
}

pub(super) fn read_sprite_sheet_rect(state: &LuaState) -> LuaResult<[f32; 4]> {
    if !matches!(stack_val(state, 5), Val::Nil) || !matches!(stack_val(state, 6), Val::Nil) {
        return Err(lychee_lua_vm::runtime_error(
            "SetSpriteSheetCell: nonnil cellWidth/cellHeight are unmodeled",
        ));
    }
    let cell = positive_sprite_integer(stack_val(state, 2), "cell")?;
    let rows = positive_sprite_integer(stack_val(state, 3), "numRows")?;
    let columns = positive_sprite_integer(stack_val(state, 4), "numColumns")?;
    if cell > rows * columns {
        return Err(lychee_lua_vm::runtime_error(
            "SetSpriteSheetCell: cell exceeds grid",
        ));
    }
    let remainder = cell % columns;
    let column_end = if remainder == 0.0 { columns } else { remainder };
    let row_end = (cell / columns).ceil();
    Ok([
        ((column_end - 1.0) / columns) as f32,
        (column_end / columns) as f32,
        ((row_end - 1.0) / rows) as f32,
        (row_end / rows) as f32,
    ])
}

frame_visual_set!(
    set_sprite_sheet_cell,
    |state| read_sprite_sheet_rect(state)?,
    |f, value| apply_rect_tex_coords(f, value)
);

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/textures.rs, GPL-3.0-only).

pub(super) fn button_texture(state: &mut LuaState, key: &str) -> LuaResult<u32> {
    let child = read_frame(state, |frame| frame.children_keys.get(key).copied())?;
    child
        .map_or(Val::Nil, |id| super::super::reference(state, id))
        .into_stack(state)
}

pub(super) fn clear_button_field(button: &mut crate::widget::Frame, parent_key: &str) {
    match parent_key {
        "NormalTexture" => {
            button.normal_texture = None;
            button.normal_tex_coords = None;
        }
        "HighlightTexture" => {
            button.highlight_texture = None;
            button.highlight_tex_coords = None;
        }
        "PushedTexture" => {
            button.pushed_texture = None;
            button.pushed_tex_coords = None;
        }
        "DisabledTexture" => {
            button.disabled_texture = None;
            button.disabled_tex_coords = None;
        }
        _ => {}
    }
}

pub(super) fn clear_child_texture(child: &mut crate::widget::Frame) {
    child.texture = None;
    child.texture_file_data_id = None;
    child.tex_coords = None;
    child.tex_coords_quad = None;
    child.atlas_tex_coords = None;
    child.atlas = None;
    child.three_slice_h = None;
}

pub(super) fn clear_button_texture(state: &mut LuaState, parent_key: &str) -> LuaResult<u32> {
    let button_id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(button) = sim.widgets.get_mut_visual(button_id) {
        clear_button_field(button, parent_key);
    }
    let child_id = sim
        .widgets
        .get(button_id)
        .and_then(|b| b.children_keys.get(parent_key).copied());
    if let Some(cid) = child_id
        && let Some(child) = sim.widgets.get_mut_visual(cid)
    {
        clear_child_texture(child);
    }
    sim.widgets.mark_rect_dirty(button_id);
    Ok(0)
}

frame_visual_set!(
    set_left_texture,
    |state| super::hierarchy_anchors::opt_string(state, 2),
    |f, value| f.left_texture = value
);

frame_visual_set!(
    set_middle_texture,
    |state| super::hierarchy_anchors::opt_string(state, 2),
    |f, value| f.middle_texture = value
);

frame_visual_set!(
    set_right_texture,
    |state| super::hierarchy_anchors::opt_string(state, 2),
    |f, value| f.right_texture = value
);
