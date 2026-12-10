// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/path_runtime.rs, GPL-3.0-only).
//! Path and Translation share target resolution and presentation offsets.
//! SMOOTH is simulator policy: uniform Catmull–Rom, not established native parity.
use crate::lua_api::animation::AnimState;

pub(super) fn interpolate_path(animation: &AnimState, progress: f64) -> Option<[f32; 2]> {
    let points = animation.ordered_control_points();
    if points.len() < 2 {
        return None;
    }
    let segment_count = points.len() - 1;
    let segment_position = progress * segment_count as f64;
    let index = (segment_position.floor() as usize).min(segment_count - 1);
    let fraction = segment_position - index as f64;
    let offsets = [
        points[index.saturating_sub(1)].offset,
        points[index].offset,
        points[index + 1].offset,
        points[(index + 2).min(points.len() - 1)].offset,
    ];
    interpolate_segment(&animation.curve, offsets, fraction)
}

fn interpolate_segment(
    curve: &str,
    [previous, start, end, next]: [[f64; 2]; 4],
    fraction: f64,
) -> Option<[f32; 2]> {
    match curve {
        "NONE" => Some(std::array::from_fn(|axis| {
            (start[axis] + (end[axis] - start[axis]) * fraction) as f32
        })),
        "SMOOTH" => Some(std::array::from_fn(|axis| {
            catmull_rom(
                [previous[axis], start[axis], end[axis], next[axis]],
                fraction,
            ) as f32
        })),
        _ => None,
    }
}

fn catmull_rom([p0, p1, p2, p3]: [f64; 4], t: f64) -> f64 {
    0.5 * (2.0 * p1
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t)
}
