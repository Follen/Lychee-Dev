// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/runtime.rs, GPL-3.0-only).
use super::resolve_anim_target_id;
struct FlipbookUpdate {
    child_key: Option<String>,
    frame_index: u32,
    rows: u32,
    columns: u32,
    frames: u32,
}

pub(super) fn apply_group_flipbook_state(sim: &mut crate::lua_api::SimState, group_id: u64) {
    let Some(group) = sim.animation_groups.get(&group_id) else {
        return;
    };
    let owner_id = group.owner_frame_id;
    let updates = collect_group_flipbook_updates(group);
    apply_group_flipbook_updates(sim, owner_id, &updates);
}

fn collect_group_flipbook_updates(
    group: &crate::lua_api::animation::AnimGroupState,
) -> Vec<FlipbookUpdate> {
    group
        .animations
        .iter()
        .filter_map(|animation| {
            flipbook_frame_index(animation).map(|frame_index| FlipbookUpdate {
                child_key: animation.child_key.clone(),
                frame_index,
                rows: animation.flipbook_rows,
                columns: animation.flipbook_columns,
                frames: animation.flipbook_frames,
            })
        })
        .collect()
}

fn apply_group_flipbook_updates(
    sim: &mut crate::lua_api::SimState,
    owner_id: u64,
    updates: &[FlipbookUpdate],
) {
    for update in updates {
        let Some(target_id) = resolve_anim_target_id(sim, owner_id, update.child_key.as_deref())
        else {
            continue;
        };
        let Some(frame) = sim.widgets.get_mut_visual(target_id) else {
            continue;
        };
        if let Some(tex_coords) = flipbook_tex_coords(
            frame.atlas_tex_coords.or(frame.tex_coords),
            update.rows,
            update.columns,
            update.frames,
            update.frame_index,
        ) {
            frame.tex_coords = Some(tex_coords);
            frame.tex_coords_quad = None;
        }
    }
}

fn flipbook_frame_index(animation: &crate::lua_api::animation::AnimState) -> Option<u32> {
    if !matches!(
        animation.anim_type,
        crate::lua_api::animation::AnimationType::FlipBook
    ) {
        return None;
    }
    let frames = animation.flipbook_frames;
    let columns = animation.flipbook_columns;
    let rows = animation.flipbook_rows;
    if frames == 0 || columns == 0 || rows == 0 {
        return None;
    }
    let duration = animation.duration.max(0.0);
    let frame_index = if duration <= 0.0 {
        0
    } else {
        let progress = (animation.elapsed / duration).clamp(0.0, 1.0);
        let candidate = (progress * frames as f64).floor() as u32;
        candidate.min(frames.saturating_sub(1))
    };
    Some(frame_index)
}

fn flipbook_tex_coords(
    atlas_tex_coords: Option<(f32, f32, f32, f32)>,
    rows: u32,
    columns: u32,
    frames: u32,
    frame_index: u32,
) -> Option<(f32, f32, f32, f32)> {
    let (al, ar, at, ab) = atlas_tex_coords?;
    if rows == 0 || columns == 0 || frames == 0 {
        return None;
    }
    let frame_index = frame_index.min(frames.saturating_sub(1));
    let row = frame_index / columns;
    if row >= rows {
        return None;
    }
    let col = frame_index % columns;
    let width = (ar - al) / columns as f32;
    let height = (ab - at) / rows as f32;
    let left = al + col as f32 * width;
    let right = left + width;
    let top = at + row as f32 * height;
    let bottom = top + height;
    Some((left, right, top, bottom))
}
