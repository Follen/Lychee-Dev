// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/group_timer.rs, GPL-3.0-only).
use super::*;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::table::Table;

pub(super) fn get_or_create_group(state: &mut LuaState) -> LuaResult<u32> {
    let self_table = stack_val(state, 1);
    let group_text = String::from_stack(state, 2)?;
    let order = read_order(state);
    let groups = get_or_create_groups_table(state, self_table);
    let result = find_or_insert_group(state, groups, &group_text, order);
    state.push(result);
    Ok(1)
}

pub(super) fn read_order(state: &mut LuaState) -> f64 {
    match stack_val(state, 3) {
        Val::Num(v) => v,
        _ => 10.0,
    }
}

pub(super) fn get_or_create_groups_table(state: &mut LuaState, self_table: Val) -> Val {
    match table_get(state, self_table, "groups") {
        t @ Val::Table(_) => t,
        _ => {
            let t = create_table(state);
            table_set(state, self_table, "groups", t);
            t
        }
    }
}

pub(super) fn find_or_insert_group(
    state: &mut LuaState,
    groups: Val,
    group_text: &str,
    order: f64,
) -> Val {
    let Val::Table(groups_ref) = groups else {
        return Val::Nil;
    };
    let existing = state
        .gc
        .tables
        .get(groups_ref)
        .map(|t| t.array_slice().to_vec())
        .unwrap_or_default();

    if let Some(found) = find_existing_group(state, &existing, group_text) {
        return found;
    }
    insert_new_group(state, groups_ref, &existing, group_text, order)
}

pub(super) fn find_existing_group(
    state: &mut LuaState,
    existing: &[Val],
    group_text: &str,
) -> Option<Val> {
    for &entry in existing {
        let name = table_get(state, entry, "groupText");
        if val_to_string(state, name).as_deref() == Some(group_text) {
            return Some(entry);
        }
    }
    None
}

pub(super) fn insert_new_group(
    state: &mut LuaState,
    groups_ref: GcRef<Table>,
    existing: &[Val],
    group_text: &str,
    order: f64,
) -> Val {
    let group = create_table(state);
    let name_val = create_string(state, group_text);
    let categories = create_table(state);
    table_set(state, group, "groupText", name_val);
    table_set(state, group, "order", Val::Num(order));
    table_set(state, group, "categories", categories);
    if let Some(table) = state.gc.tables.get_mut(groups_ref) {
        let _ = table.raw_set(
            Val::Num((existing.len() + 1) as f64),
            group,
            &state.gc.string_arena,
        );
    }
    state.gc.barrier_back(groups_ref);
    group
}

pub(super) fn force_update_timers(state: &mut LuaState) -> LuaResult<u32> {
    let self_table = stack_val(state, 1);
    let active_timers = table_get(state, self_table, "activeTimers");
    let Val::Table(active_timers_ref) = active_timers else {
        return Ok(0);
    };
    let timers = state
        .gc
        .tables
        .get(active_timers_ref)
        .map(|t| t.hash_entries())
        .unwrap_or_default();
    for (_, timer) in timers {
        let update_fn = table_get_static(state, timer, "OnUpdate");
        if matches!(update_fn, Val::Function(_)) {
            let _ = call_function_state(state, update_fn, &[timer]);
        }
    }
    Ok(0)
}

pub(super) fn register_font_strings(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "RegisterFontStrings")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let font_strings = collect_varargs_table(state, 2);
    table_set(state, fields, "fontStrings", font_strings);
    table_set_static(state, fields, "__registeredFontStrings", font_strings);
    Ok(0)
}

pub(super) fn register_font_string(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "RegisterFontString")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let font_strings = ensure_registry_table(state, fields, "fontStrings");
    let font_string = stack_val(state, 2);
    set_table_entry(state, font_strings, font_string, Val::Bool(true));
    table_set_static(state, fields, "__registeredFontStrings", font_strings);
    Ok(0)
}

pub(super) fn register_background_texture(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "RegisterBackgroundTexture")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let background = stack_val(state, 2);
    let texture_kit = stack_val(state, 3);
    table_set(state, fields, "backgroundTexture", background);
    table_set(state, fields, "textureKit", texture_kit);
    Ok(0)
}

pub(super) fn register_frames(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "RegisterFrames")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let frames = collect_varargs_table(state, 2);
    table_set(state, fields, "frames", frames);
    Ok(0)
}

pub(super) fn set_owning_dialog(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "SetOwningDialog")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let dialog = stack_val(state, 2);
    table_set(state, fields, "owningDialog", dialog);
    table_set(state, fields, "OwningDialog", dialog);
    Ok(0)
}

pub(super) fn set_alert_container(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "SetAlertContainer")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    table_set(state, fields, "alertContainer", stack_val(state, 2));
    Ok(0)
}

pub(super) fn set_default_text(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "SetDefaultText")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    table_set(state, fields, "defaultText", stack_val(state, 2));
    Ok(0)
}

pub(super) fn update_height(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "UpdateHeight")? {
        return Ok(0);
    }
    Ok(0)
}

pub(super) fn set_selection_translator(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "SetSelectionTranslator")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    table_set(state, fields, "selectionTranslator", stack_val(state, 2));
    Ok(0)
}

pub(super) fn set_item_button_scale(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "SetItemButtonScale")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    table_set(state, fields, "itemButtonScale", stack_val(state, 2));
    Ok(0)
}

pub(super) fn update_item_context_matching(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "UpdateItemContextMatching")? {
        return Ok(0);
    }
    Ok(0)
}

pub(super) fn register_for_widget_set(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "RegisterForWidgetSet")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    let registration = create_table(state);
    table_set(state, registration, "widgetSetID", stack_val(state, 2));
    table_set(
        state,
        registration,
        "widgetLayoutFunction",
        stack_val(state, 3),
    );
    table_set(
        state,
        registration,
        "widgetInitFunction",
        stack_val(state, 4),
    );
    table_set(state, registration, "attachedUnitInfo", stack_val(state, 5));
    table_set(state, fields, "widgetSetRegistration", registration);
    Ok(0)
}

pub(super) fn unregister_for_widget_set(state: &mut LuaState) -> LuaResult<u32> {
    if call_fields_override_if_present(state, "UnregisterForWidgetSet")? {
        return Ok(0);
    }
    let fields = frame_fields_from_self(state)?;
    table_set(state, fields, "widgetSetRegistration", Val::Nil);
    Ok(0)
}

pub(super) fn frame_fields_from_self(state: &mut LuaState) -> LuaResult<Val> {
    let frame = stack_val(state, 1);
    let Some(id) = extract_frame_id(state, frame) else {
        return Ok(Val::Nil);
    };
    Ok(get_or_create_frame_fields(state, id))
}

pub(super) fn call_fields_override_if_present(
    state: &mut LuaState,
    method_name: &str,
) -> LuaResult<bool> {
    let fields = frame_fields_from_self(state)?;
    let override_fn = table_get(state, fields, method_name);
    if !matches!(override_fn, Val::Function(_)) {
        return Ok(false);
    }
    let arg_count = state.top.saturating_sub(state.base) as i32;
    let args: Vec<Val> = (1..=arg_count)
        .map(|index| stack_val(state, index))
        .collect();
    let _ = call_function_state(state, override_fn, &args)?;
    Ok(true)
}

pub(super) fn collect_varargs_table(state: &mut LuaState, start: i32) -> Val {
    let table = create_table(state);
    let mut out_index = 1i64;
    let mut input_index = start;
    loop {
        let value = stack_val(state, input_index);
        if value == Val::Nil {
            break;
        }
        set_array_entry(state, table, out_index, value);
        out_index += 1;
        input_index += 1;
    }
    table
}

pub(super) fn ensure_registry_table(state: &mut LuaState, fields: Val, key: &str) -> Val {
    let existing = table_get(state, fields, key);
    if matches!(existing, Val::Table(_)) {
        return existing;
    }
    let table = create_table(state);
    table_set(state, fields, key, table);
    table
}

pub(super) fn set_array_entry(state: &mut LuaState, table: Val, index: i64, value: Val) {
    set_table_entry(state, table, Val::Num(index as f64), value);
}

pub(super) fn set_table_entry(state: &mut LuaState, table: Val, key: Val, value: Val) {
    let Val::Table(table_ref) = table else { return };
    if let Some(t) = state.gc.tables.get_mut(table_ref) {
        let _ = t.raw_set(key, value, &state.gc.string_arena);
    }
    state.gc.barrier_back(table_ref);
}

pub(super) fn get_tooltip_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 2)?;
    state.push(Val::Num(index as f64));
    Ok(1)
}
