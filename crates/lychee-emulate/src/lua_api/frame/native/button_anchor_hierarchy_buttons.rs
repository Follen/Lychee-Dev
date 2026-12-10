// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/buttons.rs, GPL-3.0-only).
use super::*;

pub(super) fn register_for_clicks(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let buttons = collect_click_registration_args(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "RegisterForClicks");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.registered_click_buttons = buttons;
    }
    Ok(0)
}

pub(super) fn collect_click_registration_args(
    state: &mut LuaState,
    start: i32,
) -> std::collections::HashSet<String> {
    let mut buttons = std::collections::HashSet::new();
    let mut index = start;
    loop {
        let value = stack_val(state, index);
        if value == Val::Nil {
            break;
        }
        if let Some(button) = val_to_string(state, value) {
            buttons.insert(button);
        }
        index += 1;
    }
    buttons
}

pub(super) fn is_down(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let is_down = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|frame| frame.button_state == 1 || sim.is_pressed(id))
            .unwrap_or(false)
    };
    state.push(Val::Bool(is_down));
    Ok(1)
}

pub(super) fn is_over(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let is_over = borrow_state(state)?.is_hovered(id);
    state.push(Val::Bool(is_over));
    Ok(1)
}

pub(super) fn is_down_over(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let is_down = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|frame| frame.button_state == 1 || sim.is_pressed(id))
            .unwrap_or(false)
    };
    let is_over = borrow_state(state)?.is_hovered(id);
    state.push(Val::Bool(is_down && is_over));
    Ok(1)
}

pub(super) fn set_item_button_scale(state: &mut LuaState) -> LuaResult<u32> {
    let self_table = stack_val(state, 1);
    if let Some(self_id) = extract_frame_id(state, self_table) {
        let fields = get_or_create_frame_fields(state, self_id);
        let override_fn = table_get(state, fields, "SetItemButtonScale");
        if matches!(override_fn, Val::Function(_)) {
            let arg_count = state.top.saturating_sub(state.base) as i32;
            let args: Vec<Val> = (1..=arg_count)
                .map(|index| stack_val(state, index))
                .collect();
            let _ = call_function_state(state, override_fn, &args)?;
            return Ok(0);
        }
        table_set(state, fields, "itemButtonScale", stack_val(state, 2));
    }
    let scale = f64::from_stack(state, 2)?;
    let count = table_get(state, self_table, "Count");
    if let Some(count_id) = extract_frame_id(state, count) {
        let mut sim = borrow_state_mut(state)?;
        if let Some(frame) = sim.widgets.get_mut_visual(count_id) {
            frame.scale = scale as f32;
        }
    }
    Ok(0)
}

pub(super) fn calculate_action(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let result = {
        let sim = borrow_state(state)?;
        let frame = sim.widgets.get(id);
        let button_id = frame.map(|widget| widget.user_id).unwrap_or(0);
        if button_id > 0 {
            button_id
        } else {
            frame
                .and_then(|widget| widget.attributes.get("action"))
                .and_then(|value| match value {
                    crate::widget::AttributeValue::Number(number) => Some(*number as i32),
                    _ => None,
                })
                .unwrap_or(1)
        }
    };
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn get_or_create_button_font_store(state: &mut LuaState) -> Val {
    registry_table_or_create(state, "__button_font_objects")
}

pub(super) fn get_normal_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:normal"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn get_highlight_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:highlight"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn get_disabled_font_object(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let store = get_or_create_button_font_store(state);
    let font_object = table_get(state, store, &format!("{id}:disabled"));
    state.push(font_object);
    Ok(1)
}

pub(super) fn set_pushed_text_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = f64::from_stack(state, 2)? as f32;
    let y = f64::from_stack(state, 3)? as f32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.pushed_text_offset = (x, y);
    }
    Ok(0)
}

pub(super) fn get_pushed_text_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (x, y) = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| f.pushed_text_offset)
            .unwrap_or((0.0, 0.0))
    };
    (x as f64, y as f64).into_stack(state)
}

fn resolve_font_object_arg(state: &mut LuaState, index: i32) -> Val {
    let raw = stack_val(state, index);
    if let Val::Str(_) = raw
        && let Ok(name) = String::from_stack(state, index) {
            let resolved = table_get(state, Val::Table(state.global), &name);
            if matches!(resolved, Val::Table(_)) {
                return resolved;
            }
        }
    raw
}
pub(super) fn set_normal_font_object(state: &mut LuaState) -> LuaResult<u32> {
    set_button_font_object(state, "normal")
}

pub(super) fn set_disabled_font_object(state: &mut LuaState) -> LuaResult<u32> {
    set_button_font_object(state, "disabled")
}

pub(super) fn set_highlight_font_object(state: &mut LuaState) -> LuaResult<u32> {
    set_button_font_object(state, "highlight")
}

fn set_button_font_object(state: &mut LuaState, slot: &str) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let font_object = resolve_font_object_arg(state, 2);
    let store = get_or_create_button_font_store(state);
    table_set(state, store, &format!("{id}:{slot}"), font_object);

    Ok(0)
}
