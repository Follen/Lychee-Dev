use super::{Lookup, colored_vertex, rect_vertices, ring};
use crate::{widget::Frame, *};

pub(super) fn emit(
    f: &Frame,
    rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
    lookup: &mut Lookup<'_>,
) {
    let mask = f
        .minimap_mask_texture
        .as_deref()
        .filter(|p| !p.is_empty())
        .and_then(|p| lookup.resolve(p));
    let alpha = f.effective_alpha;
    let mut draw = |mut vertices: [UiVertex; 4], texture: Option<u32>| {
        for v in &mut vertices {
            v.tex_slot = texture.map_or(-1, |slot| slot as i32);
            v.local_uv = [
                (v.position[0] - rect.x) / rect.width,
                (v.position[1] - rect.y) / rect.height,
            ];
            v.mask0_uv = v.local_uv;
            if let Some(slot) = mask {
                v.mask0_slot = slot as i32;
            } else {
                v.flags |= vertex_flags::CIRCLE_CLIP;
            }
        }
        list.push_rich_quad(
            vertices,
            UiBlendMode::Blend,
            clip,
            TexAddressMode::Clamp,
            texture,
            [mask, None],
        );
    };
    // The simulator supplies no terrain tiles. Keep the ground legible behind addon pins.
    draw(
        rect_vertices(
            rect,
            [
                [0.19, 0.27, 0.19, alpha],
                [0.29, 0.32, 0.20, alpha],
                [0.13, 0.20, 0.16, alpha],
                [0.19, 0.23, 0.16, alpha],
            ],
        ),
        None,
    );
    let unit = f.effective_scale.min(rect.width.min(rect.height) / 24.);
    let rim = [0.61, 0.53, 0.34, alpha];
    ring(rect, 2. * unit, 64, |points| {
        draw(points.map(|p| colored_vertex(p, rim)), None)
    });
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let tick = 5. * unit;
    for (r, color) in [
        (
            UiRect::new(cx - unit, rect.y + unit, 2. * unit, tick),
            [1., 0.86, 0.47, alpha],
        ),
        (
            UiRect::new(
                cx - unit,
                rect.y + rect.height - tick - unit,
                2. * unit,
                tick,
            ),
            rim,
        ),
        (UiRect::new(rect.x + unit, cy - unit, tick, 2. * unit), rim),
        (
            UiRect::new(
                rect.x + rect.width - tick - unit,
                cy - unit,
                tick,
                2. * unit,
            ),
            rim,
        ),
    ] {
        draw(rect_vertices(r, [color; 4]), None);
    }
    let size = (16. * f.effective_scale).min(rect.width.min(rect.height) * 0.32);
    let half = size * 0.5;
    if let Some(slot) = f
        .minimap_player_texture
        .as_deref()
        .filter(|p| !p.is_empty())
        .and_then(|p| lookup.resolve(p))
    {
        let bounds = UiRect::new(cx - half, cy - half, size, size);
        draw(rect_vertices(bounds, [[1., 1., 1., alpha]; 4]), Some(slot));
    } else {
        let light = [1., 0.94, 0.69, alpha];
        let gold = [0.90, 0.65, 0.26, alpha];
        draw(
            [
                colored_vertex([cx, cy - half], light),
                colored_vertex([cx + half * 0.72, cy + half], gold),
                colored_vertex([cx, cy + half * 0.44], gold),
                colored_vertex([cx - half * 0.72, cy + half], light),
            ],
            None,
        );
    }
}
