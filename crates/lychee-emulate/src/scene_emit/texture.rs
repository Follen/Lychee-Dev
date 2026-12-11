// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (iced_app/quad_builders*, masking, slice_render, tiling and statusbar, GPL-3.0-only).
use super::{Lookup, rgba, screen_rect};
use crate::{
    widget::{AttributeValue, BlendMode, Frame, LineAnchor, WidgetType},
    *,
};
const CORNERS: [[f32; 2]; 4] = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
fn srv(f: &Frame, lookup: &mut Lookup<'_>) -> Option<u32> {
    if let Some(path) = f.texture.as_deref().filter(|p| !p.is_empty()) {
        lookup.resolve(path)
    } else {
        f.texture_file_data_id
            .and_then(|n| super::file_data_slot(lookup, n))
    }
}
pub(super) fn has_content(f: &Frame) -> bool {
    f.texture.as_deref().is_some_and(|p| !p.is_empty())
        || f.texture_file_data_id.is_some()
        || f.color_texture.is_some()
        || f.gradient.is_some()
}
fn blend(f: &Frame) -> UiBlendMode {
    // Verified from Wow.exe (0x66a987 / 0x8e609a): effective_alpha < 255/255 promotes
    // DISABLE and ALPHAKEY to BLEND so semi-transparent UI elements fade cleanly.
    let mode = match f.blend_mode {
        BlendMode::Alpha => UiBlendMode::Blend,
        BlendMode::Opaque => UiBlendMode::Disable,
        BlendMode::AlphaKey => UiBlendMode::AlphaKey,
        BlendMode::Additive => UiBlendMode::Add,
        BlendMode::Modulate => UiBlendMode::Mod,
        BlendMode::Mod2x => UiBlendMode::Mod2x,
    };
    if f.effective_alpha < 254.5 / 255.0
        && matches!(mode, UiBlendMode::Disable | UiBlendMode::AlphaKey)
    {
        UiBlendMode::Blend
    } else {
        mode
    }
}
fn address(u: bool, v: bool) -> TexAddressMode {
    match (u, v) {
        (true, true) => TexAddressMode::TileUv,
        (true, false) => TexAddressMode::TileU,
        (false, true) => TexAddressMode::TileV,
        _ => TexAddressMode::Clamp,
    }
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn shade(f: &Frame, uv: [f32; 2], mut color: [f32; 4]) -> [f32; 4] {
    if let Some(c) = f.vertex_color {
        for (out, v) in color.iter_mut().zip(rgba(c, 1.)) {
            *out *= v;
        }
    }
    if let Some(g) = &f.gradient {
        let t = if g.vertical { 1. - uv[1] } else { uv[0] };
        for ((out, a), b) in color
            .iter_mut()
            .zip(rgba(g.min_color, 1.))
            .zip(rgba(g.max_color, 1.))
        {
            *out *= mix(a, b, t);
        }
    }
    color[3] *= f.effective_alpha;
    color
}
fn uv_at(f: &Frame, u: f32, v: f32) -> [f32; 2] {
    if let Some(q) = f.tex_coords_quad {
        return [
            mix(mix(q[0], q[4], u), mix(q[2], q[6], u), v),
            mix(mix(q[1], q[5], u), mix(q[3], q[7], u), v),
        ];
    }
    let (l, r, t, b) = f
        .cooldown_tex_coord_range
        .or(f.tex_coords)
        .or(f.atlas_tex_coords)
        .unwrap_or((0., 1., 0., 1.));
    [mix(l, r, u), mix(t, b, v)]
}
fn slice_remap_axis(
    t: f32,
    screen_len: f32,
    natural_len: f32,
    first: f32,
    last: f32,
    scale: f32,
) -> f32 {
    if !(0.0..=1.0).contains(&t)
        || (first <= 0.0 && last <= 0.0)
        || screen_len <= 0.0
        || natural_len <= 0.0
    {
        return t;
    }
    let sf = first * scale;
    let sl = last * scale;
    let margin_scale = if sf + sl > 0.0 {
        (screen_len / (sf + sl)).min(1.0)
    } else {
        1.0
    };
    let sf = sf * margin_scale;
    let sl = sl * margin_scale;
    let uf = (first / natural_len).clamp(0.0, 1.0);
    let ul = (1.0 - last / natural_len).clamp(uf, 1.0);
    let px = t * screen_len;
    if sf > 0.0 && px < sf {
        (px / sf) * uf
    } else if sl > 0.0 && px > screen_len - sl {
        ul + ((px - (screen_len - sl)) / sl) * (1.0 - ul)
    } else {
        let mid = (screen_len - sf - sl).max(1e-5);
        uf + ((px - sf) / mid) * (ul - uf)
    }
}
fn mask_uv(mask: Option<(&Frame, UiRect, u32, [f32; 2])>, [x, y]: [f32; 2]) -> [f32; 2] {
    mask.map_or([0.; 2], |(f, r, _, [sw, sh])| {
        let (sin, cos) = f.rotation.sin_cos();
        let dx = x - r.x - r.width * 0.5;
        let dy = y - r.y - r.height * 0.5;
        let raw_u = 0.5 + (cos * dx - sin * dy) / r.width;
        let raw_v = 0.5 + (sin * dx + cos * dy) / r.height;
        let (ml, mr, mt, mb) = f.texture_slice_margins;
        let u = slice_remap_axis(raw_u, r.width, sw, ml, mr, f.effective_scale);
        let v = slice_remap_axis(raw_v, r.height, sh, mt, mb, f.effective_scale);
        uv_at(f, u, v)
    })
}
fn is_hairline(size: f32) -> bool {
    size > 0. && size < 1.5
}
fn snap_border(rect: UiRect) -> UiRect {
    let axis = |start: f32, size: f32| {
        if is_hairline(size) {
            // Both edges of a narrow strip can round to the same pixel boundary.
            ((start + size * 0.5).floor(), 1.)
        } else {
            (start.round(), (start + size).round() - start.round())
        }
    };
    let (x, w) = axis(rect.x, rect.width);
    let (y, h) = axis(rect.y, rect.height);
    UiRect::new(x, y, w, h)
}
fn axis_edges(size: f32, first: f32, last: f32) -> [f32; 4] {
    let scale = (size / (first + last)).min(1.);
    [0., first * scale, size - last * scale, size]
}
fn status_fill(f: &Frame) -> [f32; 4] {
    let fraction = if f.statusbar_max > f.statusbar_min {
        ((f.statusbar_value - f.statusbar_min) / (f.statusbar_max - f.statusbar_min)).clamp(0., 1.)
            as f32
    } else {
        0.
    };
    let vertical = f.statusbar_orientation.eq_ignore_ascii_case("VERTICAL");
    let reversed = f.statusbar_reverse_fill ^ vertical;
    let (a, b) = if reversed {
        (1. - fraction, 1.)
    } else {
        (0., fraction)
    };
    if vertical {
        [0., a, 1., b]
    } else {
        [a, 0., b, 1.]
    }
}
fn line(s: &SimState, f: &Frame) -> Option<(UiRect, f32)> {
    let point = |a: &LineAnchor| {
        let t = s.widgets.get(a.target_id?)?;
        let r = screen_rect(s, t);
        let (x, y) = crate::layout::anchor_position(a.point, r.x, r.y, r.width, r.height);
        Some((x + a.x_offset, y - a.y_offset))
    };
    let (x, y) = point(f.line_start.as_ref()?)?;
    let (xx, yy) = point(f.line_end.as_ref()?)?;
    let (dx, dy) = (xx - x, yy - y);
    let len = dx.hypot(dy);
    let h = f.line_thickness * f.effective_scale;
    Some((
        UiRect::new((x + xx - len) * 0.5, (y + yy - h) * 0.5, len, h),
        -dy.atan2(dx),
    ))
}

pub(super) fn emit(
    s: &SimState,
    f: &Frame,
    owner: &Frame,
    mut rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    let mut rotation = f.rotation;
    let mut flags = 0;
    let mut progress = 0.;
    let mut color = f.color_texture.map_or([1.; 4], |c| rgba(c, 1.));
    let mut fill = [0., 0., 1., 1.];
    let texture = match f.widget_type {
        WidgetType::Cooldown => {
            let elapsed = f.cooldown_elapsed_since_start(s.clock.seconds());
            if !f.cooldown_draw_swipe {
                return;
            }
            progress = if let Some(p) = f.animated_radial_progress {
                p.clamp(0., 1.)
            } else if elapsed >= 0. && elapsed < f.cooldown_duration {
                (elapsed / f.cooldown_duration) as f32
            } else {
                return;
            };
            flags |= vertex_flags::COOLDOWN_SWIPE;
            if f.cooldown_reverse {
                flags |= vertex_flags::COOLDOWN_REVERSE;
            }
            color = [0., 0., 0., 0.62];
            if let Some(AttributeValue::String(v)) = f.attributes.get("__swipe_color") {
                for (out, v) in color.iter_mut().zip(v.split(',')) {
                    if let Ok(v) = v.parse() {
                        *out = v;
                    }
                }
            }
            f.cooldown_swipe_texture
                .as_deref()
                .and_then(|p| lookup.resolve(p))
        }
        WidgetType::Line => {
            let Some(shape) = line(s, f) else { return };
            (rect, rotation) = shape;
            srv(f, lookup)
        }
        WidgetType::StatusBar => {
            if f.statusbar_bar_id.is_some()
                || (f.statusbar_texture_path.is_none() && f.statusbar_color.is_none())
            {
                return;
            }
            fill = status_fill(f);
            color = f.statusbar_color.map_or([1.; 4], |c| rgba(c, 1.));
            f.statusbar_texture_path
                .as_deref()
                .and_then(|p| lookup.resolve(p))
        }
        _ => {
            if owner.statusbar_bar_id == Some(f.id) {
                fill = status_fill(owner);
            }
            if !has_content(f) {
                return;
            }
            srv(f, lookup)
        }
    };
    if rotation == 0.
        && matches!(f.widget_type, WidgetType::Texture | WidgetType::Line)
        && (is_hairline(rect.width) || is_hairline(rect.height))
        && rect.width > 0.
        && rect.height > 0.
    {
        rect = snap_border(rect);
    }
    if rotation == 0. && f.snap_to_pixel_grid {
        flags |= vertex_flags::SNAP_PIXEL_GRID;
    }
    let masks: [_; 3] = std::array::from_fn(|i| {
        let mask = s.widgets.get(*f.mask_textures.get(i)?)?;
        let r = screen_rect(s, mask);
        if r.width <= 0. || r.height <= 0. {
            return None;
        }
        let id = srv(mask, lookup)?;
        let nat = mask
            .texture_source_dimensions
            .map(|(w, h)| [w as f32, h as f32])
            .or_else(|| lookup.dimensions(id).map(|[w, h]| [w as f32, h as f32]))
            .unwrap_or([
                r.width / mask.effective_scale,
                r.height / mask.effective_scale,
            ]);
        Some((mask, r, id, nat))
    });
    let ids = masks.map(|m| m.map(|(_, _, id, _)| id));
    let mask_wrap =
        masks.map(|m| m.map_or([TexWrapMode::Clamp; 2], |(mf, ..)| [mf.wrap_h, mf.wrap_v]));
    let texel_snapping_bias = f.texel_snapping_bias.clamp(0.0, 1.0);
    let filter_mode = f.tex_filter;
    let (l, r, t, b) = f.texture_slice_margins;
    let natural_size = f.texture_source_dimensions.or_else(|| {
        let [width, height] = lookup.dimensions(texture?)?;
        let (l, r, t, b) = f.tex_coords.unwrap_or((0., 1., 0., 1.));
        Some((
            (width as f32 * (r - l).abs().min(1.)).round().max(1.) as u32,
            (height as f32 * (b - t).abs().min(1.)).round().max(1.) as u32,
        ))
    });
    let (sw, sh) = natural_size.map_or(
        (
            rect.width / f.effective_scale,
            rect.height / f.effective_scale,
        ),
        |(w, h)| (w as f32, h as f32),
    );
    if rect.width <= 0. || rect.height <= 0. || sw <= 0. || sh <= 0. {
        return;
    }
    let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let blend = blend(f);
    let desat = if owner.statusbar_bar_id == Some(f.id) {
        owner.statusbar_desaturation as f32
    } else {
        f32::from(f.desaturated)
    };
    let base = UiVertex {
        desat_and_progress: [desat, progress],
        tex_slot: texture.map_or(-1, |id| id as i32),
        mask0_slot: ids[0].map_or(-1, |id| id as i32),
        mask1_slot: ids[1].map_or(-1, |id| id as i32),
        mask2_slot: ids[2].map_or(-1, |id| id as i32),
        flags: flags | blend as u32,
        cell_bounds: [0., 0., 1., 1.],
        texel_snapping_bias,
        ..UiVertex::default()
    };
    // Emit an ordinary full texture as one quad without building a nine-slice grid.
    if rotation == 0.
        && f.texture_slice_margins == (0., 0., 0., 0.)
        && fill == [0., 0., 1., 1.]
        && f.texture_slice_mode != 1
        && !f.horiz_tile
        && !f.vert_tile
        && f.mask_textures.is_empty()
        && f.vertex_offsets.is_none()
        && f.tex_coords_quad.is_none()
        && f.cooldown_tex_coord_range
            .or(f.tex_coords)
            .or(f.atlas_tex_coords)
            .is_none()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && sw.is_finite()
        && sh.is_finite()
    {
        let vertices = CORNERS.map(|[u, v]| UiVertex {
            position: [
                center[0] + (u * rect.width - rect.width * 0.5),
                center[1] + (v * rect.height - rect.height * 0.5),
            ],
            tex_coords: [u, v],
            local_uv: [u, v],
            color: shade(f, [u, v], color),
            ..base
        });
        list.push_wow_quad(
            vertices,
            blend,
            clip,
            TexAddressMode::Clamp,
            texture,
            ids,
            filter_mode,
            [f.wrap_h, f.wrap_v],
            mask_wrap,
        );
        return;
    }
    let xs = axis_edges(rect.width, l * f.effective_scale, r * f.effective_scale);
    let ys = axis_edges(rect.height, t * f.effective_scale, b * f.effective_scale);
    let us = axis_edges(sw, l, r);
    let vs = axis_edges(sh, t, b);
    let (sin, cos) = (-rotation).sin_cos();
    for row in 0..3 {
        for col in 0..3 {
            let x0 = xs[col].max(fill[0] * rect.width);
            let x1 = xs[col + 1].min(fill[2] * rect.width);
            let y0 = ys[row].max(fill[1] * rect.height);
            let y1 = ys[row + 1].min(fill[3] * rect.height);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let tile_u = col == 1 && (f.horiz_tile || f.texture_slice_mode == 1);
            let tile_v = row == 1 && (f.vert_tile || f.texture_slice_mode == 1);
            let mut lo = uv_at(f, us[col] / sw, vs[row] / sh);
            let mut hi = uv_at(f, us[col + 1] / sw, vs[row + 1] / sh);
            let free_uv = f.tex_coords_quad.is_some()
                || lo.into_iter().chain(hi).any(|n| !(0. ..=1.).contains(&n));
            if free_uv {
                lo = [0., 0.];
                hi = [1., 1.];
            }
            let bounds = [
                lo[0].min(hi[0]),
                lo[1].min(hi[1]),
                lo[0].max(hi[0]),
                lo[1].max(hi[1]),
            ];
            let vertices = CORNERS.map(|[u, v]| {
                let x = mix(x0, x1, u);
                let y = mix(y0, y1, v);
                let local = [x / rect.width, y / rect.height];
                let dx = x - rect.width * 0.5;
                let dy = y - rect.height * 0.5;
                let mut position = [
                    center[0] + cos * dx - sin * dy,
                    center[1] + sin * dx + cos * dy,
                ];
                if let Some([ul, ll, ur, lr]) = f.vertex_offsets {
                    // Interpolate the four WoW corner offsets across slice seams.
                    let [u, v] = local;
                    position[0] +=
                        mix(mix(ul.0, ur.0, u), mix(ll.0, lr.0, u), v) * f.effective_scale;
                    position[1] -=
                        mix(mix(ul.1, ur.1, u), mix(ll.1, lr.1, u), v) * f.effective_scale;
                }
                let cu = (x - xs[col]) / (xs[col + 1] - xs[col]);
                let cv = (y - ys[row]) / (ys[row + 1] - ys[row]);
                let mut tex_coords = if free_uv {
                    uv_at(
                        f,
                        mix(us[col], us[col + 1], cu) / sw,
                        mix(vs[row], vs[row + 1], cv) / sh,
                    )
                } else {
                    [
                        if lo[0] > hi[0] { 1. - cu } else { cu },
                        if lo[1] > hi[1] { 1. - cv } else { cv },
                    ]
                };
                if !free_uv && tile_u {
                    tex_coords[0] *= (xs[col + 1] - xs[col])
                        / ((us[col + 1] - us[col]) * f.effective_scale).max(1.);
                }
                if !free_uv && tile_v {
                    tex_coords[1] *= (ys[row + 1] - ys[row])
                        / ((vs[row + 1] - vs[row]) * f.effective_scale).max(1.);
                }
                UiVertex {
                    position,
                    tex_coords,
                    color: shade(f, local, color),
                    local_uv: local,
                    mask0_uv: mask_uv(masks[0], position),
                    mask1_uv: mask_uv(masks[1], position),
                    mask2_uv: mask_uv(masks[2], position),
                    cell_bounds: bounds,
                    ..base
                }
            });
            let wrap_u = if tile_u {
                TexWrapMode::Repeat
            } else {
                f.wrap_h
            };
            let wrap_v = if tile_v {
                TexWrapMode::Repeat
            } else {
                f.wrap_v
            };
            list.push_wow_quad(
                vertices,
                blend,
                clip,
                address(tile_u, tile_v),
                texture,
                ids,
                filter_mode,
                [wrap_u, wrap_v],
                mask_wrap,
            );
        }
    }
}
pub(super) fn cooldown_edge(
    f: &Frame,
    rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    if !f.cooldown_draw_edge || f.cooldown_duration <= 0. {
        return;
    }
    let Some(srv) = f
        .cooldown_edge_texture
        .as_deref()
        .and_then(|p| lookup.resolve(p))
    else {
        return;
    };
    let k = f.cooldown_edge_scale as f32;
    if k <= 0. {
        return;
    }
    let w = rect.width * k;
    let h = rect.height * k;
    let bounds = UiRect::new(
        rect.x + (rect.width - w) * 0.5,
        rect.y + (rect.height - h) * 0.5,
        w,
        h,
    );
    let start = list.vertices.len();
    list.push_quad(
        bounds,
        rgba(f.cooldown_edge_color, f.effective_alpha),
        UiBlendMode::Blend,
        clip,
        Some(srv),
        [0., 1., 0., 1.],
        0.,
        TexAddressMode::Clamp,
        false,
    );
    if f.cooldown_use_circular_edge {
        for v in &mut list.vertices[start..] {
            v.flags |= vertex_flags::CIRCLE_CLIP;
        }
    }
}
pub(super) fn cooldown_bling(
    f: &Frame,
    now: f64,
    rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    if !f.cooldown_draw_bling || f.cooldown_duration <= 0. {
        return;
    }
    let rate = if f.cooldown_mod_rate > 0. {
        f.cooldown_mod_rate
    } else {
        1.
    };
    let age = now - (f.cooldown_start + f.cooldown_duration / rate);
    if !(0.0..0.35).contains(&age) {
        return;
    }
    list.push_quad(
        rect,
        [1., 0.88, 0.59, (1. - age / 0.35) as f32 * f.effective_alpha],
        UiBlendMode::Add,
        clip,
        f.cooldown_bling_texture
            .as_deref()
            .and_then(|p| lookup.resolve(p)),
        [0., 1., 0., 1.],
        0.,
        TexAddressMode::Clamp,
        false,
    );
}

pub(super) fn backdrop(
    f: &Frame,
    r: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    let bd = &f.backdrop;
    if !bd.enabled {
        list.push_solid_rect(
            r,
            [0.04, 0.04, 0.06, 0.95 * f.effective_alpha],
            UiBlendMode::Blend,
            clip,
        );
    } else if bd.bg_file.is_some() || bd.edge_file.is_none() {
        let (left, right, top, bottom) = if bd.inset_sides == (0., 0., 0., 0.) {
            (bd.insets, bd.insets, bd.insets, bd.insets)
        } else {
            bd.inset_sides
        };
        let k = f.effective_scale;
        let bg = UiRect::new(
            r.x + left * k,
            r.y + top * k,
            r.width - (left + right) * k,
            r.height - (top + bottom) * k,
        );
        let tile_size = if bd.tile_size > 0. {
            bd.tile_size
        } else {
            bd.edge_size
        } * k;
        let tile = bd.tile && tile_size > 0.;
        if bg.width > 0. && bg.height > 0. {
            let srv = bd.bg_file.as_deref().and_then(|p| lookup.resolve(p));
            let mut vertices = super::rect_vertices(bg, [rgba(bd.bg_color, f.effective_alpha); 4]);
            for v in &mut vertices {
                v.tex_slot = srv.map_or(-1, |s| s as i32);
                if tile {
                    v.tex_coords[0] *= bg.width / tile_size;
                    v.tex_coords[1] *= bg.height / tile_size;
                }
            }
            list.push_rich_quad(
                vertices,
                UiBlendMode::Blend,
                clip,
                address(tile, tile),
                srv,
                [None; 2],
            );
        }
    }
    let w = if bd.enabled {
        bd.edge_size * f.effective_scale
    } else {
        1.
    };
    if w <= 0. {
        return;
    }
    let srv = bd.edge_file.as_deref().and_then(|p| lookup.resolve(p));
    let tint = if bd.enabled {
        rgba(bd.border_color, f.effective_alpha)
    } else {
        [0.6, 0.6, 0.6, f.effective_alpha]
    };
    if bd.edge_file.as_deref().is_some_and(|p| !p.is_empty()) {
        // Cap corners at half the frame so small frames never draw overlapping pieces.
        let x = axis_edges(r.width, w, w);
        let y = axis_edges(r.height, w, w);
        for (col, (i, j)) in [
            (0, 1),
            (2, 1),
            (1, 0),
            (1, 2),
            (0, 0),
            (2, 0),
            (0, 2),
            (2, 2),
        ]
        .into_iter()
        .enumerate()
        {
            let width = x[i + 1] - x[i];
            let height = y[j + 1] - y[j];
            if width <= 0. || height <= 0. {
                continue;
            }
            let vertices = CORNERS.map(|[u, v]| {
                let position = [r.x + x[i] + width * u, r.y + y[j] + height * v];
                let mut vertex = super::colored_vertex(position, tint);
                vertex.cell_bounds = [col as f32 / 8., 0., (col + 1) as f32 / 8., 1.];
                vertex.tex_coords = match col {
                    0 | 1 => [u, v * if bd.tile_edge { height / w } else { 1. }],
                    2 | 3 => [v, (1. - u) * if bd.tile_edge { width / w } else { 1. }],
                    _ => [u, v],
                };
                vertex.tex_slot = srv.map_or(-1, |id| id as i32);
                vertex
            });
            let address = address(false, col < 4 && bd.tile_edge);
            list.push_rich_quad(vertices, UiBlendMode::Blend, clip, address, srv, [None; 2]);
        }
        return;
    }
    for edge in [
        UiRect::new(r.x, r.y, r.width, w),
        UiRect::new(r.x, r.y + r.height - w, r.width, w),
        UiRect::new(r.x, r.y + w, w, r.height - 2. * w),
        UiRect::new(r.x + r.width - w, r.y + w, w, r.height - 2. * w),
    ] {
        list.push_quad(
            if is_hairline(w) {
                snap_border(edge)
            } else {
                edge
            },
            tint,
            UiBlendMode::Blend,
            clip,
            srv,
            [0., 1., 0., 1.],
            0.,
            TexAddressMode::Clamp,
            false,
        )
    }
}
