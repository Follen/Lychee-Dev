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
            .and_then(|n| lookup.resolve(&format!("filedataid:{n}")))
    }
}
fn blend(f: &Frame) -> UiBlendMode {
    match f.blend_mode {
        BlendMode::Alpha => UiBlendMode::Blend,
        BlendMode::Opaque => UiBlendMode::Disable,
        BlendMode::AlphaKey => UiBlendMode::AlphaKey,
        BlendMode::Additive => UiBlendMode::Add,
        BlendMode::Modulate => UiBlendMode::Mod,
        BlendMode::Mod2x => UiBlendMode::Mod2x,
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
fn mask_uv(mask: Option<(&Frame, UiRect, u32)>, [x, y]: [f32; 2]) -> [f32; 2] {
    mask.map_or([0.; 2], |(f, r, _)| {
        let (sin, cos) = f.rotation.sin_cos();
        let dx = x - r.x - r.width * 0.5;
        let dy = y - r.y - r.height * 0.5;
        uv_at(
            f,
            0.5 + (cos * dx - sin * dy) / r.width,
            0.5 + (sin * dx + cos * dy) / r.height,
        )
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
            if !f.cooldown_draw_swipe || elapsed < 0. || elapsed >= f.cooldown_duration {
                return;
            }
            progress = (elapsed / f.cooldown_duration) as f32;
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
            if f.texture.is_none()
                && f.texture_file_data_id.is_none()
                && f.color_texture.is_none()
                && f.gradient.is_none()
            {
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
    let masks: [_; 2] = std::array::from_fn(|i| {
        let mask = s.widgets.get(*f.mask_textures.get(i)?)?;
        let r = screen_rect(s, mask);
        if r.width <= 0. || r.height <= 0. {
            return None;
        }
        Some((mask, r, srv(mask, lookup)?))
    });
    let ids = masks.map(|m| m.map(|(_, _, id)| id));
    if ids[0].is_some() {
        flags |= vertex_flags::MASK0_LUMINANCE;
    }
    if ids[1].is_some() {
        flags |= vertex_flags::MASK1_LUMINANCE;
    }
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
    let xs = axis_edges(rect.width, l * f.effective_scale, r * f.effective_scale);
    let ys = axis_edges(rect.height, t * f.effective_scale, b * f.effective_scale);
    let us = axis_edges(sw, l, r);
    let vs = axis_edges(sh, t, b);
    let (sin, cos) = (-rotation).sin_cos();
    let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
    let blend = blend(f);
    let desat = if owner.statusbar_bar_id == Some(f.id) {
        owner.statusbar_desaturation as f32
    } else {
        f32::from(f.desaturated)
    };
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
                let position = [
                    center[0] + cos * dx - sin * dy,
                    center[1] + sin * dx + cos * dy,
                ];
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
                    desat_and_progress: [desat, progress],
                    tex_slot: texture.map_or(-1, |id| id as i32),
                    mask0_slot: ids[0].map_or(-1, |id| id as i32),
                    mask1_slot: ids[1].map_or(-1, |id| id as i32),
                    flags: flags | blend as u32,
                    cell_bounds: bounds,
                }
            });
            list.push_rich_quad(vertices, blend, clip, address(tile_u, tile_v), texture, ids);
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
pub(super) fn backdrop(
    f: &Frame,
    r: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    let bd = &f.backdrop;
    let fill = if bd.enabled {
        rgba(bd.bg_color, f.effective_alpha)
    } else {
        [0.04, 0.04, 0.06, 0.95 * f.effective_alpha]
    };
    list.push_quad(
        r,
        fill,
        UiBlendMode::Blend,
        clip,
        bd.bg_file.as_deref().and_then(|p| lookup.resolve(p)),
        [0., 1., 0., 1.],
        0.,
        TexAddressMode::Clamp,
        false,
    );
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
