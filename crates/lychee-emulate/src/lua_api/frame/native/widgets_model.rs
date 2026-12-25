use super::*;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model.rs, GPL-3.0-only).

// ModelScene, model camera and actor fields with identical read/write semantics.
macro_rules! model_properties {
    (|$state:ident| $arg:expr; $($($field:ident).+ => $get:ident, $set:ident);+ $(;)?) => {$(
        frame_get!($get, |frame| frame.model_state().$($field).+);
        frame_visual_set!($set, |$state| $arg, |frame, value| frame.model_state_mut().$($field).+ = value);
    )+};
}

fn vector_arg(state: &LuaState, start: i32) -> (f32, f32, f32) {
    let [x, y, z] = [start, start + 1, start + 2].map(|i| number_arg(state, i) as f32);
    (x, y, z)
}

model_properties! { |state| vector_arg(state, 2);
    model_scene_state.light.position => scene_get_light_position, scene_set_light_position;
    model_scene_state.light.direction => scene_get_light_direction, scene_set_light_direction;
}

model_properties! { |state| number_arg(state, 2) as f32;
    actor_pitch => get_actor_pitch, set_actor_pitch;
    actor_roll => get_actor_roll, set_actor_roll;
    actor_yaw => get_actor_yaw, set_actor_yaw;
    model_rendering.shadow_effect => get_shadow_effect, set_shadow_effect;
    model_transform.camera.distance => get_camera_distance, set_camera_distance;
    model_transform.camera.facing => get_camera_facing, set_camera_facing;
    model_transform.camera.roll => get_camera_roll, set_camera_roll;
    model_scene_state.camera.field_of_view => scene_get_camera_field_of_view, scene_set_camera_field_of_view;
    model_scene_state.camera.near_clip => scene_get_camera_near_clip, scene_set_camera_near_clip;
    model_scene_state.camera.far_clip => scene_get_camera_far_clip, scene_set_camera_far_clip;
    model_scene_state.fog.near => scene_get_fog_near, scene_set_fog_near;
    model_scene_state.fog.far => scene_get_fog_far, scene_set_fog_far;
}

model_properties! { |state| number_arg(state, 2) as i32;
    model_scene_state.light.light_type => scene_get_light_type, scene_set_light_type;
}

model_properties! { |state| strict_bool_arg(state, 2);
    model_scene_state.light.visible => scene_is_light_visible, scene_set_light_visible;
}

frame_visual_set!(
    set_model,
    |state| widgets_shared::opt_string(state, 2),
    |frame, path| {
        let model = frame.model_state_mut();
        model.model_path = path;
        model.model_file_id = None;
    }
);

pub(super) fn get_model(state: &mut LuaState) -> LuaResult<u32> {
    let text = read_frame(state, |f| {
        f.model_state().model_path.clone().unwrap_or_default()
    })?;
    create_string(state, &text).into_stack(state)
}

frame_visual_set! { |state| number_arg(state, 2) as f32;
    set_model_scale => |f, value| f.update_model_state(value != 1.0, |model| model.model_transform.scale = value);
    set_facing => |f, value| f.update_model_state(value != 0.0, |model| model.model_transform.facing = value);
    set_rotation => |f, value| f.rotation = value;
    set_model_alpha => |f, value| f.update_model_state(value != 1.0, |model| model.model_rendering.alpha = value);
    set_portrait_zoom => |f, value| f.model_state_mut().model_transform.camera.portrait_zoom = value;
    set_cam_distance_scale => |f, value| f.model_state_mut().model_transform.camera.distance_scale = value;
}

pub(super) fn set_position(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [x, y, z] = [2, 3, 4].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        let position = (x, y, z);
        f.update_model_state(position != (0.0, 0.0, 0.0), |model| {
            model.model_transform.position = position;
        });
    }
    Ok(0)
}

frame_visual_set! { |state| number_arg(state, 2) as i32;
    set_animation => |f, value| f.model_state_mut().model_appearance.animation_id = Some(value);
    apply_spell_visual_kit => |f, value| f.model_state_mut().player_model_state.active_anim_kit = Some(value);
    play_anim_kit => |f, value| f.model_state_mut().player_model_state.active_anim_kit = Some(value);
}

pub(super) fn set_model_by_creature_display_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let display_id = number_arg(state, 2) as i32;
    let use_cached = strict_bool_arg(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let model = frame.model_state_mut();
        model.model_path = None;
        model.model_file_id = None;
        model.model_appearance.display_info = Some(display_id);
        model.model_appearance.creature_id = None;
        model.model_appearance.use_cached_model = use_cached;
    }
    Ok(0)
}

frame_visual_set!(
    set_creature,
    |state| number_arg(state, 2) as i32,
    |frame, creature_id| {
        let model = frame.model_state_mut();
        model.model_path = None;
        model.model_file_id = None;
        model.model_appearance.display_info = None;
        model.model_appearance.creature_id = Some(creature_id);
    }
);

pub(super) fn clear_model(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(model) = sim
        .widgets
        .get_mut_visual(id)
        .and_then(|frame| frame.existing_model_state_mut())
    {
        model.model_path = None;
        model.model_file_id = None;
        model.model_appearance.display_info = None;
        model.model_appearance.creature_id = None;
        model.model_appearance.animation_id = None;
        model.model_appearance.sequence_id = None;
        model.model_appearance.sequence_time_ms = None;
    }
    Ok(0)
}

frame_visual_set!(
    set_do_blend,
    |state| strict_bool_arg(state, 2),
    |f, enabled| f.update_model_state(enabled, |model| {
        model.player_model_state.do_blend = enabled;
    })
);

frame_visual_set!(
    set_keep_model_on_hide,
    |state| strict_bool_arg(state, 2),
    |f, keep| f.update_model_state(keep, |model| {
        model.player_model_state.keep_model_on_hide = keep;
    })
);

frame_visual_set!(set_item, |state| stringish_arg(state, 2), |f, value| f
    .model_state_mut()
    .player_model_state
    .last_item =
    value);

frame_visual_set!(
    set_item_appearance,
    |state| stringish_arg(state, 2),
    |f, value| f.model_state_mut().player_model_state.last_item_appearance = value
);

pub(super) fn stop_anim_kit(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.model_state_mut().player_model_state.active_anim_kit = None;
    }
    Ok(0)
}

pub(super) fn can_set_unit(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(true));
    Ok(1)
}

pub(super) fn stringish_arg(state: &LuaState, index: i32) -> Option<String> {
    match stack_val(state, index) {
        Val::Str(str_ref) => {
            let lua_str = state.gc.string_arena.get(str_ref)?;
            String::from_utf8(lua_str.data().to_vec()).ok()
        }
        Val::Num(n) if n.fract() == 0.0 => Some((n as i64).to_string()),
        Val::Num(n) => Some(n.to_string()),
        _ => None,
    }
}

frame_visual_set!(
    set_particle_override_scale,
    |state| Option::<f64>::from_stack(state, 2)?.map(|value| value as f32),
    |f, value| f.model_state_mut().particle_override_scale = value
);

frame_visual_set! { |state| strict_bool_arg(state, 2);
    set_particles_enabled => |f, value| f.model_state_mut().model_rendering.particles_enabled = value;
    set_use_gbuffer => |f, value| f.model_state_mut().model_rendering.use_gbuffer = value;
    scene_set_allow_overlapped_models => |f, value| f.model_state_mut().model_scene_state.allow_overlapped_models = value;
}

frame_visual_set!(
    set_sequence,
    |state| number_arg(state, 2) as i32,
    |frame, seq| {
        let appearance = &mut frame.model_state_mut().model_appearance;
        appearance.sequence_id = Some(seq);
        appearance.sequence_time_ms = None;
    }
);

pub(super) fn set_sequence_time(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let seq = number_arg(state, 2) as i32;
    let time = number_arg(state, 3) as i32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let appearance = &mut frame.model_state_mut().model_appearance;
        appearance.sequence_id = Some(seq);
        appearance.sequence_time_ms = Some(time);
    }
    Ok(0)
}

pub(super) fn refresh_unit(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.model_state_mut().model_appearance.refresh_unit_count += 1;
    }
    Ok(0)
}

pub(super) fn refresh_camera(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.model_state_mut().model_appearance.refresh_camera_count += 1;
    }
    Ok(0)
}

pub(super) fn set_camera_target(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [x, y, z] = [2, 3, 4].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(f) = sim.widgets.get_mut_visual(id) {
        f.model_state_mut().model_transform.camera.target = (x, y, z);
    }
    Ok(0)
}

pub(super) fn transform_camera_space_to_model_space(state: &mut LuaState) -> LuaResult<u32> {
    state.push(stack_val(state, 2));
    Ok(1)
}

pub(super) fn actor_set_animation_blend_operation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.object_type_name.as_deref() == Some("ModelSceneActor"))
    {
        return Err(lychee_lua_vm::runtime_error(
            "SetAnimationBlendOperation expects a ModelSceneActor",
        ));
    }
    match i32::from_stack(state, 2)? {
        0 | 1 => Ok(0),
        _ => Err(lychee_lua_vm::runtime_error("invalid ModelBlendOperation")),
    }
}

pub(super) fn set_unit(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let unit = widgets_shared::opt_string(s, 2);
    let mut h = borrow_state_mut(s)?;
    let valid = unit.as_ref().is_some_and(|u| h.world.units.contains_key(u));
    if let Some(f) = h.widgets.get_mut_visual(id) {
        f.model_state_mut().player_model_state.last_unit = unit.filter(|_| valid);
    }
    drop(h);
    s.push(Val::Bool(valid));
    Ok(1)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model/actor_transmog.rs, GPL-3.0-only).
const LAST_SLOT: usize = 19;
const RANGED_SLOT: usize = 18;

pub(super) fn slot_index(slot: usize) -> Option<usize> {
    (1..=LAST_SLOT).contains(&slot).then(|| slot - 1)
}

pub(super) fn row(state: &mut LuaState, values: [i32; 3]) -> LuaResult<Val> {
    let global = Val::Table(state.global);
    let util = table_get_static(state, global, "ItemUtil");
    let create = table_get_static(state, util, "CreateItemTransmogInfo");
    let args = values.map(|id| Val::Num(f64::from(id)));
    call_function_state(state, create, &args)
}

pub(super) fn preview_items(state: &LuaState, actor: u64) -> LuaResult<[[i32; 3]; LAST_SLOT]> {
    Ok(borrow_state(state)?
        .widgets
        .get(actor)
        .ok_or_else(|| runtime_error("unknown model actor"))?
        .model_state()
        .item_transmog)
}

pub(super) fn get_preview(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let slot = u32::from_stack(state, 2)? as usize;
    let Some(index) = slot_index(slot) else {
        return Ok(0);
    };
    let values = preview_items(state, actor)?[index];
    let value = row(state, values)?;
    state.push(value);
    Ok(1)
}

pub(super) fn get_preview_list(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let items = preview_items(state, actor)?;
    let array = create_table(state);
    let Val::Table(table) = array else {
        unreachable!()
    };
    for (index, values) in items.into_iter().enumerate() {
        let value = row(state, values)?;
        table_set_num(state, table, (index + 1) as f64, value);
    }
    state.push(array);
    Ok(1)
}

pub(super) fn read_preview_info(state: &mut LuaState) -> LuaResult<[i32; 3]> {
    let info = stack_val(state, 2);
    let mut ids = [0; 3];
    for (index, key) in ["appearanceID", "secondaryAppearanceID", "illusionID"]
        .into_iter()
        .enumerate()
    {
        let Val::Num(id) = table_get_static(state, info, key) else {
            return Err(runtime_error("expected ItemTransmogInfo"));
        };
        ids[index] = id as i32;
    }
    Ok(ids)
}

pub(super) fn set_preview(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let ids = read_preview_info(state)?;
    // Camelot Transmog.lua:1473–1486 uses nil specifically for ranged preview.
    let slot = Option::<u32>::from_stack(state, 3)?.map_or(RANGED_SLOT, |slot| slot as usize);
    let result = if let Some(index) = slot_index(slot) {
        update_preview(state, actor, index, ids)?;
        0 // ItemTryOnReason.Success (UIModelInfoSharedDocumentation.lua:13)
    } else {
        2
    }; // NotEquippable
    state.push(Val::Num(f64::from(result)));
    Ok(1)
}

pub(super) fn update_preview(
    state: &mut LuaState,
    actor: u64,
    index: usize,
    ids: [i32; 3],
) -> LuaResult<()> {
    let mut host = borrow_state_mut(state)?;
    let frame = host
        .widgets
        .get_mut_visual(actor)
        .ok_or_else(|| runtime_error("unknown model actor"))?;
    frame.model_state_mut().item_transmog[index] = ids;
    Ok(())
}

pub(super) fn undress_slot(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    if let Some(index) = slot_index(u32::from_stack(state, 2)? as usize) {
        update_preview(state, actor, index, [0; 3])?;
    }
    Ok(0)
}

pub(super) fn set_sheathed(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let sheathed = bool::from_stack(state, 2)?;
    if let Some(frame) = borrow_state_mut(state)?.widgets.get_mut_visual(actor) {
        frame.model_state_mut().sheathed = sheathed;
    }
    Ok(0)
}

pub(super) fn set_sheathe_category(state: &mut LuaState) -> LuaResult<u32> {
    let actor = frame_id_from_stack(state, 1)?;
    let index = slot_index(u32::from_stack(state, 2)? as usize);
    let category = i32::from_stack(state, 3)?;
    if let (Some(index), Some(frame)) = (
        index,
        borrow_state_mut(state)?.widgets.get_mut_visual(actor),
    ) {
        frame.model_state_mut().sheathe_categories[index] = category;
    }
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model/model_scene.rs, GPL-3.0-only).

pub(super) fn scene_set_view_translation(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [x, y] = [2, 3].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.model_state_mut().model_scene_state.view_translation = (x, y);
    }
    Ok(0)
}

pub(super) fn scene_set_camera_position(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [x, y, z] = [2, 3, 4].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.model_state_mut().model_scene_state.camera.position = (x, y, z);
    }
    Ok(0)
}

pub(super) fn scene_set_camera_orientation_by_axis_vectors(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let forward = vector_arg(state, 2);
    let right = vector_arg(state, 5);
    let up = vector_arg(state, 8);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.model_state_mut().model_scene_state.camera.forward = forward;
        frame.model_state_mut().model_scene_state.camera.right = right;
        frame.model_state_mut().model_scene_state.camera.up = up;
    }
    Ok(0)
}

pub(super) fn color_arg(state: &LuaState, start: i32) -> crate::widget::Color {
    crate::widget::Color::rgb(
        number_arg(state, start) as f32,
        widgets_shared::val_to_f64(stack_val(state, start + 1)) as f32,
        widgets_shared::val_to_f64(stack_val(state, start + 2)) as f32,
    )
}

frame_visual_set! { |state| color_arg(state, 2);
    scene_set_light_ambient_color => |f, value| f.model_state_mut().model_scene_state.light.ambient_color = value;
    scene_set_light_diffuse_color => |f, value| f.model_state_mut().model_scene_state.light.diffuse_color = value;
    scene_set_fog_color => |f, value| f.model_state_mut().model_scene_state.fog.color = value;
}

frame_get!(scene_get_light_ambient_color, |f| {
    let color = f.model_state().model_scene_state.light.ambient_color;
    (color.r, color.g, color.b)
});

frame_get!(scene_get_light_diffuse_color, |f| {
    let color = f.model_state().model_scene_state.light.diffuse_color;
    (color.r, color.g, color.b)
});

frame_get!(scene_get_fog_color, |f| {
    let color = f.model_state().model_scene_state.fog.color;
    (color.r, color.g, color.b)
});

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model/model_scene_actors.rs, GPL-3.0-only).

pub(super) fn scene_create_actor(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let name = widgets_shared::opt_string(state, 2);
    let template = Option::<String>::from_stack(state, 3)?.filter(|s| !s.trim().is_empty());
    let tag = name.clone();
    let actor = crate::loader::template::construct(
        state,
        "ModelSceneActor",
        name,
        Some(scene_id),
        template.as_deref(),
        None,
    )?;
    let actor_id = crate::lua_api::frame::id(state, actor)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(scene) = sim.widgets.get_mut_visual(scene_id) {
        let model = scene.model_state_mut();
        model.model_scene_actor_ids.push(actor_id);
        if let Some(tag) = tag.filter(|t| !t.is_empty()) {
            model
                .model_scene_actor_tags
                .retain(|(existing, _)| existing != &tag);
            model.model_scene_actor_tags.push((tag, actor_id));
        }
    }
    drop(sim);
    state.push(actor);
    Ok(1)
}

pub(super) fn scene_get_player_actor(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let tag = widgets_shared::opt_string(state, 2).unwrap_or_else(|| "player".to_string());
    let actor_id = borrow_state(state)?
        .widgets
        .get(scene_id)
        .and_then(|scene| {
            let m = scene.model_state();
            m.model_scene_actor_tags
                .iter()
                .find(|(existing, _)| existing == &tag)
                .map(|(_, id)| *id)
                .or_else(|| m.model_scene_actor_ids.first().copied())
        });
    if let Some(actor_id) = actor_id {
        let actor = frame_ref(state, actor_id)?;
        state.push(actor);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

frame_visual_set!(
    scene_set_paused,
    |state| strict_bool_arg(state, 2),
    |frame, paused| frame.model_state_mut().model_scene_state.paused = paused
);

pub(super) fn set_model_by_file_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let file_id = number_arg(state, 2) as i64;
    let use_cached = strict_bool_arg(state, 3);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let model = frame.model_state_mut();
        model.model_path = None;
        model.model_file_id = Some(file_id);
        model.model_appearance.use_cached_model = use_cached;
    }
    drop(sim);
    state.push(Val::Bool(file_id > 0));
    Ok(1)
}

pub(super) fn scene_project_3d_point_to_2d(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Num(0.0));
    state.push(Val::Num(0.0));
    state.push(Val::Num(1.0));
    Ok(3)
}

pub(super) fn actor_get_bounding_box(state: &mut LuaState) -> LuaResult<u32> {
    for v in [-0.5_f64, -0.5, 0.0, 0.5, 0.5, 1.0] {
        state.push(Val::Num(v));
    }
    Ok(6)
}

pub(super) fn actor_is_loaded(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(true));
    Ok(1)
}

pub(super) fn actor_noop(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}

pub(super) fn scene_get_actor_by_tag(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let Some(tag) = widgets_shared::opt_string(state, 2) else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let actor_id = borrow_state(state)?
        .widgets
        .get(scene_id)
        .and_then(|scene| {
            scene
                .model_state()
                .model_scene_actor_tags
                .iter()
                .find(|(existing, _)| existing == &tag)
                .map(|(_, id)| *id)
        });
    if let Some(actor_id) = actor_id {
        let actor = frame_ref(state, actor_id)?;
        state.push(actor);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

pub(super) fn scene_get_actor_at_index(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let index = number_arg(state, 2) as usize;
    let actor_id = borrow_state(state)?
        .widgets
        .get(scene_id)
        .and_then(|scene| {
            scene
                .model_state()
                .model_scene_actor_ids
                .get(index.saturating_sub(1))
                .copied()
        });
    if let Some(actor_id) = actor_id {
        let actor = frame_ref(state, actor_id)?;
        state.push(actor);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

pub(super) fn scene_take_actor(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let actor_id = {
        let mut sim = borrow_state_mut(state)?;
        sim.widgets.get_mut_visual(scene_id).and_then(|scene| {
            let model = scene.model_state_mut();
            let popped = model.model_scene_actor_ids.pop()?;
            model.model_scene_actor_tags.retain(|(_, id)| *id != popped);
            Some(popped)
        })
    };
    if let Some(actor_id) = actor_id {
        let mut sim = borrow_state_mut(state)?;
        super::hierarchy_anchors::reparent_widget(&mut sim.widgets, actor_id, None);
        drop(sim);
        let actor = frame_ref(state, actor_id)?;
        state.push(actor);
    } else {
        state.push(Val::Nil);
    }
    Ok(1)
}

pub(super) fn scene_clear_scene(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let actor_ids: Vec<u64> = {
        let mut sim = borrow_state_mut(state)?;
        sim.widgets
            .get_mut_visual(scene_id)
            .and_then(|scene| scene.existing_model_state_mut())
            .map(|model| {
                model.model_scene_actor_tags.clear();
                std::mem::take(&mut model.model_scene_actor_ids)
            })
            .unwrap_or_default()
    };
    let mut sim = borrow_state_mut(state)?;
    for actor_id in actor_ids {
        super::hierarchy_anchors::reparent_widget(&mut sim.widgets, actor_id, None);
    }
    Ok(0)
}

pub(super) fn scene_set_view_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let [l, r, t, b] = [2, 3, 4, 5].map(|i| number_arg(state, i) as f32);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let view_insets = (l, r, t, b);
        frame.update_model_state(view_insets != (0.0, 0.0, 0.0, 0.0), |model| {
            model.model_scene_state.view_insets = view_insets;
        });
    }
    Ok(0)
}

pub(super) fn scene_set_reset_callback(state: &mut LuaState) -> LuaResult<u32> {
    let frame_val = stack_val(state, 1);
    let Val::Table(frame_ref) = frame_val else {
        return Ok(0);
    };
    let callback = stack_val(state, 2);
    if !matches!(callback, Val::Function(_) | Val::Nil) {
        return Ok(0);
    }
    let key = state.gc.intern_string(b"resetCallback");
    if let Some(t) = state.gc.tables.get_mut(frame_ref) {
        let _ = t.raw_set(Val::Str(key), callback, &state.gc.string_arena);
    }
    state.gc.barrier_back(frame_ref);
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/movie.rs, GPL-3.0-only).

pub(super) fn enable_subtitles(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = match stack_val(state, 2) {
        Val::Bool(value) => value,
        value => {
            return Err(runtime_error(format!(
                "EnableSubtitles expected boolean at argument 2, got {}",
                value.type_name()
            )));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| runtime_error("EnableSubtitles requires a MovieFrame"))?;
    if frame.object_type_name.as_deref() != Some("MovieFrame") {
        return Err(runtime_error("EnableSubtitles requires a MovieFrame"));
    }
    frame.movie_subtitles_enabled = enabled;
    Ok(0)
}
