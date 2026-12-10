use super::{
    flipbook::TextureCoords, line::LineGeometry, path_runtime::interpolate_path,
    vertex_color::interpolate_rgba,
};
use crate::UiSize;
use crate::lua_api::animation::{AnimState, AnimationScale, AnimationType};
use crate::widget::{AnchorPoint, Color, Frame, WidgetRegistry, WidgetType};

#[derive(Debug, Default, Clone, Copy)]
struct TargetProperties {
    alpha: Option<f32>,
    tint: Option<Option<Color>>,
    offset: Option<[f32; 2]>,
    scale: Option<FrameScale>,
    rotation: Option<f32>,
    line: Option<LineGeometry>,
    coords: Option<TextureCoords>,
    radial: Option<Option<f32>>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct TargetPlayback {
    original: TargetProperties,
    sampled: TargetProperties,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FrameScale {
    scale: f32,
    overlay: Option<AnimationScale>,
}

impl FrameScale {
    fn read(frame: &Frame) -> Self {
        Self {
            scale: frame.scale,
            overlay: frame.anim_scale,
        }
    }

    fn apply(&mut self, factors: [f32; 2], anim: &AnimState) {
        if factors == [1., 1.] {
            return;
        }
        let overlay = self.overlay.get_or_insert(AnimationScale {
            local_scale: self.scale,
            factors: [1.; 2],
            origin_shift: [0.; 2],
            offset_shift: [0.; 2],
        });
        let origin = AnchorPoint::from_str(&anim.origin_point).unwrap_or_default();
        let (x, y) = crate::layout::anchor_position(origin, 0., 0., 1., 1.);
        let pivot = [x, y];
        let offset = [anim.origin_offset[0] as f32, -anim.origin_offset[1] as f32];
        for axis in 0..2 {
            overlay.origin_shift[axis] +=
                pivot[axis] * overlay.factors[axis] * (1. - factors[axis]);
            overlay.offset_shift[axis] += offset[axis] * (1. - factors[axis]);
            overlay.factors[axis] *= factors[axis];
        }
        // Descendants inherit the horizontal scale. Layout applies both axes to the target.
        self.scale = overlay.local_scale * overlay.factors[0];
    }
}

fn scales(anim: &AnimState, progress: f64) -> [f32; 2] {
    let to = if anim.scale_to == [1.; 2] {
        anim.scale
    } else {
        anim.scale_to
    };
    std::array::from_fn(|axis| {
        (anim.scale_from[axis] + (to[axis] - anim.scale_from[axis]) * progress) as f32
    })
}

fn sample<'a, T: Copy>(
    original: &mut Option<T>,
    sampled: &'a mut Option<T>,
    initial: T,
) -> &'a mut T {
    sampled.get_or_insert(*original.get_or_insert(initial))
}

impl TargetPlayback {
    pub(super) fn begin_sample(&mut self) {
        self.sampled = self.original;
    }

    pub(super) fn sample(
        &mut self,
        anim: &AnimState,
        progress: f64,
        frame: &Frame,
        widgets: &WidgetRegistry,
        viewport: UiSize,
    ) {
        let base = &mut self.original;
        let next = &mut self.sampled;
        match anim.anim_type {
            AnimationType::Alpha => {
                base.alpha.get_or_insert(frame.alpha);
                next.alpha =
                    Some((anim.from_alpha + (anim.to_alpha - anim.from_alpha) * progress) as f32);
            }
            AnimationType::VertexColor if frame.widget_type == WidgetType::Texture => {
                base.tint.get_or_insert(frame.vertex_color);
                next.tint = Some(Some(interpolate_rgba(anim, progress)));
            }
            AnimationType::Translation | AnimationType::Path => {
                let displacement = if anim.anim_type == AnimationType::Path {
                    let Some(point) = interpolate_path(anim, progress) else {
                        return;
                    };
                    point
                } else {
                    anim.translation_offset.map(|v| (v * progress) as f32)
                };
                let offset = sample(
                    &mut base.offset,
                    &mut next.offset,
                    [frame.anim_offset_x, frame.anim_offset_y],
                );
                offset[0] += displacement[0];
                offset[1] += displacement[1];
            }
            AnimationType::Scale => {
                sample(&mut base.scale, &mut next.scale, FrameScale::read(frame))
                    .apply(scales(anim, progress), anim);
            }
            AnimationType::Rotation => {
                *sample(&mut base.rotation, &mut next.rotation, frame.rotation) +=
                    (anim.rotation_degrees.to_radians() * progress) as f32;
            }
            AnimationType::LineScale | AnimationType::LineTranslation
                if frame.widget_type == WidgetType::Line =>
            {
                let Some(initial) = LineGeometry::read(frame) else {
                    return;
                };
                let line = sample(&mut base.line, &mut next.line, initial);
                if anim.anim_type == AnimationType::LineScale {
                    line.scale(
                        widgets,
                        viewport,
                        frame,
                        scales(anim, progress),
                        &anim.origin_point,
                        anim.origin_offset,
                    );
                } else {
                    line.translate(anim.translation_offset.map(|v| (v * progress) as f32));
                }
            }
            AnimationType::TextureCoordTranslation | AnimationType::FlipBook
                if frame.widget_type == WidgetType::Texture =>
            {
                let uv = sample(
                    &mut base.coords,
                    &mut next.coords,
                    TextureCoords::read(frame),
                );
                if anim.anim_type == AnimationType::FlipBook {
                    uv.flipbook(anim, progress, frame.atlas_tex_coords);
                } else {
                    uv.translate(
                        anim.translation_offset.map(|v| (v * progress) as f32),
                        frame.atlas_tex_coords,
                    );
                }
            }
            AnimationType::RadialProgress if frame.widget_type == WidgetType::Cooldown => {
                base.radial.get_or_insert(frame.animated_radial_progress);
                let percent = anim.from_percent + (anim.to_percent - anim.from_percent) * progress;
                next.radial = Some(Some(percent.clamp(0., 1.) as f32));
            }
            _ => {}
        }
    }

    pub(super) fn apply(&self, widgets: &mut WidgetRegistry, id: u64) {
        self.sampled.write(widgets, id);
    }

    pub(super) fn restore(&self, widgets: &mut WidgetRegistry, id: u64, keep_final_alpha: bool) {
        let mut restored = self.original;
        if keep_final_alpha {
            restored.alpha = self.sampled.alpha;
        }
        restored.write(widgets, id);
    }
}

impl TargetProperties {
    fn write(&self, widgets: &mut WidgetRegistry, id: u64) {
        let Some(frame) = widgets.get(id) else { return };
        let alpha = self.alpha.filter(|a| *a != frame.alpha);
        let tint = self.tint.filter(|t| *t != frame.vertex_color);
        let offset = self
            .offset
            .filter(|p| *p != [frame.anim_offset_x, frame.anim_offset_y]);
        let parent_id = frame.parent_id;
        let scale = self.scale.filter(|s| *s != FrameScale::read(frame));
        let line = self.line.filter(|l| Some(*l) != LineGeometry::read(frame));
        let rotation = self.rotation.filter(|r| *r != frame.rotation);
        let coords = self.coords.filter(|uv| *uv != TextureCoords::read(frame));
        let radial = self.radial.filter(|p| *p != frame.animated_radial_progress);
        if rotation.is_some() || coords.is_some() || radial.is_some() || tint.is_some() {
            let f = widgets.get_mut_visual(id).unwrap();
            if let Some(tint) = tint {
                f.vertex_color = tint;
            }
            if let Some(rotation) = rotation {
                f.rotation = rotation;
            }
            if let Some(coords) = coords {
                coords.write(f);
            }
            if let Some(radial) = radial {
                f.animated_radial_progress = radial;
            }
        }
        if let Some(alpha) = alpha {
            widgets.get_mut_layout(id).unwrap().alpha = alpha;
            let inherited = parent_id
                .and_then(|p| widgets.get(p))
                .map_or(1., |p| p.effective_alpha);
            widgets.propagate_effective_alpha(id, inherited);
        }
        if scale.is_some() || line.is_some() || offset.is_some() {
            let f = widgets.get_mut_layout(id).unwrap();
            if let Some(offset) = offset {
                [f.anim_offset_x, f.anim_offset_y] = offset;
            }
            if let Some(line) = line {
                line.write(f);
            }
            if let Some(scale) = scale {
                f.anim_scale = scale.overlay;
                let changed = f.scale != scale.scale;
                f.scale = scale.scale;
                if changed {
                    let inherited = f
                        .parent_id
                        .and_then(|p| widgets.get(p))
                        .map_or(1., |p| p.effective_scale);
                    widgets.propagate_effective_scale(id, inherited);
                }
            }
            widgets.mark_rect_dirty(id);
        }
    }
}
