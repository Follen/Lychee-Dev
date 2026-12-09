// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/frame_buffer.rs, GPL-3.0-only).
use super::*;

pub(super) fn is_frame_buffer(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.is_frame_buffer)
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn rotate_textures(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let radians = match stack_val(state, 2) {
        Val::Num(n) => n as f32,
        _ => 0.0,
    };
    let mut sim = borrow_state_mut(state)?;
    rotate_descendant_textures(&mut sim, id, radians);
    Ok(0)
}

pub(super) fn rotate_descendant_textures(
    sim: &mut crate::lua_api::SimState,
    frame_id: u64,
    radians: f32,
) {
    let mut pending = vec![frame_id];
    while let Some(current_id) = pending.pop() {
        let Some(frame) = sim.widgets.get(current_id) else {
            continue;
        };
        let child_ids = frame.children.clone();
        pending.extend(child_ids.iter().copied());
        for child_id in child_ids {
            if let Some(child) = sim.widgets.get_mut_visual(child_id)
                && child.widget_type == crate::widget::WidgetType::Texture
            {
                child.rotation = radians;
            }
        }
    }
}

pub(super) fn set_is_frame_buffer(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.is_frame_buffer = enabled;
    }
    Ok(0)
}
