// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/model/model_scene_actors.rs, GPL-3.0-only).
use super::*;

pub(super) fn scene_get_actor_by_tag(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let Some(tag) = super::widgets_shared::opt_string(state, 2) else {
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

pub(super) fn scene_get_num_actors(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let count = borrow_state(state)?
        .widgets
        .get(scene_id)
        .map(|scene| scene.model_state().model_scene_actor_ids.len() as f64)
        .unwrap_or(0.0);
    count.into_stack(state)
}

pub(super) fn scene_get_actor_at_index(state: &mut LuaState) -> LuaResult<u32> {
    let scene_id = frame_id_from_stack(state, 1)?;
    let index = super::widgets_shared::val_to_f64(stack_val(state, 2)) as usize;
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
        super::methods_hierarchy::reparent_widget(&mut sim.widgets, actor_id, None);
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
        super::methods_hierarchy::reparent_widget(&mut sim.widgets, actor_id, None);
    }
    Ok(0)
}

pub(super) fn scene_set_view_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let l = super::widgets_shared::val_to_f64(stack_val(state, 2)) as f32;
    let r = super::widgets_shared::val_to_f64(stack_val(state, 3)) as f32;
    let t = super::widgets_shared::val_to_f64(stack_val(state, 4)) as f32;
    let b = super::widgets_shared::val_to_f64(stack_val(state, 5)) as f32;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        let view_insets = (l, r, t, b);
        frame.update_model_state(view_insets != (0.0, 0.0, 0.0, 0.0), |model| {
            model.model_scene_state.view_insets = view_insets;
        });
    }
    Ok(0)
}

pub(super) fn scene_get_view_insets(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (l, r, t, b) = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .map(|f| f.model_state().model_scene_state.view_insets)
            .unwrap_or((0.0, 0.0, 0.0, 0.0))
    };
    (l as f64, r as f64, t as f64, b as f64).into_stack(state)
}

pub(super) fn scene_is_allow_overlapped_models(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let allow = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| {
            frame
                .model_state()
                .model_scene_state
                .allow_overlapped_models
        })
        .unwrap_or(false);
    state.push(Val::Bool(allow));
    Ok(1)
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
