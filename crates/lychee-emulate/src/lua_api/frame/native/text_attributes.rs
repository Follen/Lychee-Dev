use super::*;
use crate::c_api::roleset::{push_names, split_roleset_list, update_frame_rolesets};
use crate::widget::AttributeValue;
use crate::widget::WidgetType;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::table::Table;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/attributes.rs, GPL-3.0-only).

pub(super) fn can_change_protected_state(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let allowed = can_change_protected_state_for(state, id);
    state.push(Val::Bool(allowed));
    Ok(1)
}

pub(super) fn set_flattens_render_layers(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let flatten = matches!(stack_val(state, 2), Val::Bool(b) if b);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id)
        && frame.flattens_render_layers != flatten
    {
        frame.flattens_render_layers = flatten;
        sim.widgets.mark_visual_dirty(id);
        sim.widgets.mark_all_visual_dirty();
    }
    Ok(0)
}

frame_set!(
    set_motion_scripts_while_disabled,
    |state| matches!(stack_val(state, 2), Val::Bool(b) if b),
    |f, value| f.motion_scripts_while_disabled = value,
    get_mut
);

frame_get!(get_motion_scripts_while_disabled, |f| f
    .motion_scripts_while_disabled);

pub(super) fn set_clips_children(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let clips = matches!(stack_val(state, 2), Val::Bool(b) if b);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id)
        && frame.clips_children != clips
    {
        frame.clips_children = clips;
        sim.widgets.mark_visual_dirty(id);
        sim.widgets.mark_all_visual_dirty();
    }
    Ok(0)
}

frame_get!(does_clip_children, |f| f.clips_children);

pub(super) fn get_hit_rect_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (l, r, t, b) = sim
        .widgets
        .get(id)
        .map(|f| f.hit_rect_insets)
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    drop(sim);
    state.push(Val::Num(l as f64));
    state.push(Val::Num(r as f64));
    state.push(Val::Num(t as f64));
    state.push(Val::Num(b as f64));
    Ok(4)
}

pub(super) fn set_hit_rect_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetHitRectInsets");
        return Ok(0);
    }
    let l = Option::<f32>::from_stack(state, 2)?.unwrap_or(0.0);
    let r = Option::<f32>::from_stack(state, 3)?.unwrap_or(0.0);
    let t = Option::<f32>::from_stack(state, 4)?.unwrap_or(0.0);
    let b = Option::<f32>::from_stack(state, 5)?.unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.hit_rect_insets = (l, r, t, b);
    }
    Ok(0)
}

pub(super) fn set_pass_through_buttons(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let nargs = (state.top as i32 - state.base as i32) as usize;
    let buttons = (2..=nargs)
        .filter_map(|index| val_to_string(state, stack_val(state, index as i32)))
        .map(|button| button.to_ascii_lowercase())
        .collect();
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetPassThroughButtons");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut(id) {
        frame.pass_through_buttons = buttons;
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/callbacks.rs, GPL-3.0-only).
pub(super) const FRAME_CALLBACKS_KEY: &str = "__callbacks";

pub(super) fn callback_event_table(
    state: &mut LuaState,
    frame_id: u64,
    event: &str,
    create: bool,
) -> LuaResult<Option<GcRef<Table>>> {
    let frame = frame_ref(state, frame_id)?;
    let Val::Table(frame_ref) = frame else {
        return Ok(None);
    };
    let callbacks = get_or_create_callbacks_table(state, frame_ref, create)?;
    let Some(callbacks) = callbacks else {
        return Ok(None);
    };
    Ok(get_or_create_event_table(state, callbacks, event, create))
}

pub(super) fn get_or_create_callbacks_table(
    state: &mut LuaState,
    frame_ref: GcRef<Table>,
    create: bool,
) -> LuaResult<Option<GcRef<Table>>> {
    let callbacks_key = state
        .gc
        .intern_string_static(FRAME_CALLBACKS_KEY.as_bytes());
    match state
        .gc
        .tables
        .get(frame_ref)
        .map(|t| t.get_str(callbacks_key, &state.gc.string_arena))
        .unwrap_or(Val::Nil)
    {
        Val::Table(t) => Ok(Some(t)),
        _ if create => {
            let table_ref = state.gc.alloc_table(Table::new());
            if let Some(ft) = state.gc.tables.get_mut(frame_ref) {
                let _ = ft.raw_set(
                    Val::Str(callbacks_key),
                    Val::Table(table_ref),
                    &state.gc.string_arena,
                );
            }
            state.gc.barrier_back(frame_ref);
            Ok(Some(table_ref))
        }
        _ => Ok(None),
    }
}

pub(super) fn get_or_create_event_table(
    state: &mut LuaState,
    callbacks: GcRef<Table>,
    event: &str,
    create: bool,
) -> Option<GcRef<Table>> {
    let event_key = state.gc.intern_string(event.as_bytes());
    match state
        .gc
        .tables
        .get(callbacks)
        .map(|t| t.get_str(event_key, &state.gc.string_arena))
        .unwrap_or(Val::Nil)
    {
        Val::Table(t) => Some(t),
        _ if create => {
            let table_ref = state.gc.alloc_table(Table::new());
            if let Some(ct) = state.gc.tables.get_mut(callbacks) {
                let _ = ct.raw_set(
                    Val::Str(event_key),
                    Val::Table(table_ref),
                    &state.gc.string_arena,
                );
            }
            state.gc.barrier_back(callbacks);
            Some(table_ref)
        }
        _ => None,
    }
}

pub(super) fn callback_entries(state: &LuaState, event_table: GcRef<Table>) -> Vec<Val> {
    state
        .gc
        .tables
        .get(event_table)
        .map(|table| table.array_slice().to_vec())
        .unwrap_or_default()
}

pub(super) fn callback_entry_fields(state: &mut LuaState, entry: Val) -> Option<(Val, Val)> {
    let Val::Table(entry_ref) = entry else {
        return None;
    };
    let owner_key = state.gc.intern_string_static(b"owner");
    let func_key = state.gc.intern_string_static(b"func");
    let table = state.gc.tables.get(entry_ref)?;
    Some((
        table.get_str(owner_key, &state.gc.string_arena),
        table.get_str(func_key, &state.gc.string_arena),
    ))
}

pub(super) fn rewrite_callback_entries(
    state: &mut LuaState,
    event_table: GcRef<Table>,
    entries: &[Val],
) {
    let old_len = state
        .gc
        .tables
        .get(event_table)
        .map(|t| t.array_slice().len())
        .unwrap_or(0);
    let new_len = entries.len();
    let clear_to = old_len.max(new_len);
    if let Some(table) = state.gc.tables.get_mut(event_table) {
        for (index, entry) in entries.iter().copied().enumerate() {
            let _ = table.raw_set(Val::Num((index + 1) as f64), entry, &state.gc.string_arena);
        }
        for index in new_len..clear_to {
            let _ = table.raw_set(
                Val::Num((index + 1) as f64),
                Val::Nil,
                &state.gc.string_arena,
            );
        }
    }
    state.gc.barrier_back(event_table);
}

pub(super) fn register_callback(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let event = val_to_string(state, stack_val(state, 2)).ok_or_else(|| {
        runtime_error("CallbackRegistryMixin:RegisterCallback 'event' requires string type.")
    })?;
    let func = stack_val(state, 3);
    if !matches!(func, Val::Function(_)) {
        return Err(runtime_error(
            "CallbackRegistryMixin:RegisterCallback 'func' requires function type.",
        ));
    }
    let owner = match stack_val(state, 4) {
        Val::Nil => func,
        owner => owner,
    };
    if let Some(event_table) = callback_event_table(state, frame_id, &event, true)? {
        let entries = dedup_entries_by_owner(state, event_table, owner);
        let entry_ref = build_callback_entry(state, owner, func, None);
        let mut new_entries = entries;
        new_entries.push(Val::Table(entry_ref));
        rewrite_callback_entries(state, event_table, &new_entries);
    }
    state.push(owner);
    Ok(1)
}

pub(super) fn dedup_entries_by_owner(
    state: &mut LuaState,
    event_table: GcRef<Table>,
    owner: Val,
) -> Vec<Val> {
    callback_entries(state, event_table)
        .into_iter()
        .filter(|entry| {
            callback_entry_fields(state, *entry)
                .map(|(entry_owner, _)| entry_owner != owner)
                .unwrap_or(false)
        })
        .collect()
}

pub(super) fn build_callback_entry(
    state: &mut LuaState,
    owner: Val,
    func: Val,
    unit_filter: Option<&str>,
) -> GcRef<Table> {
    let entry_ref = state.gc.alloc_table(Table::new());
    let owner_key = state.gc.intern_string_static(b"owner");
    let func_key = state.gc.intern_string_static(b"func");
    let unit_key = state.gc.intern_string_static(b"unit");
    let unit_val =
        unit_filter.map(|unit_filter| Val::Str(state.gc.intern_string(unit_filter.as_bytes())));
    if let Some(entry_table) = state.gc.tables.get_mut(entry_ref) {
        let _ = entry_table.raw_set(Val::Str(owner_key), owner, &state.gc.string_arena);
        let _ = entry_table.raw_set(Val::Str(func_key), func, &state.gc.string_arena);
        if let Some(unit_val) = unit_val {
            let _ = entry_table.raw_set(Val::Str(unit_key), unit_val, &state.gc.string_arena);
        }
    }
    state.gc.barrier_back(entry_ref);
    entry_ref
}

pub(super) fn unregister_callback(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let event = val_to_string(state, stack_val(state, 2)).ok_or_else(|| {
        runtime_error("CallbackRegistryMixin:UnregisterCallback 'event' requires string type.")
    })?;
    let owner = stack_val(state, 3);
    if matches!(owner, Val::Nil) {
        return Err(runtime_error(
            "CallbackRegistryMixin:UnregisterCallback 'owner' is required.",
        ));
    }
    if let Some(event_table) = callback_event_table(state, frame_id, &event, false)? {
        let entries = dedup_entries_by_owner(state, event_table, owner);
        rewrite_callback_entries(state, event_table, &entries);
    }
    Ok(0)
}

pub(super) fn add_static_event_method(state: &mut LuaState) -> LuaResult<u32> {
    let owner = stack_val(state, 1);
    let registry = stack_val(state, 2);
    let event = stack_val(state, 3);
    let handler = stack_val(state, 4);

    let Val::Table(registry_table) = registry else {
        return Ok(0);
    };
    let register_callback = table_get(state, Val::Table(registry_table), "RegisterCallback");
    if !matches!(register_callback, Val::Function(_)) {
        return Ok(0);
    }

    let _ = call_function_state(state, register_callback, &[registry, event, handler, owner])?;
    Ok(0)
}

pub(super) fn setup_menu(_state: &mut LuaState) -> LuaResult<u32> {
    let state = _state;
    let frame = stack_val(state, 1);
    let Some(id) = extract_frame_id(state, frame) else {
        return Ok(0);
    };
    let fields = get_or_create_frame_fields(state, id);
    let override_fn = table_get(state, fields, "SetupMenu");
    if matches!(override_fn, Val::Function(_)) {
        let arg_count = state.top.saturating_sub(state.base) as i32;
        let args: Vec<Val> = (1..=arg_count)
            .map(|index| stack_val(state, index))
            .collect();
        let _ = call_function_state(state, override_fn, &args)?;
        return Ok(0);
    }
    let generator = stack_val(state, 2);
    table_set(state, fields, "menuGenerator", generator);
    Ok(0)
}

pub(super) fn frame_fields(state: &mut LuaState) -> LuaResult<(u64, Val)> {
    let frame_id = frame_id_from_stack(state, 1)?;
    Ok((frame_id, get_or_create_frame_fields(state, frame_id)))
}

pub(super) fn current_selections_or_empty_table(state: &mut LuaState, index: i32) -> Val {
    match stack_val(state, index) {
        Val::Nil => create_table(state),
        value => value,
    }
}

pub(super) fn set_callback_field(
    state: &mut LuaState,
    key: &str,
    value_index: i32,
) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    table_set(state, fields, key, stack_val(state, value_index));
    Ok(0)
}

pub(super) fn set_callback_field_or_delegate(
    state: &mut LuaState,
    method_name: &str,
    key: &str,
    value_index: i32,
) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    let override_fn = table_get(state, fields, method_name);
    if matches!(override_fn, Val::Function(_)) {
        let arg_count = state.top.saturating_sub(state.base) as i32;
        let args: Vec<Val> = (1..=arg_count)
            .map(|index| stack_val(state, index))
            .collect();
        let _ = call_function_state(state, override_fn, &args)?;
        return Ok(0);
    }
    table_set(state, fields, key, stack_val(state, value_index));
    Ok(0)
}

pub(super) fn enable_regenerate_on_response(state: &mut LuaState) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    table_set(state, fields, "shouldRegenerateOnResponse", Val::Bool(true));
    Ok(0)
}

pub(super) fn get_selection_text(state: &mut LuaState) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    let selection_func = table_get(state, fields, "selectionFunc");
    let default_text = table_get(state, fields, "defaultText");
    let result = if matches!(selection_func, Val::Function(_)) {
        let selections = create_table(state);
        let text = call_function_state(state, selection_func, &[selections])?;
        if matches!(text, Val::Nil) {
            default_text
        } else {
            text
        }
    } else {
        default_text
    };
    state.push(result);
    Ok(1)
}

pub(super) fn update_to_menu_selections(state: &mut LuaState) -> LuaResult<u32> {
    let (frame_id, fields) = frame_fields(state)?;
    let current_selections = current_selections_or_empty_table(state, 3);
    let selection_func = table_get(state, fields, "selectionFunc");
    let default_text = table_get(state, fields, "defaultText");
    let text = if matches!(selection_func, Val::Function(_)) {
        let text = call_function_state(state, selection_func, &[current_selections])?;
        if matches!(text, Val::Nil) {
            default_text
        } else {
            text
        }
    } else {
        default_text
    };
    if !matches!(text, Val::Nil) {
        let self_ref = frame_ref(state, frame_id)?;
        let set_text = table_get(state, self_ref, "SetText");
        if matches!(set_text, Val::Function(_)) {
            let _ = call_function_state(state, set_text, &[self_ref, text])?;
        }
    }
    Ok(0)
}

pub(super) fn notify_update(state: &mut LuaState) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    let callback = table_get(state, fields, "notifyUpdateCallback");
    if matches!(callback, Val::Function(_)) {
        let self_ref = stack_val(state, 1);
        let description = stack_val(state, 2);
        let _ = call_function_state(state, callback, &[self_ref, description])?;
    }
    Ok(0)
}

pub(super) fn set_on_click_handler(state: &mut LuaState) -> LuaResult<u32> {
    let (_, fields) = frame_fields(state)?;
    table_set(state, fields, "onClickHandler", stack_val(state, 2));
    table_set(state, fields, "onClickSoundKit", stack_val(state, 3));
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/helpers.rs, GPL-3.0-only).

pub(super) fn val_to_f32(val: Val, default: f32) -> f32 {
    match val {
        Val::Num(n) => n as f32,
        _ => default,
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/rolesets.rs, GPL-3.0-only).

frame_get!(is_roleset_filtered, |f| f.roleset_filtered);

const ROLELESS: &str = "roleless";
const SET_ROLESETS_USAGE: &str = "Usage: self:SetRolesets([rolesetsString])";
fn update_rolesets(
    state: &LuaState,
    id: u64,
    update: impl FnOnce(&mut Vec<String>),
) -> LuaResult<()> {
    update_frame_rolesets(&mut *borrow_state_mut(state)?, id, update);
    Ok(())
}

fn roleset_arg(state: &LuaState) -> Option<String> {
    val_to_string(state, stack_val(state, 2))
}

fn set_rolesets_arg(state: &LuaState) -> LuaResult<Option<String>> {
    match stack_val(state, 2) {
        Val::Nil => Ok(None),
        Val::Num(number) => Ok(Some(number.to_string())),
        value @ Val::Str(_) => Ok(val_to_string(state, value)),
        _ => Err(lychee_lua_vm::runtime_error(SET_ROLESETS_USAGE)),
    }
}

pub(super) fn add_roleset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "AddRoleset");
        return Ok(0);
    }
    if let Some(name) = roleset_arg(state) {
        update_rolesets(state, id, |rolesets| {
            if !rolesets.contains(&name) {
                rolesets.push(name);
            }
        })?;
    }
    Ok(0)
}

pub(super) fn set_rolesets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // VERIFIED (R88f.L.1, Forever 1.60.1.70707): omitted and nil arguments take the optional-empty path.
    let names = match set_rolesets_arg(state)? {
        Some(list) => split_roleset_list(&list),
        None => split_roleset_list(""),
    };
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetRolesets");
        return Ok(0);
    }
    update_rolesets(state, id, |rolesets| {
        *rolesets = names;
    })?;
    Ok(0)
}

pub(super) fn remove_roleset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "RemoveRoleset");
        return Ok(0);
    }
    if let Some(name) = roleset_arg(state) {
        update_rolesets(state, id, |rolesets| {
            rolesets.retain(|existing| *existing != name);
        })?;
    }
    Ok(0)
}

pub(super) fn get_roleset_names(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut names = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.rolesets.clone())
        .unwrap_or_default();
    if names.is_empty() {
        names.push(ROLELESS.to_string());
    }
    push_names(state, &names);
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/text.rs, GPL-3.0-only).

pub(super) fn frame_text_scale_value(state: &LuaState, id: u64) -> f64 {
    borrow_state(state)
        .expect("sim state should exist")
        .widgets
        .get(id)
        .map(|frame| frame.text_scale.max(0.0))
        .unwrap_or(1.0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/text/formatting.rs, GPL-3.0-only).

pub(super) fn set_font_height(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let height = match stack_val(state, 2) {
        Val::Num(n) => n as f32,
        _ => return Ok(0),
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.font_size = height;
    }
    Ok(0)
}

frame_get!(get_font_height, |f| f.font_size as f64);

pub(super) fn get_or_create_font_object_store(state: &mut LuaState) -> Val {
    registry_table_or_create(state, "__font_objects")
}

pub(super) fn set_font_objects_to_try(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    for index in 2..=8 {
        let font_object = stack_val(state, index);
        if !matches!(font_object, Val::Nil) {
            let store = get_or_create_font_object_store(state);
            table_set(state, store, &id.to_string(), font_object);
            break;
        }
    }
    Ok(0)
}

frame_visual_set!(
    apply_default_text,
    |state| val_to_string(state, stack_val(state, 2)).unwrap_or_default(),
    |f, value| store_default_text_attrs(f, &value, true)
);

pub(super) fn store_default_text_attrs(
    frame: &mut crate::widget::Frame,
    default_text: &str,
    mark_enabled: bool,
) {
    frame.attributes.insert(
        "__default_text".to_string(),
        AttributeValue::String(default_text.to_string()),
    );
    if mark_enabled {
        frame.attributes.insert(
            "__default_text_enabled".to_string(),
            AttributeValue::Boolean(true),
        );
    }
    if frame.text.as_deref().unwrap_or_default().is_empty() {
        frame.text = Some(default_text.to_string());
        frame
            .attributes
            .insert("__defaulted".to_string(), AttributeValue::Boolean(true));
    }
}

pub(super) fn try_apply_default_text(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let default_text = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .and_then(|frame| match frame.attributes.get("__default_text") {
                Some(crate::widget::AttributeValue::String(text)) => Some(text.clone()),
                _ => None,
            })
    };
    let Some(default_text) = default_text else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id)
        && frame.text.as_deref().unwrap_or_default().is_empty()
    {
        frame.text = Some(default_text.clone());
        frame.attributes.insert(
            "__defaulted".to_string(),
            crate::widget::AttributeValue::Boolean(true),
        );
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/text/style.rs, GPL-3.0-only).

pub(super) fn set_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_type = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let enabled = matches!(stack_val(state, 3), Val::Bool(true));
    let fields = get_or_create_frame_fields(state, id);
    let key = format!("__indented_word_wrap_{text_type}");
    table_set(state, fields, &key, Val::Bool(enabled));
    Ok(0)
}

pub(super) fn get_indented_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_type = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let fields = get_or_create_frame_fields(state, id);
    let key = format!("__indented_word_wrap_{text_type}");
    let enabled = table_get(state, fields, &key) == Val::Bool(true);
    state.push(Val::Bool(enabled));
    Ok(1)
}

frame_visual_set!(
    set_fixed_color,
    |state| matches!(stack_val(state, 2), Val::Bool(true)),
    |f, value| f.text_color_fixed = value
);

frame_visual_set!(
    set_desaturate_embedded_textures,
    |state| <bool as crate::bridge::FromStack>::from_stack(state, 2)?,
    |f, value| f.desaturate_embedded_textures = value
);

pub(super) fn set_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let r = val_to_f32(stack_val(state, 2), 0.0);
    let g = val_to_f32(stack_val(state, 3), 0.0);
    let b = val_to_f32(stack_val(state, 4), 0.0);
    let a = val_to_f32(stack_val(state, 5), 1.0);
    let new_color = crate::widget::Color::new(r, g, b, a);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_color = new_color;
    }
    Ok(0)
}

pub(super) fn get_shadow_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (r, g, b, a) = sim
        .widgets
        .get(id)
        .map(|f| {
            (
                f.shadow_color.r,
                f.shadow_color.g,
                f.shadow_color.b,
                f.shadow_color.a,
            )
        })
        .unwrap_or((0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32));
    drop(sim);
    state.push(Val::Num(r as f64));
    state.push(Val::Num(g as f64));
    state.push(Val::Num(b as f64));
    state.push(Val::Num(a as f64));
    Ok(4)
}

pub(super) fn set_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let x = val_to_f32(stack_val(state, 2), 0.0);
    let y = val_to_f32(stack_val(state, 3), 0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.shadow_offset = (x, y);
    }
    Ok(0)
}

pub(super) fn get_shadow_offset(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let (x, y) = sim
        .widgets
        .get(id)
        .map(|f| f.shadow_offset)
        .unwrap_or((0.0_f32, 0.0_f32));
    drop(sim);
    state.push(Val::Num(x as f64));
    state.push(Val::Num(y as f64));
    Ok(2)
}

frame_visual_set!(
    set_word_wrap,
    |state| matches!(stack_val(state, 2), Val::Bool(true)),
    |f, value| f.word_wrap = value
);

frame_get!(get_max_lines, |f| f.max_lines as f64);

pub(super) fn set_max_lines(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let max_lines = match stack_val(state, 2) {
        Val::Num(value) if value >= 0.0 => value as u32,
        _ => 0,
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.max_lines = max_lines;
    }
    Ok(0)
}

frame_get!(get_word_wrap, |f| f.word_wrap);

pub(super) fn set_scale_animation_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    // Simulator validation policy; native coercion is unverified.
    let mode = match stack_val(state, 2) {
        Val::Num(value) if value == 0.0 || value == 1.0 => value as u8,
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "FontStringScaleAnimationMode (0 or 1) expected",
            ));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?;
    frame.font_string_scale_animation_mode = mode;
    Ok(0)
}

pub(super) fn get_scale_animation_mode(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mode = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?
            .font_string_scale_animation_mode
    };
    state.push(Val::Num(mode as f64));
    Ok(1)
}

pub(super) fn get_smooth_scaling(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .ok_or_else(|| lychee_lua_vm::runtime_error("FontString frame no longer exists"))?
        .font_string_smooth_scaling;
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn get_text_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    state.push(Val::Num(frame_text_scale_value(state, id)));
    Ok(1)
}

pub(super) fn set_text_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let text_scale = match stack_val(state, 2) {
        Val::Num(value) => value.max(0.0),
        _ => return Ok(0),
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.text_scale = text_scale;
    }
    Ok(0)
}

pub(super) fn can_word_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = readable_font_string(state)?;
    let word_wrap = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.word_wrap)
        .unwrap_or(true);
    state.push(Val::Bool(word_wrap));
    Ok(1)
}

frame_visual_set!(
    set_non_space_wrap,
    |state| matches!(stack_val(state, 2), Val::Bool(true)),
    |f, value| f.attributes.insert(
        "__non_space_wrap".into(),
        crate::widget::AttributeValue::Boolean(value)
    )
);

pub(super) fn can_non_space_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let id = readable_font_string(state)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.attributes.get("__non_space_wrap"))
        .is_some_and(|value| matches!(value, crate::widget::AttributeValue::Boolean(true)));
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn readable_font_string(state: &LuaState) -> LuaResult<u64> {
    let id = frame_id_from_stack(state, 1)?;
    if borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|f| f.forbidden)
    {
        return Err(lychee_lua_vm::runtime_error("forbidden font string"));
    }
    Ok(id)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/access_restrictions.rs, GPL-3.0-only).
pub(super) fn add_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let restrictions = u32::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| runtime_error("invalid frame"))?;
    frame.access_restrictions |= restrictions;
    Ok(0)
}
pub(super) fn stored_restrictions(state: &LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let sim = borrow_state(state)?;
    let frame = sim
        .widgets
        .get(id)
        .ok_or_else(|| runtime_error("invalid frame"))?;
    Ok(frame.access_restrictions)
}
pub(super) fn get_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let restrictions = stored_restrictions(state)?;
    state.push(Val::Num(f64::from(restrictions)));
    Ok(1)
}
pub(super) fn has_any_access_restrictions(state: &mut LuaState) -> LuaResult<u32> {
    let restrictions = stored_restrictions(state)?;
    let has_any = if matches!(stack_val(state, 2), Val::Nil) {
        restrictions != 0
    } else {
        let filter = u32::from_stack(state, 2)?;
        restrictions & filter != 0
    };
    state.push(Val::Bool(has_any));
    Ok(1)
}
pub(super) fn has_any_forbidden_aspects(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let filter = Option::<u32>::from_stack(state, 2)?.map_or(u64::MAX, u64::from);
    let any = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.forbidden_aspects & filter != 0);
    any.into_stack(state)
}
pub(super) fn has_access_constraints(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let constrained = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.forbidden || frame.access_restrictions != 0);
    constrained.into_stack(state)
}
pub(super) fn can_be_accessed_in_context(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::id(state, stack_val(state, 1))?;
    let accessible = super::super::super::methods::frame_accessible(state, id)?;
    accessible.into_stack(state)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/attribute_stubs.rs, GPL-3.0-only).

pub(super) fn can_change_attribute(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let allowed = can_change_protected_state_for(state, id);
    state.push(Val::Bool(allowed));
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/secret.rs, GPL-3.0-only).

pub(super) fn has_secret_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?.widgets.get(id).is_some_and(|frame| {
        frame.prevent_secret_values
            || frame.explicit_secret_aspects != 0
            || frame.secret_text
            || frame.secret_shown
            || frame.secret_texture
            || frame.secret_vertex_color
    });
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn is_anchoring_restricted(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = { frame_is_anchoring_restricted(&borrow_state(state)?.widgets, id) };
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn is_preventing_secret_values(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = {
        borrow_state(state)?
            .widgets
            .get(id)
            .map(|f| f.prevent_secret_values)
            .unwrap_or(false)
    };
    state.push(Val::Bool(val));
    Ok(1)
}

frame_set!(
    set_prevent_secret_values,
    |state| bool::from_stack(state, 2)?,
    |f, value| f.prevent_secret_values = value,
    get_mut
);

pub(super) fn frame_is_anchoring_restricted(
    widgets: &crate::widget::WidgetRegistry,
    id: u64,
) -> bool {
    widgets
        .get(id)
        .map(|f| f.forbidden || f.is_protected)
        .unwrap_or(false)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/events.rs, GPL-3.0-only).
pub(super) fn has_script(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(s, 1)?;
    let handler = String::from_stack(s, 2)?;
    let h = borrow_state(s)?;
    let widget = h
        .widgets
        .get(id)
        .ok_or_else(|| runtime_error("unknown widget"))?;
    let kind = widget.widget_type;
    let obj = widget.object_type_name.as_deref();
    let family = h.profile.source_family;
    if kind == WidgetType::EditBox
        && handler == "OnArrowPressed"
        && family == crate::SourceFamily::WrathTitan
    {
        drop(h);
        return Val::Nil.into_stack(s);
    }
    let supported = if obj.is_some_and(is_animation_group_object_type) {
        is_animation_group_script_handler(&handler)
    } else if obj.is_some_and(is_animation_object_type) {
        is_animation_script_handler(&handler)
    } else {
        (family == crate::SourceFamily::Mists
            && obj == Some("MovieFrame")
            && handler == "OnMovieFinished")
            || is_widget_agnostic_script_handler(&handler)
            || is_widget_specific_script_handler(kind, obj, &handler, family)
    };
    drop(h);
    supported.into_stack(s)
}
fn is_animation_group_object_type(object_type_name: &str) -> bool {
    object_type_name == "AnimationGroup"
}

fn is_animation_object_type(object_type_name: &str) -> bool {
    matches!(
        object_type_name,
        "Alpha"
            | "Rotation"
            | "TextureCoordTranslation"
            | "Translation"
            | "Scale"
            | "LineTranslation"
            | "LineScale"
            | "Path"
            | "FlipBook"
            | "VertexColor"
            | "RadialProgress"
            | "Animation"
    )
}

/// Handlers supported on every Animation subtype (Alpha, Translation, ...).
/// Matches real-client ground truth captured by `docs/addons/AnimScriptProbe`.
fn is_animation_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnLoad" | "OnUpdate" | "OnPlay" | "OnPause" | "OnStop" | "OnFinished"
    )
}

/// AnimationGroup supports the Animation handler set plus OnLoop.
fn is_animation_group_script_handler(handler_name: &str) -> bool {
    is_animation_script_handler(handler_name) || handler_name == "OnLoop"
}

fn is_widget_agnostic_script_handler(handler_name: &str) -> bool {
    is_common_script_handler(handler_name)
        || is_keyboard_script_handler(handler_name)
        || is_hyperlink_script_handler(handler_name)
}

fn is_widget_specific_script_handler(
    widget_type: WidgetType,
    object_type_name: Option<&str>,
    handler_name: &str,
    family: crate::SourceFamily,
) -> bool {
    match handler_name {
        "OnGamePadButtonDown" | "OnGamePadButtonUp" => {
            supports_gamepad_button_script(widget_type, family)
        }
        "OnClick" | "PreClick" | "PostClick" => {
            matches!(widget_type, WidgetType::Button | WidgetType::CheckButton)
        }
        "OnDoubleClick" => true,
        "OnEnable" | "OnDisable" => supports_enable_disable_script(widget_type),
        "OnArrowPressed" => {
            widget_type == WidgetType::EditBox && family != crate::SourceFamily::WrathTitan
        }
        "OnTextChanged"
        | "OnTextSet"
        | "OnEditFocusGained"
        | "OnEditFocusLost"
        | "OnInputLanguageChanged"
        | "OnCursorChanged" => widget_type == WidgetType::EditBox,
        "OnCooldownDone" => matches!(widget_type, WidgetType::Cooldown),
        "OnValueChanged" => matches!(widget_type, WidgetType::Slider | WidgetType::StatusBar),
        "OnMinMaxChanged" => widget_type == WidgetType::Slider,
        "OnVerticalScroll" | "OnHorizontalScroll" | "OnScrollRangeChanged" => {
            matches!(widget_type, WidgetType::ScrollFrame | WidgetType::EditBox)
        }
        "OnColorSelect" => matches!(widget_type, WidgetType::ColorSelect),
        "OnTooltipCleared"
        | "OnTooltipAddMoney"
        | "OnTooltipSetDefaultAnchor"
        | "OnTooltipSetFrameStack"
        | "OnTooltipSetQuest"
        | "OnTooltipSetSpell"
        | "OnTooltipSetItem"
        | "OnTooltipSetUnit"
        | "OnTooltipSetFramestack" => widget_type == WidgetType::GameTooltip,
        "OnModelLoaded" | "OnModelCleared" | "OnDressModel" => {
            supports_model_script_handler(widget_type, object_type_name)
        }
        _ => false,
    }
}

fn supports_gamepad_button_script(kind: WidgetType, family: crate::SourceFamily) -> bool {
    family != crate::SourceFamily::WrathTitan
        && matches!(kind, WidgetType::Frame | WidgetType::Button)
}

fn supports_model_script_handler(widget_type: WidgetType, object_type_name: Option<&str>) -> bool {
    matches!(
        widget_type,
        WidgetType::Model | WidgetType::ModelScene | WidgetType::PlayerModel
    ) || object_type_name == Some("ModelSceneActor")
}

fn supports_enable_disable_script(widget_type: WidgetType) -> bool {
    matches!(
        widget_type,
        WidgetType::Frame
            | WidgetType::Button
            | WidgetType::CheckButton
            | WidgetType::EditBox
            | WidgetType::Slider
            | WidgetType::ScrollFrame
    )
}

fn is_common_script_handler(handler_name: &str) -> bool {
    // NOTE: the animation handlers (OnPlay/OnPause/OnStop/OnFinished/OnLoop) are
    // intentionally NOT here. They are gated per animation type in
    // `script_supported_for_widget`; the live client rejects them on
    // non-animation widgets such as Frame.
    matches!(
        handler_name,
        "OnLoad"
            | "OnEvent"
            | "OnUpdate"
            | "OnShow"
            | "OnHide"
            | "OnEnter"
            | "OnLeave"
            | "OnMouseDown"
            | "OnMouseUp"
            | "OnMouseWheel"
            | "OnDragStart"
            | "OnDragStop"
            | "OnReceiveDrag"
            | "OnSizeChanged"
            | "OnAttributeChanged"
    )
}

fn is_keyboard_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnEnterPressed"
            | "OnEscapePressed"
            | "OnTabPressed"
            | "OnSpacePressed"
            | "OnChar"
            | "OnKeyDown"
            | "OnKeyUp"
            | "OnGamePadStick"
            | "OnGamepadStick"
    )
}

fn is_hyperlink_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnHyperlinkClick" | "OnHyperlinkEnter" | "OnHyperlinkLeave"
    )
}
