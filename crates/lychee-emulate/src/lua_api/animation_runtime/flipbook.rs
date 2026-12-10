// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/runtime.rs, GPL-3.0-only).
use crate::lua_api::animation::AnimState;
use crate::widget::Frame;

type UvRect = (f32, f32, f32, f32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TextureCoords {
    rect: Option<UvRect>,
    quad: Option<[f32; 8]>,
}

impl TextureCoords {
    pub(super) fn read(frame: &Frame) -> Self {
        Self {
            rect: frame.tex_coords,
            quad: frame.tex_coords_quad,
        }
    }

    pub(super) fn write(self, frame: &mut Frame) {
        frame.tex_coords = self.rect;
        frame.tex_coords_quad = self.quad;
    }

    pub(super) fn translate(&mut self, [u, v]: [f32; 2], atlas: Option<UvRect>) {
        if u == 0. && v == 0. {
            return;
        }
        if let Some(quad) = &mut self.quad {
            for corner in quad.as_chunks_mut::<2>().0 {
                corner[0] += u;
                corner[1] += v;
            }
        }
        if self.rect.is_some() || self.quad.is_none() {
            let (l, r, t, b) = self.rect.or(atlas).unwrap_or((0., 1., 0., 1.));
            self.rect = Some((l + u, r + u, t + v, b + v));
        }
    }

    pub(super) fn flipbook(&mut self, anim: &AnimState, progress: f64, atlas: Option<UvRect>) {
        let (rows, cols) = (anim.flipbook_rows, anim.flipbook_columns);
        let frames = anim.flipbook_frames.min(rows.saturating_mul(cols));
        if frames == 0 {
            return;
        }
        let cell = ((progress * f64::from(frames)) as u32).min(frames - 1);
        let (x, y) = (cell % cols, cell / cols);
        let (u0, u1) = (x as f32 / cols as f32, (x + 1) as f32 / cols as f32);
        let (v0, v1) = (y as f32 / rows as f32, (y + 1) as f32 / rows as f32);
        if let Some(quad) = self.quad {
            let corners = [[u0, v0], [u0, v1], [u1, v0], [u1, v1]];
            self.quad = Some(std::array::from_fn(|index| {
                let axis = index % 2;
                let [u, v] = corners[index / 2];
                let top = quad[axis] + u * (quad[4 + axis] - quad[axis]);
                let bottom = quad[2 + axis] + u * (quad[6 + axis] - quad[2 + axis]);
                top + v * (bottom - top)
            }));
        } else {
            let (l, r, t, b) = self.rect.or(atlas).unwrap_or((0., 1., 0., 1.));
            self.rect = Some((
                l + u0 * (r - l),
                l + u1 * (r - l),
                t + v0 * (b - t),
                t + v1 * (b - t),
            ));
        }
    }
}
