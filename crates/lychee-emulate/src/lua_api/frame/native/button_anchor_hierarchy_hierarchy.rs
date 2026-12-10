// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/hierarchy.rs, GPL-3.0-only).
use super::*;
use crate::widget::WidgetRegistry;

pub(super) fn get_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let key = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|child| {
            child.parent_key.clone().or_else(|| {
                child
                    .parent_id
                    .and_then(|parent_id| find_parent_key_for_child(&sim.widgets, parent_id, id))
            })
        })
    };
    match key {
        Some(k) => {
            let val = create_string(state, &k);
            state.push(val);
            Ok(1)
        }
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
    }
}

pub(super) fn find_parent_key_for_child(
    widgets: &WidgetRegistry,
    parent_id: u64,
    child_id: u64,
) -> Option<String> {
    widgets.get(parent_id).and_then(|parent| {
        parent
            .children_keys
            .iter()
            .find_map(|(key, mapped_id)| (*mapped_id == child_id).then(|| key.clone()))
    })
}

pub(super) fn add_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let Some(mask_id) = extract_frame_id(state, stack_val(state, 2)) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let is_mask = sim.widgets.get(mask_id).map(|f| f.is_mask).unwrap_or(false);
    if !is_mask {
        return Ok(0);
    }
    if let Some(texture) = sim.widgets.get_mut_visual(texture_id) {
        add_mask_texture_id(texture, mask_id);
    }
    Ok(0)
}

pub(super) fn add_mask_texture_id(texture: &mut crate::widget::Frame, mask_id: u64) {
    if texture.mask_textures.contains(&mask_id) {
        return;
    }
    texture.mask_textures.push(mask_id);
}

pub(super) fn remove_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let Some(mask_id) = extract_frame_id(state, stack_val(state, 2)) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(texture) = sim.widgets.get_mut_visual(texture_id) {
        texture.mask_textures.retain(|id| *id != mask_id);
    }
    Ok(0)
}

pub(super) fn get_num_mask_textures(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let count = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(texture_id)
            .map(|f| f.mask_textures.len())
            .unwrap_or(0)
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

pub(super) fn get_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    let texture_id = frame_id_from_stack(state, 1)?;
    let index = i64::from_stack(state, 2).unwrap_or(1);
    let mask_id = {
        let sim = borrow_state(state)?;
        if index <= 0 {
            None
        } else {
            sim.widgets
                .get(texture_id)
                .and_then(|f| f.mask_textures.get((index - 1) as usize).copied())
        }
    };
    if let Some(mask_id) = mask_id {
        let mask_ref = frame_ref(state, mask_id)?;
        state.push(mask_ref);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

pub(super) fn set_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let key = String::from_stack(state, 2)?;
    let clear_existing = bool::from_stack(state, 3)?;
    let parent_id = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|f| f.parent_id)
    };
    let Some(pid) = parent_id else {
        return Ok(0);
    };

    let aliases_to_clear = update_parent_key_state(state, pid, id, &key, clear_existing)?;

    for alias in aliases_to_clear {
        clear_child_from_rilua_parent_key(state, pid, &alias, id)?;
    }
    crate::lua_api::methods::sync_child_to_rilua(state, pid, &key, id)?;
    Ok(0)
}

pub(super) fn clear_parent_key(state: &mut LuaState) -> LuaResult<u32> {
    let child_id = frame_id_from_stack(state, 1)?;
    let parent_id = borrow_state(state)?
        .widgets
        .get(child_id)
        .and_then(|child| child.parent_id);
    let Some(parent_id) = parent_id else {
        return Ok(0);
    };
    let keys = parent_keys_for_child(&borrow_state(state)?.widgets, parent_id, child_id);
    {
        let mut sim = borrow_state_mut(state)?;
        if let Some(parent) = sim.widgets.get_mut_visual(parent_id) {
            parent.children_keys.retain(|_, id| *id != child_id);
        }
        if let Some(child) = sim.widgets.get_mut(child_id) {
            child.parent_key = None;
        }
    }
    for key in keys {
        clear_child_from_rilua_parent_key(state, parent_id, &key, child_id)?;
    }
    Ok(0)
}

fn update_parent_key_state(
    state: &mut LuaState,
    parent_id: u64,
    child_id: u64,
    key: &str,
    clear_existing: bool,
) -> LuaResult<Vec<String>> {
    let mut sim = borrow_state_mut(state)?;
    let existing_key = existing_parent_key_for_child(&sim.widgets, parent_id, child_id);
    let aliases_to_clear = if clear_existing {
        parent_keys_for_child(&sim.widgets, parent_id, child_id)
    } else {
        Vec::new()
    };

    if let Some(parent) = sim.widgets.get_mut_visual(parent_id) {
        if clear_existing {
            parent
                .children_keys
                .retain(|_, mapped_id| *mapped_id != child_id);
        }
        parent.children_keys.insert(key.to_string(), child_id);
    }
    if let Some(child) = sim.widgets.get_mut(child_id) {
        child.parent_key = if clear_existing {
            Some(key.to_string())
        } else {
            existing_key.or_else(|| Some(key.to_string()))
        };
    }
    Ok(aliases_to_clear)
}

fn existing_parent_key_for_child(
    widgets: &WidgetRegistry,
    parent_id: u64,
    child_id: u64,
) -> Option<String> {
    widgets
        .get(child_id)
        .and_then(|child| child.parent_key.clone())
        .or_else(|| find_parent_key_for_child(widgets, parent_id, child_id))
}

fn parent_keys_for_child(widgets: &WidgetRegistry, parent_id: u64, child_id: u64) -> Vec<String> {
    widgets
        .get(parent_id)
        .map(|parent| {
            parent
                .children_keys
                .iter()
                .filter(|(_, mapped_id)| **mapped_id == child_id)
                .map(|(key, _)| key.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn clear_child_from_rilua_parent_key(
    state: &mut LuaState,
    parent: u64,
    key: &str,
    child: u64,
) -> LuaResult<()> {
    let parent = frame_ref(state, parent)?;
    let child = frame_ref(state, child)?;
    if table_get(state, parent, key) == child {
        table_set(state, parent, key, Val::Nil);
    }
    Ok(())
}
