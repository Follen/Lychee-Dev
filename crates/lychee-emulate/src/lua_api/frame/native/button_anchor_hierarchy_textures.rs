// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/textures.rs, GPL-3.0-only).
use super::*;

pub(super) fn push_button_texture_child(
    state: &mut LuaState,
    id: u64,
    parent_key: &str,
) -> LuaResult<u32> {
    let tex_id = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .and_then(|f| f.children_keys.get(parent_key).copied())
    };
    match tex_id {
        Some(tid) => {
            let val = frame_ref(state, tid)?;
            state.push(val);
            Ok(1)
        }
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
    }
}

pub(super) fn get_normal_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "NormalTexture")
}

pub(super) fn get_highlight_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "HighlightTexture")
}

pub(super) fn get_pushed_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "PushedTexture")
}

pub(super) fn get_disabled_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "DisabledTexture")
}

pub(super) fn get_checked_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "CheckedTexture")
}

pub(super) fn get_disabled_checked_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    push_button_texture_child(state, id, "DisabledCheckedTexture")
}

pub(super) fn clear_button_field(button: &mut crate::widget::Frame, parent_key: &str) {
    match parent_key {
        "NormalTexture" => {
            button.normal_texture = None;
            button.normal_tex_coords = None;
        }
        "HighlightTexture" => {
            button.highlight_texture = None;
            button.highlight_tex_coords = None;
        }
        "PushedTexture" => {
            button.pushed_texture = None;
            button.pushed_tex_coords = None;
        }
        "DisabledTexture" => {
            button.disabled_texture = None;
            button.disabled_tex_coords = None;
        }
        _ => {}
    }
}

pub(super) fn clear_child_texture(child: &mut crate::widget::Frame) {
    child.texture = None;
    child.texture_file_data_id = None;
    child.tex_coords = None;
    child.tex_coords_quad = None;
    child.atlas_tex_coords = None;
    child.atlas = None;
    child.three_slice_h = None;
}

pub(super) fn clear_button_texture_impl(
    state: &mut LuaState,
    button_id: u64,
    parent_key: &str,
) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    if let Some(button) = sim.widgets.get_mut_visual(button_id) {
        clear_button_field(button, parent_key);
    }
    let child_id = sim
        .widgets
        .get(button_id)
        .and_then(|b| b.children_keys.get(parent_key).copied());
    if let Some(cid) = child_id
        && let Some(child) = sim.widgets.get_mut_visual(cid)
    {
        clear_child_texture(child);
    }
    sim.widgets.mark_rect_dirty(button_id);
    Ok(())
}

pub(super) fn clear_normal_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    clear_button_texture_impl(state, id, "NormalTexture")?;
    Ok(0)
}

pub(super) fn clear_highlight_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    clear_button_texture_impl(state, id, "HighlightTexture")?;
    Ok(0)
}

pub(super) fn clear_pushed_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    clear_button_texture_impl(state, id, "PushedTexture")?;
    Ok(0)
}

pub(super) fn clear_disabled_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    clear_button_texture_impl(state, id, "DisabledTexture")?;
    Ok(0)
}

pub(super) fn set_left_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::button_anchor_hierarchy_shared::opt_string(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.left_texture = path;
    }
    Ok(0)
}

pub(super) fn set_middle_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::button_anchor_hierarchy_shared::opt_string(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.middle_texture = path;
    }
    Ok(0)
}

pub(super) fn set_right_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let path = super::button_anchor_hierarchy_shared::opt_string(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.right_texture = path;
    }
    Ok(0)
}
