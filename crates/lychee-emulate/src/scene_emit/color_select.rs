use super::{colored_vertex, rect_vertices, ring};
use crate::{
    widget::{DrawLayer, Frame},
    *,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Wheel,
    Value,
    WheelThumb,
    ValueThumb,
}

impl Part {
    const SLOTS: [(Self, &'static str); 4] = [
        (Self::Wheel, "ColorWheelTexture"),
        (Self::Value, "ColorValueTexture"),
        (Self::WheelThumb, "ColorWheelThumbTexture"),
        (Self::ValueThumb, "ColorValueThumbTexture"),
    ];

    pub(super) fn layer(self) -> DrawLayer {
        match self {
            Self::Wheel | Self::Value => DrawLayer::Artwork,
            Self::WheelThumb | Self::ValueThumb => DrawLayer::Overlay,
        }
    }
}

pub(crate) fn surfaces(s: &SimState, f: &Frame) -> (UiRect, UiRect) {
    let base = f.layout_rect.unwrap_or_default();
    let scrolled = super::screen_rect(s, f);
    let scroll_x = base.x - scrolled.x;
    let scroll_y = base.y - scrolled.y;
    let p = parts(s, f, scrolled, scroll_x, scroll_y);
    (p[0].2, p[1].2)
}

pub(super) fn is_attachment(owner: &Frame, id: u64) -> bool {
    Part::SLOTS
        .iter()
        .any(|(_, key)| owner.children_keys.get(*key) == Some(&id))
}

pub(super) fn parts<'a>(
    s: &'a SimState,
    f: &Frame,
    rect: UiRect,
    scroll_x: f32,
    scroll_y: f32,
) -> [(Part, Option<&'a Frame>, UiRect); 4] {
    let children =
        Part::SLOTS.map(|(_, key)| f.children_keys.get(key).and_then(|id| s.widgets.get(*id)));
    let k = f.effective_scale;
    let bar_width = (14. * k).min(rect.width * 0.16);
    let gap = (6. * k).min(rect.width * 0.06);
    let diameter = (rect.width - bar_width - gap).min(rect.height);
    let x = rect.x + (rect.width - diameter - gap - bar_width) * 0.5;
    let y = rect.y + (rect.height - diameter) * 0.5;
    let surface = |child: Option<&Frame>, mut fallback: UiRect| {
        if let Some(c) = child {
            if !c.anchors.is_empty()
                && let Some(mut r) = c.layout_rect
            {
                r.x -= scroll_x;
                r.y -= scroll_y;
                return r;
            }
            if c.width > 0. {
                fallback.width = c.width * c.effective_scale;
            }
            if c.height > 0. {
                fallback.height = c.height * c.effective_scale;
            }
        }
        fallback
    };
    let wheel = surface(children[0], UiRect::new(x, y, diameter, diameter));
    let bar = surface(
        children[1],
        UiRect::new(x + diameter + gap, y, bar_width, diameter),
    );
    let thumb = |child, track: UiRect, u, v, w, h| {
        if track.width <= 0. || track.height <= 0. {
            return UiRect::default();
        }
        let size = surface(child, UiRect::new(0., 0., w, h));
        UiRect::new(
            track.x + track.width * u - size.width * 0.5,
            track.y + track.height * v - size.height * 0.5,
            size.width,
            size.height,
        )
    };
    let (hue, sat, value) = f.color_select_hsv;
    let (sin, cos) = hue.to_radians().sin_cos();
    let sat = sat.clamp(0., 1.);
    let wheel_thumb = thumb(
        children[2],
        wheel,
        0.5 * (1. + cos * sat),
        0.5 * (1. - sin * sat),
        10. * k,
        10. * k,
    );
    let value_thumb = thumb(
        children[3],
        bar,
        0.5,
        1. - value.clamp(0., 1.),
        bar.width + 4. * k,
        4. * k,
    );
    let rects = [wheel, bar, wheel_thumb, value_thumb];
    std::array::from_fn(|i| (Part::SLOTS[i].0, children[i], rects[i]))
}

// At full value one RGB channel is 1, and the others rotate through six linear ramps.
fn hue_color(degrees: f32, sat: f32, alpha: f32) -> [f32; 4] {
    let h = degrees.rem_euclid(360.) / 60.;
    let channel = |offset: f32| {
        let k = (offset + h) % 6.;
        1. - sat * k.min(4. - k).clamp(0., 1.)
    };
    [channel(5.), channel(3.), channel(1.), alpha]
}

pub(super) fn emit(
    part: Part,
    (hue, sat, _): (f32, f32, f32),
    alpha: f32,
    rect: UiRect,
    clip: [i32; 4],
    list: &mut StrataDrawList,
) {
    let white = [1., 1., 1., alpha];
    let black = [0., 0., 0., alpha];
    let mut draw = |vertices| {
        list.push_rich_quad(
            vertices,
            UiBlendMode::Blend,
            clip,
            TexAddressMode::Clamp,
            None,
            [None; 2],
        )
    };
    match part {
        Part::Wheel => {
            const SEGMENTS: usize = 48;
            let cx = rect.x + rect.width * 0.5;
            let cy = rect.y + rect.height * 0.5;
            let center = colored_vertex([cx, cy], white);
            let rim = |i: usize| {
                let degrees = (i % SEGMENTS) as f32 * (360. / SEGMENTS as f32);
                let (sin, cos) = degrees.to_radians().sin_cos();
                colored_vertex(
                    [cx + cos * rect.width * 0.5, cy - sin * rect.height * 0.5],
                    hue_color(degrees, 1., alpha),
                )
            };
            for i in 0..SEGMENTS {
                draw([center, rim(i + 1), rim(i), center]);
            }
        }
        Part::Value => {
            let high = hue_color(hue, sat.clamp(0., 1.), alpha);
            draw(rect_vertices(rect, [high, high, black, black]));
        }
        Part::WheelThumb => {
            let line = (rect.width.min(rect.height) * 0.12).max(0.75);
            for (inset, color) in [(0., black), (line, white)] {
                let r = UiRect::new(
                    rect.x + inset,
                    rect.y + inset,
                    rect.width - 2. * inset,
                    rect.height - 2. * inset,
                );
                if r.width > 0. && r.height > 0. {
                    ring(r, line, 24, |p| draw(p.map(|pt| colored_vertex(pt, color))));
                }
            }
        }
        Part::ValueThumb => {
            draw(rect_vertices(rect, [black; 4]));
            let line = (rect.height * 0.25).min(rect.width * 0.25);
            let inner = UiRect::new(
                rect.x + line,
                rect.y + line,
                rect.width - 2. * line,
                rect.height - 2. * line,
            );
            draw(rect_vertices(inner, [white; 4]));
        }
    }
}
