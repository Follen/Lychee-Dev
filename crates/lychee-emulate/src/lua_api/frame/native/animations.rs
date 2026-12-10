use super::*;
use crate::lua_api::animation::AnimState;
use crate::lua_api::animation::AnimationType;
use crate::lua_api::animation::ControlPointState;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::table::Table;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/fields.rs, GPL-3.0-only).

pub(super) fn animation_numeric_arg(state: &LuaState, index: i32) -> f64 {
    match stack_val(state, index) {
        Val::Num(value) => value.max(0.0),
        _ => 0.0,
    }
}

pub(super) fn with_animation_state_mut<F>(state: &mut LuaState, f: F) -> LuaResult<()>
where
    F: FnOnce(&mut crate::lua_api::animation::AnimState),
{
    let animation_frame_id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some((group_id, animation_index)) =
        sim.anim_frame_to_anim.get(&animation_frame_id).copied()
        && let Some(group) = sim.animation_groups.get_mut(&group_id)
        && let Some(animation) = group.animations.get_mut(animation_index)
    {
        f(animation);
    }
    Ok(())
}

macro_rules! flipbook_fields {
    ($($field:ident: $ty:ty => $get:ident, $set:ident);+ $(;)?) => {$(
        pub(super) fn $get(state: &mut LuaState) -> LuaResult<u32> {
            push_anim_field(state, |animation| f64::from(animation.$field))
        }
        pub(super) fn $set(state: &mut LuaState) -> LuaResult<u32> {
            let value = animation_numeric_arg(state, 2) as $ty;
            with_animation_state_mut(state, |animation| animation.$field = value)?;
            Ok(0)
        }
    )+};
}
flipbook_fields! {
    flipbook_rows: u32 => animation_get_flipbook_rows, animation_set_flipbook_rows;
    flipbook_columns: u32 => animation_get_flipbook_columns, animation_set_flipbook_columns;
    flipbook_frames: u32 => animation_get_flipbook_frames, animation_set_flipbook_frames;
    flipbook_frame_width: f64 => animation_get_flipbook_frame_width, animation_set_flipbook_frame_width;
    flipbook_frame_height: f64 => animation_get_flipbook_frame_height, animation_set_flipbook_frame_height;
}

pub(super) fn push_anim_field<F>(state: &mut LuaState, f: F) -> LuaResult<u32>
where
    F: Fn(&crate::lua_api::animation::AnimState) -> f64,
{
    let animation_frame_id = frame_id_from_stack(state, 1)?;
    let value = {
        let sim = borrow_state(state)?;
        sim.anim_frame_to_anim
            .get(&animation_frame_id)
            .and_then(|(group_id, animation_index)| {
                sim.animation_groups
                    .get(group_id)
                    .and_then(|group| group.animations.get(*animation_index))
                    .map(&f)
            })
            .unwrap_or(0.0)
    };
    state.push(Val::Num(value));
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/path.rs, GPL-3.0-only).

pub(super) fn find_path(sim: &crate::lua_api::SimState, frame_id: u64) -> LuaResult<&AnimState> {
    let (group_id, index) = sim
        .anim_frame_to_anim
        .get(&frame_id)
        .ok_or_else(|| runtime_error("expected a Path animation"))?;
    let animation = sim
        .animation_groups
        .get(group_id)
        .and_then(|group| group.animations.get(*index))
        .filter(|animation| animation.anim_type == AnimationType::Path)
        .ok_or_else(|| runtime_error("expected a Path animation"))?;
    Ok(animation)
}

pub(super) fn mutate_path(
    state: &LuaState,
    frame_id: u64,
    update: impl FnOnce(&mut AnimState) -> LuaResult<()>,
) -> LuaResult<()> {
    let mut sim = borrow_state_mut(state)?;
    find_path(&sim, frame_id)?;
    let (group_id, index) = sim.anim_frame_to_anim[&frame_id];
    let group = sim
        .animation_groups
        .get_mut(&group_id)
        .ok_or_else(|| runtime_error("Path group not found"))?;
    update(&mut group.animations[index])
}

pub(super) fn get_control_points(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let ids: Vec<_> = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?
            .ordered_control_points()
            .iter()
            .map(|point| point.frame_id)
            .collect()
    };
    let count = ids.len() as u32;
    for id in ids {
        let frame = frame_ref(state, id)?;
        state.push(frame);
    }
    Ok(count)
}

pub(super) fn get_max_control_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let order = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?
            .control_points
            .iter()
            .map(|point| point.order)
            .max()
            .unwrap_or(0)
    };
    state.push(Val::Num(order as f64));
    Ok(1)
}

pub(super) fn set_curve_type(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let curve = String::from_stack(state, 2)?;
    if !matches!(curve.as_str(), "NONE" | "SMOOTH") {
        return Err(runtime_error("Path curve must be NONE or SMOOTH"));
    }
    mutate_path(state, frame_id, |animation| {
        animation.curve = curve;
        Ok(())
    })?;
    Ok(0)
}

pub(super) fn get_curve_type(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let curve = {
        let sim = borrow_state(state)?;
        find_path(&sim, frame_id)?.curve.clone()
    };
    let value = create_string(state, &curve);
    state.push(value);
    Ok(1)
}

pub(super) fn read_point(state: &LuaState, frame_id: u64) -> LuaResult<ControlPointState> {
    let sim = borrow_state(state)?;
    let parent_id = sim
        .widgets
        .get(frame_id)
        .and_then(|frame| frame.parent_id)
        .ok_or_else(|| runtime_error("ControlPoint parent not found"))?;
    find_path(&sim, parent_id)?
        .control_points
        .iter()
        .find(|point| point.frame_id == frame_id)
        .cloned()
        .ok_or_else(|| runtime_error("ControlPoint not found"))
}

pub(super) fn mutate_point(
    state: &LuaState,
    frame_id: u64,
    update: impl FnOnce(&mut ControlPointState),
) -> LuaResult<()> {
    let parent_id = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(frame_id)
            .and_then(|frame| frame.parent_id)
            .ok_or_else(|| runtime_error("ControlPoint parent not found"))?
    };
    mutate_path(state, parent_id, |animation| {
        let point = animation
            .control_points
            .iter_mut()
            .find(|point| point.frame_id == frame_id)
            .ok_or_else(|| runtime_error("ControlPoint not found"))?;
        update(point);
        Ok(())
    })
}

pub(super) fn set_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let order = u32::from_stack(state, 2)?;
    mutate_point(state, frame_id, |point| point.order = order)?;
    Ok(0)
}

pub(super) fn get_point_order(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let point = read_point(state, frame_id)?;
    state.push(Val::Num(point.order as f64));
    Ok(1)
}

pub(super) fn set_point_offset(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let offset = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    mutate_point(state, frame_id, |point| point.offset = offset)?;
    Ok(0)
}

pub(super) fn get_point_offset(state: &mut LuaState) -> LuaResult<u32> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let point = read_point(state, frame_id)?;
    for value in point.offset {
        state.push(Val::Num(value));
    }
    Ok(2)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/transforms.rs, GPL-3.0-only).

pub(super) fn read_animation<R>(
    state: &LuaState,
    select: impl FnOnce(&AnimState) -> R,
) -> LuaResult<R> {
    let frame_id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let animation = sim
        .anim_frame_to_anim
        .get(&frame_id)
        .and_then(|(group_id, index)| sim.animation_groups.get(group_id)?.animations.get(*index))
        .ok_or_else(|| runtime_error("expected an animation"))?;
    Ok(select(animation))
}

pub(super) fn set_pair(
    state: &mut LuaState,
    select: impl FnOnce(&mut AnimState) -> &mut [f64; 2],
) -> LuaResult<u32> {
    let pair = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    with_animation_state_mut(state, |animation| *select(animation) = pair)?;
    Ok(0)
}

pub(super) fn push_pair(
    state: &mut LuaState,
    select: impl FnOnce(&AnimState) -> [f64; 2],
) -> LuaResult<u32> {
    let pair = read_animation(state, select)?;
    for value in pair {
        state.push(Val::Num(value));
    }
    Ok(2)
}

pub(super) fn set_offset(state: &mut LuaState) -> LuaResult<u32> {
    set_pair(state, |animation| &mut animation.translation_offset)
}

pub(super) fn get_offset(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.translation_offset)
}

pub(super) fn get_scale(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale)
}

pub(super) fn set_scale_from(state: &mut LuaState) -> LuaResult<u32> {
    set_pair(state, |animation| &mut animation.scale_from)
}

pub(super) fn get_scale_from(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale_from)
}

pub(super) fn set_scale_to(state: &mut LuaState) -> LuaResult<u32> {
    let to = [f64::from_stack(state, 2)?, f64::from_stack(state, 3)?];
    with_animation_state_mut(state, |animation| {
        animation.scale_to = to;
        animation.scale = to;
    })?;
    Ok(0)
}

pub(super) fn get_scale_to(state: &mut LuaState) -> LuaResult<u32> {
    push_pair(state, |animation| animation.scale_to)
}

pub(super) fn set_degrees(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = f64::from_stack(state, 2)?;
    with_animation_state_mut(state, |animation| animation.rotation_degrees = degrees)?;
    Ok(0)
}

pub(super) fn set_radians(state: &mut LuaState) -> LuaResult<u32> {
    let radians = f64::from_stack(state, 2)?;
    with_animation_state_mut(state, |animation| {
        animation.rotation_degrees = radians.to_degrees()
    })?;
    Ok(0)
}

pub(super) fn get_degrees(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = read_animation(state, |animation| animation.rotation_degrees)?;
    state.push(Val::Num(degrees));
    Ok(1)
}

pub(super) fn get_radians(state: &mut LuaState) -> LuaResult<u32> {
    let degrees = read_animation(state, |animation| animation.rotation_degrees)?;
    state.push(Val::Num(degrees.to_radians()));
    Ok(1)
}

pub(super) fn set_origin(state: &mut LuaState) -> LuaResult<u32> {
    let point = String::from_stack(state, 2)?;
    let offset = [f64::from_stack(state, 3)?, f64::from_stack(state, 4)?];
    with_animation_state_mut(state, |animation| {
        animation.origin_point = point;
        animation.origin_offset = offset;
    })?;
    Ok(0)
}

pub(super) fn get_origin(state: &mut LuaState) -> LuaResult<u32> {
    let (point, [x, y]) = read_animation(state, |animation| {
        (animation.origin_point.clone(), animation.origin_offset)
    })?;
    let point = create_string(state, &point);
    state.push(point);
    state.push(Val::Num(x));
    state.push(Val::Num(y));
    Ok(3)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/vertex_color.rs, GPL-3.0-only).

pub(super) fn animation_set_start_color(state: &mut LuaState) -> LuaResult<u32> {
    let color = read_rgba_argument(state)?;
    with_animation_state_mut(state, |animation| animation.start_color = color)?;
    Ok(0)
}

pub(super) fn animation_set_end_color(state: &mut LuaState) -> LuaResult<u32> {
    let color = read_rgba_argument(state)?;
    with_animation_state_mut(state, |animation| animation.end_color = color)?;
    Ok(0)
}

pub(super) fn read_rgba_argument(state: &mut LuaState) -> LuaResult<[f64; 4]> {
    let input = stack_val(state, 2);
    if !matches!(input, Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "colorRGBA must be a table with numeric RGBA channels",
        ));
    }
    let mut color = [0.0; 4];
    for (index, channel) in ["r", "g", "b", "a"].iter().enumerate() {
        let Val::Num(value) = table_get(state, input, channel) else {
            return Err(lychee_lua_vm::runtime_error(format!(
                "colorRGBA.{channel} must be numeric"
            )));
        };
        color[index] = value;
    }
    Ok(color)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/group_timer.rs, GPL-3.0-only).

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
