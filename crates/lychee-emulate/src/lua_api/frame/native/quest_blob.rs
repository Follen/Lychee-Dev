// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (map_frames and frame_substates, GPL-3.0-only).
use super::*;
pub(super) fn set_fill_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, BlobTextureField::Fill)
}

pub(super) fn set_fill_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, BlobAlphaField::Fill)
}

pub(super) fn set_border_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, BlobTextureField::Border)
}

pub(super) fn set_border_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, BlobAlphaField::Border)
}

enum BlobTextureField {
    Fill,
    Border,
}

enum BlobAlphaField {
    Fill,
    Border,
}

fn set_blob_texture(state: &mut LuaState, field: BlobTextureField) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let texture = val_to_string(state, stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    let blob = sim.gameplay.quest_blobs.entry(id).or_default();
    match field {
        BlobTextureField::Fill => blob.fill_texture = texture,
        BlobTextureField::Border => blob.border_texture = texture,
    }
    Ok(0)
}

fn set_blob_alpha(state: &mut LuaState, field: BlobAlphaField) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let alpha = match stack_val(state, 2) {
        Val::Num(value) => Some(value),
        _ => None,
    };
    let mut sim = borrow_state_mut(state)?;
    let blob = sim.gameplay.quest_blobs.entry(id).or_default();
    match field {
        BlobAlphaField::Fill => blob.fill_alpha = alpha,
        BlobAlphaField::Border => blob.border_alpha = alpha,
    }
    Ok(0)
}

pub(super) fn set_border_scalar(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scalar = match stack_val(state, 2) {
        Val::Num(value) => Some(value),
        _ => None,
    };
    borrow_state_mut(state)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .border_scalar = scalar;
    Ok(0)
}

pub(super) fn set_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = u32::from_stack(s, 2)?;
    borrow_state_mut(s)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .map_id = map;
    Ok(0)
}
pub(super) fn get_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = borrow_state(s)?
        .gameplay
        .quest_blobs
        .get(&id)
        .map_or(0, |b| b.map_id);
    map.into_stack(s)
}
pub(super) fn draw_none(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    borrow_state_mut(s)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .active
        .clear();
    Ok(0)
}
pub(super) fn draw_all(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let mut h = borrow_state_mut(s)?;
    let blob = h.gameplay.quest_blobs.entry(id).or_default();
    blob.active = blob.polygons.keys().copied().collect();
    Ok(0)
}
pub(super) fn draw_blob(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let quest = u32::from_stack(s, 2)?;
    let draw = arg_bool(s, 3);
    let mut h = borrow_state_mut(s)?;
    let active = &mut h.gameplay.quest_blobs.entry(id).or_default().active;
    if draw {
        active.insert(quest);
    } else {
        active.remove(&quest);
    }
    Ok(0)
}
fn contains(polygon: &[(f64, f64)], x: f64, y: f64) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &(px, py) in polygon {
        let (qx, qy) = previous;
        if (py > y) != (qy > y) && x < (qx - px) * (y - py) / (qy - py) + px {
            inside = !inside;
        }
        previous = (px, py);
    }
    inside
}
pub(super) fn mouse_over(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let x = f64::from_stack(s, 2)?;
    let y = f64::from_stack(s, 3)?;
    let host = borrow_state(s)?;
    let Some(blob) = host.gameplay.quest_blobs.get(&id) else {
        return Ok(0);
    };
    let mut hits = blob.active.iter().filter(|id| {
        blob.polygons
            .get(id)
            .is_some_and(|poly| contains(poly, x, y))
    });
    let Some(&quest) = hits.next() else {
        return Ok(0);
    };
    let count = 1 + hits.count() as u32;
    drop(host);
    (quest, count).into_stack(s)
}
