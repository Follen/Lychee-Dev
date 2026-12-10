// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/vertex_color.rs, GPL-3.0-only).
use crate::{lua_api::animation::AnimState, widget::Color};

pub(super) fn interpolate_rgba(animation: &AnimState, progress: f64) -> Color {
    let channels: [f32; 4] = std::array::from_fn(|index| {
        let start = animation.start_color[index];
        let end = animation.end_color[index];
        (start + (end - start) * progress) as f32
    });
    let [r, g, b, a] = channels;
    Color::new(r, g, b, a)
}
