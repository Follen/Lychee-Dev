// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/checkbutton.rs, GPL-3.0-only).
use super::*;
use crate::widget::AttributeValue;

pub(super) fn checkbutton_set_checked(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // Original Wrath FrameXML/ActionButton.lua:302-310 uses SetChecked(1/0).
    // Numeric flags are a bounded simulator contract, not generic Lua truthiness.
    let checked = match stack_val(state, 2) {
        Val::Bool(value) => value,
        Val::Num(value) => value != 0.0,
        _ => false,
    };
    let mut sim = borrow_state_mut(state)?;
    apply_checkbutton_checked(&mut sim, id, checked);
    Ok(0)
}

pub(super) fn apply_checkbutton_checked(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    checked: bool,
) {
    if checkbutton_already_checked(sim, id, checked) {
        return;
    }

    set_checkbutton_checked(sim, id, checked);
    sync_checkbutton_checked_textures(sim, id, checked);
}

pub(super) fn checkbutton_already_checked(
    sim: &crate::lua_api::SimState,
    id: u64,
    checked: bool,
) -> bool {
    checkbutton_checked(sim, id) == checked
}

pub(super) fn checkbutton_checked(sim: &crate::lua_api::SimState, id: u64) -> bool {
    sim.widgets
        .get(id)
        .and_then(|f| f.attributes.get("__checked"))
        .map(|v| matches!(v, AttributeValue::Boolean(true)))
        .unwrap_or(false)
}

pub(super) fn set_checkbutton_checked(sim: &mut crate::lua_api::SimState, id: u64, checked: bool) {
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.attributes
            .insert("__checked".to_string(), AttributeValue::Boolean(checked));
    }
}

pub(super) fn sync_checkbutton_checked_textures(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    checked: bool,
) {
    for key in ["CheckedTexture", "DisabledCheckedTexture"] {
        let visible = sim
            .widgets
            .get(id)
            .map(|frame| checkbutton_texture_visible(frame, key, checked))
            .unwrap_or(false);
        if let Some(tex_id) = sim
            .widgets
            .get(id)
            .and_then(|frame| frame.children_keys.get(key).copied())
        {
            sim.widgets.set_visible(tex_id, visible);
        }
    }
}

pub(super) fn checkbutton_texture_visible(
    frame: &crate::widget::Frame,
    key: &str,
    checked: bool,
) -> bool {
    let enabled = frame
        .attributes
        .get("__enabled")
        .and_then(|value| match value {
            AttributeValue::Boolean(flag) => Some(*flag),
            _ => None,
        })
        .unwrap_or(true);
    match key {
        "CheckedTexture" => enabled && checked,
        "DisabledCheckedTexture" => !enabled && checked,
        _ => false,
    }
}

pub(super) fn checkbutton_get_checked(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let v = sim
        .widgets
        .get(id)
        .and_then(|f| f.attributes.get("__checked"))
        .map(|v| matches!(v, AttributeValue::Boolean(true)))
        .unwrap_or(false);
    drop(sim);
    v.into_stack(state)
}
