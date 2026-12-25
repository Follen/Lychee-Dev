// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/mod.rs, GPL-3.0-only).
use super::{methods::*, sim, sim_mut};
use crate::{
    bridge::{self, FromStack, stack_val},
    event::{Event, EventArg, ScriptHandler},
    widget::{AnchorPoint, Frame, WidgetType},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, RustFn, Val, runtime_error, vm::state::LuaState};
mod attributes;
mod native;
pub(crate) use native::{can_change_protected_state_for, emit_addon_action_blocked};
pub(crate) use native::{finish_movement, set_color_select_hsv};
mod ordering;
pub(crate) mod properties;
pub(crate) fn id(state: &LuaState, value: Val) -> LuaResult<u64> {
    let Val::Table(t) = value else {
        return Err(runtime_error("expected frame"));
    };
    let identity = state
        .gc
        .tables
        .get(t)
        .and_then(|t| match t.get_int(0) {
            Val::Userdata(r) => state
                .gc
                .userdata
                .get(r)?
                .downcast_ref::<bridge::FrameIdentity>(),
            _ => None,
        })
        .ok_or_else(|| runtime_error("expected frame-backed table"))?;
    Ok(pack_id(identity.index, identity.generation))
}
pub(crate) fn reference(state: &mut LuaState, id: u64) -> Val {
    match registry_get(state, "frame.objects") {
        Val::Table(t) => table_get_num(state, t, id as f64),
        _ => Val::Nil,
    }
}
pub(crate) fn allocate(
    state: &mut LuaState,
    kind: &str,
    name: Option<String>,
    parent: Option<u64>,
) -> LuaResult<(u64, Val)> {
    use super::animation::{AnimGroupState, AnimState, AnimationType};
    if name
        .as_deref()
        .is_some_and(|n| matches!(n, "_G" | "A_Admin" | "secretwrap" | "secretunwrap"))
    {
        return Err(runtime_error("reserved widget name"));
    }
    let anim_type = AnimationType::parse(kind);
    let is_animation = kind == "Animation" || anim_type != AnimationType::Animation;
    if kind == "AnimationGroup" && parent.is_none() {
        return Err(runtime_error("animation group requires owner"));
    }
    if is_animation
        && !parent.is_some_and(|p| sim(state).is_ok_and(|s| s.animation_groups.contains_key(&p)))
    {
        return Err(runtime_error("animation requires animation group"));
    }
    let widget = match kind {
        _ if is_animation => WidgetType::Frame,
        "WorldFrame" => WidgetType::WorldFrame,
        "MaskTexture" => WidgetType::Texture,
        "AnimationGroup" | "Font" | "FontFamily" | "ControlPoint" | "ModelSceneActor" => {
            WidgetType::Frame
        }
        _ => WidgetType::from_str(kind)
            .or_else(|| {
                crate::xml::widget_type_for_profile(kind, &sim(state).ok()?.profile)
                    .and_then(|(base, _)| WidgetType::from_str(base))
            })
            .ok_or_else(|| runtime_error(format!("unknown widget type {kind}")))?,
    };
    if kind == "ControlPoint"
        && !parent.is_some_and(|p| {
            sim(state).is_ok_and(|s| {
                s.anim_frame_to_anim.get(&p).is_some_and(|(g, i)| {
                    s.animation_groups[g].animations[*i].anim_type == AnimationType::Path
                })
            })
        })
    {
        return Err(runtime_error("control point requires a path"));
    }
    let mut frame = Frame::new(widget, name.clone(), parent);
    if let Some(p) = parent.and_then(|id| {
        sim(state)
            .ok()?
            .widgets
            .get(id)
            .map(|f| (f.frame_strata, f.frame_level))
    }) {
        if !frame.has_fixed_frame_strata {
            frame.frame_strata = p.0;
        }
        frame.frame_level = p.1.saturating_add(1);
    }
    frame.is_mask = kind == "MaskTexture";
    if frame.is_mask {
        // Verified from Wow.exe ps_ui.bls: MaskTextures default to CLAMPTOBLACKADDITIVE (3).
        frame.wrap_h = crate::scene::TexWrapMode::ClampToBlackAdditive;
        frame.wrap_v = crate::scene::TexWrapMode::ClampToBlackAdditive;
    }
    frame.object_type_name = Some(kind.into());
    let index = sim_mut(state)?.widgets.register(frame);
    if let Some(p) = parent {
        let mut s = sim_mut(state)?;
        if kind == "ControlPoint" {
            let (g, i) = s.anim_frame_to_anim[&p];
            let points = &mut s.animation_groups.get_mut(&g).unwrap().animations[i].control_points;
            points.push(super::animation::ControlPointState {
                frame_id: index,
                order: 1,
                offset: [0.; 2],
            });
        }
        if kind == "AnimationGroup" {
            let mut group = AnimGroupState::new(p);
            group.frame_id = Some(index);
            group.name = name.clone();
            s.animation_groups.insert(index, group);
            s.anim_frame_to_group.insert(index, index);
        }
        if is_animation {
            let group = s.animation_groups.get_mut(&p).unwrap();
            let i = group.animations.len();
            let mut anim = AnimState::new(anim_type);
            anim.name = name.clone();
            group.animations.push(anim);
            s.anim_frame_to_anim.insert(index, (p, i));
        }
    }
    let (lo, hi) = unpack_id(index);
    let t = bridge::create_frame_table(state, lo, hi);
    let value = Val::Table(t);
    let objects = registry_table_or_create(state, "frame.objects");
    if let Val::Table(objects) = objects {
        table_set_num(state, objects, index as f64, value);
    }
    let metas = registry_get(state, "frame.metatables");
    let mut meta = table_get(state, metas, kind);
    if meta.is_nil() {
        meta = table_get(state, metas, widget.as_str());
    }
    if meta.is_nil() {
        meta = table_get_static(state, metas, "Frame");
    }
    if let Val::Table(mt) = meta {
        state.gc.tables.get_mut(t).unwrap().set_metatable(Some(mt));
        state.gc.barrier_back(t);
    }
    if let Some(name) = name {
        state.set_global_val(&name, value)?;
    }
    Ok((index, value))
}
pub(crate) fn create(state: &mut LuaState) -> LuaResult<u32> {
    let kind = String::from_stack(state, 1)?;
    let mut name = Option::<String>::from_stack(state, 2)?;
    let p = stack_val(state, 3);
    let parent = if p.is_nil() {
        None
    } else {
        Some(id(state, p)?)
    };
    if let (Some(n), Some(p)) = (&mut name, parent) {
        let sim = sim(state)?;
        *n = n.replace(
            "$parent",
            sim.widgets
                .get(p)
                .and_then(|f| f.name.as_deref())
                .unwrap_or(""),
        );
    }
    let inherits = Option::<String>::from_stack(state, 4)?;
    let forbidden = stack_val(state, 5) == Val::Bool(true);
    let definition = crate::xml::FrameXml::default();
    let declaration = if forbidden {
        if !lychee_lua_vm::api::state_is_secure(state) {
            return Ok(0);
        }
        let context = create_table_with_fields(state, &[("forbidden", Val::Bool(true))]);
        Some((&definition, context))
    } else {
        None
    };
    let frame = crate::loader::template::construct(
        state,
        &kind,
        name,
        parent,
        inherits.as_deref(),
        declaration,
    )?;
    state.push(frame);
    Ok(1)
}
/// The client terminates a failing event handler and runs the remaining listeners.
/// Keep the actual Lua error and stack in the session receipt.
pub(crate) fn report_callback(
    s: &mut LuaState,
    context: &str,
    result: LuaResult<()>,
) -> LuaResult<()> {
    match result {
        Err(lychee_lua_vm::LuaError::Runtime(error)) => {
            use std::fmt::Write;
            let mut message = format!("{context}: {error}");
            for frame in error.traceback.iter().take(12) {
                let _ = write!(message, "\n  {}:{}", frame.source, frame.line);
            }
            sim_mut(s)?.lua_errors.push(message);
            Ok(())
        }
        result => result,
    }
}
pub(crate) fn fire_async(
    s: &mut LuaState,
    index: u64,
    script: &str,
    args: &[Val],
) -> LuaResult<()> {
    let result = fire(s, index, script, args);
    if result.is_ok() {
        return Ok(());
    }
    let frame = sim(s)?
        .widgets
        .get(index)
        .and_then(|w| w.name.clone())
        .unwrap_or_else(|| format!("frame {index}"));
    let event = if script == "OnEvent" {
        args.first()
            .and_then(|v| val_to_string(s, *v))
            .unwrap_or_default()
    } else {
        String::new()
    };
    report_callback(s, &format!("{frame} {script} {event}"), result)
}

pub(crate) fn fire(state: &mut LuaState, index: u64, script: &str, args: &[Val]) -> LuaResult<()> {
    let Some(handler) = ScriptHandler::from_str(script) else {
        return Ok(());
    };
    if sim(state)?
        .widgets
        .get(index)
        .is_some_and(|f| f.forbidden || f.full_lockdown)
        && !lychee_lua_vm::api::state_is_secure(state)
    {
        return Ok(());
    }
    let key = sim(state)?.scripts.get(index, handler);
    if let Some(key) = key {
        let Val::Table(t) = registry_get(state, "frame.scripts") else {
            return Ok(());
        };
        let callback = table_get_num(state, t, key as f64);
        let mut values = vec![reference(state, index)];
        values.extend_from_slice(args);
        call_function_state(state, callback, &values)?;
    }
    Ok(())
}
pub(crate) fn event(state: &mut LuaState, name: &str, args: &[Val]) -> LuaResult<()> {
    let event = Event {
        name: name.into(),
        args: args
            .iter()
            .map(|v| match *v {
                Val::Bool(b) => EventArg::Boolean(b),
                Val::Num(n) => EventArg::Number(n),
                Val::Str(_) => EventArg::String(val_to_string(state, *v).unwrap_or_default()),
                _ => EventArg::Nil,
            })
            .collect(),
    };
    {
        let mut s = sim_mut(state)?;
        let seq = s.event_trace.len() as u64 + 1;
        let time_us = s.clock.now_us;
        s.event_trace.push(crate::EventRecord {
            seq,
            time_us,
            event: name.into(),
            args: args
                .iter()
                .map(|v| match *v {
                    _ if lychee_lua_vm::table_security::is_secret_value(state, *v) => {
                        "<secret>".into()
                    }
                    Val::Str(_) => val_to_string(state, *v).unwrap_or_default(),
                    Val::Num(n) => n.to_string(),
                    Val::Bool(b) => b.to_string(),
                    Val::Table(_) => super::encoding::lua_value_to_json(state, *v)
                        .map_or_else(|| "<table>".into(), |v| v.to_string()),
                    _ => "nil".into(),
                })
                .collect(),
        });
        match name {
            "PET_BATTLE_OPENING_START" | "PET_BATTLE_OPENING_DONE" => s.pet_battle = true,
            "PLAYER_INTERACTION_MANAGER_FRAME_SHOW" | "PLAYER_INTERACTION_MANAGER_FRAME_HIDE" => {
                if let Some(EventArg::Number(kind)) = event.args.first() {
                    if name.ends_with("SHOW") {
                        s.gameplay.active_player_interactions.insert(*kind as i32);
                    } else {
                        s.gameplay
                            .active_player_interactions
                            .remove(&(*kind as i32));
                    }
                }
            }
            "NEW_TOY_ADDED" => {
                if let Some(EventArg::Number(id)) = event.args.first() {
                    s.gameplay.toy_fanfare.insert(*id as u32);
                }
            }
            "GAME_PAD_ACTIVE_CHANGED" => {
                if let Some(EventArg::Boolean(active)) = event.args.first() {
                    s.gameplay.using_gamepad = *active;
                }
            }
            "MERCHANT_SHOW" => s.gameplay.inventory.merchant_open = true,
            "MERCHANT_CLOSED" => s.gameplay.inventory.merchant_open = false,
            "PET_BATTLE_CLOSE" => s.pet_battle = false,
            "CHALLENGE_MODE_START" => s.challenge_active = true,
            "CHALLENGE_MODE_COMPLETED" | "CHALLENGE_MODE_RESET" => s.challenge_active = false,
            "ENCOUNTER_START" => s.encounter_active = true,
            "ENCOUNTER_END" => s.encounter_active = false,
            "SPELL_ACTIVATION_OVERLAY_GLOW_SHOW" | "SPELL_ACTIVATION_OVERLAY_GLOW_HIDE" => {
                if let Some(EventArg::Number(id)) = event.args.first() {
                    if name.ends_with("SHOW") {
                        s.spell_overlays.insert(*id as u32);
                    } else {
                        s.spell_overlays.remove(&(*id as u32));
                    }
                }
            }
            _ => {}
        }
    }
    let listeners = event.listeners(&sim(state)?.widgets);
    let mut values = vec![create_string(state, name)];
    values.extend_from_slice(args);
    let callbacks = registry_get(state, "event.callbacks");
    call_function_state(state, callbacks, &values)?;
    for index in listeners {
        let has_handler = {
            let sim = sim(state)?;
            event
                .handler_for(index, &sim.widgets, &sim.scripts)
                .is_some()
        };
        if has_handler {
            fire_async(state, index, "OnEvent", &values)?;
        }
    }
    Ok(())
}
fn set_script(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    let script = String::from_stack(state, 2)?;
    store_script(state, index, &script, stack_val(state, 3))
}

pub(crate) fn store_script(
    state: &mut LuaState,
    index: u64,
    script: &str,
    fun: Val,
) -> LuaResult<u32> {
    let handler = ScriptHandler::from_str(script)
        .ok_or_else(|| runtime_error(format!("unknown script {script}")))?;
    if !matches!(fun, Val::Function(_) | Val::Nil) {
        return Err(runtime_error("expected script function"));
    }
    let key = {
        let mut sim = sim_mut(state)?;
        if let Some(key) = sim.scripts.get(index, handler) {
            if fun.is_nil() {
                sim.scripts.remove(index, handler);
            }
            key
        } else if fun.is_nil() {
            return Ok(0);
        } else {
            let key = sim.next_script;
            sim.next_script += 1;
            sim.scripts.set(index, handler, key);
            key
        }
    };
    if let Val::Table(t) = registry_table_or_create(state, "frame.scripts") {
        table_set_num(state, t, key as f64, fun);
    }
    Ok(0)
}
fn reg_event(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    let op = String::from_stack(state, 2)?;
    let name = Option::<String>::from_stack(state, 3)?.unwrap_or_default();
    let units: Vec<_> = (4..=(state.top - state.base) as i32)
        .filter_map(|i| Option::<String>::from_stack(state, i).transpose())
        .collect::<LuaResult<_>>()?;
    let mut s = sim_mut(state)?;
    let result = match op.as_str() {
        "callback" => {
            if !crate::event::is_callback_event(&name) {
                return Err(runtime_error("unknown callback event"));
            }
            s.widgets.register_event_listener(index, &name);
            !crate::event::is_restricted_event(&name)
        }
        "all" => {
            s.widgets.register_all_event_listener(index);
            true
        }
        "none" => {
            s.widgets.unregister_all_event_listeners(index);
            true
        }
        "remove" => s.widgets.unregister_event_listener(index, &name),
        "query" => s
            .widgets
            .get(index)
            .is_some_and(|f| f.is_registered_for_event(&name)),
        _ if !crate::event::is_registerable_with_catalog(
            &name,
            &s.profile,
            s.catalog.events.contains(&name),
        ) =>
        {
            return Err(runtime_error(format!("unknown event {name}")));
        }
        _ if crate::event::is_restricted_event(&name) => false,
        "unit" => {
            s.widgets
                .register_unit_event_listener(index, &name, units)
                .0
        }
        _ => s.widgets.register_event_listener(index, &name),
    };
    drop(s);
    state.push(Val::Bool(result));
    Ok(1)
}
fn children(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    let regions = bool::from_stack(state, 2)?;
    let ids = {
        let sim = sim(state)?;
        sim.widgets
            .get(index)
            .unwrap()
            .children
            .iter()
            .copied()
            .filter(|c| {
                !sim.anim_frame_to_group.contains_key(c)
                    && !sim.anim_frame_to_anim.contains_key(c)
                    && sim.widgets.get(*c).is_some_and(|f| {
                        !matches!(
                            f.object_type_name.as_deref(),
                            Some("ControlPoint" | "Font" | "FontFamily")
                        ) && matches!(
                            f.widget_type,
                            WidgetType::Texture | WidgetType::Line | WidgetType::FontString
                        ) == regions
                    })
            })
            .collect::<Vec<_>>()
    };
    for c in &ids {
        let child = reference(state, *c);
        state.push(child);
    }
    Ok(ids.len() as u32)
}
fn rect(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    native::secret_origin::require_geometry_readable(state, index)?;
    let sim = sim(state)?;
    let viewport = sim.viewport;
    let r = crate::layout::apply_scroll_offsets(
        &sim.widgets,
        index,
        crate::layout::compute_frame_rect(&sim.widgets, index, viewport.width, viewport.height),
    );
    let scale = if matches!(stack_val(state, 2), Val::Bool(true)) {
        1.0
    } else {
        sim.widgets
            .get(index)
            .unwrap()
            .effective_scale
            .max(f32::EPSILON)
    };
    drop(sim);
    for v in [r.x, viewport.height - r.y - r.height, r.width, r.height] {
        state.push(Val::Num((v / scale).into()));
    }
    Ok(4)
}
fn anchor(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    let point = Option::<String>::from_stack(state, 2)?;
    let mut s = sim_mut(state)?;
    if let Some(point) = point {
        let point = AnchorPoint::from_str(&point).ok_or_else(|| runtime_error("invalid anchor"))?;
        let target = match stack_val(state, 3) {
            Val::Nil => None,
            Val::Table(t) => Some(id(state, Val::Table(t))?),
            v => val_to_string(state, v).and_then(|n| s.widgets.get_id_by_name(&n)),
        };
        let other = Option::<String>::from_stack(state, 4)?
            .as_deref()
            .and_then(AnchorPoint::from_str)
            .unwrap_or(point);
        let x = Option::<f64>::from_stack(state, 5)?.unwrap_or(0.) as f32;
        let y = Option::<f64>::from_stack(state, 6)?.unwrap_or(0.) as f32;
        if s.widgets.get(index).is_some_and(|f| f.is_protected)
            && target.is_some_and(|t| s.widgets.anchor_chain_reaches_region(t))
        {
            return Err(runtime_error("protected frame cannot anchor to region"));
        }
        if target.is_some_and(|t| s.widgets.would_create_anchor_cycle(index, t)) {
            return Err(runtime_error("anchor cycle"));
        }
        if let Some(relative) = target.or_else(|| s.widgets.get(index)?.parent_id)
            && let Some(relative) = s.widgets.get(relative)
            && relative.inheritable_forbidden_aspects_layout
                & !s.widgets.get(index).unwrap().forbidden_aspects
                != 0
        {
            return Err(runtime_error(
                "anchor would inherit forbidden layout aspects",
            ));
        }
        s.widgets.get_mut_for_anchor_edit(index).unwrap().set_point(
            point,
            target.map(|v| v as usize),
            other,
            x,
            y,
        );
    } else {
        s.widgets
            .get_mut_for_anchor_edit(index)
            .unwrap()
            .clear_all_points();
    }
    s.widgets.mark_anchor_rect_dirty(index);
    Ok(0)
}
fn parent(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    if state.top - state.base > 1 {
        properties::require_aspect_absent(state, index, properties::CHANGE_PARENT, "ChangeParent")?;
        let p = stack_val(state, 2);
        if p.is_nil() {
            sim_mut(state)?.widgets.detach_child(index);
        } else {
            let pid = id(state, p)?;
            let mut host = sim_mut(state)?;
            if host.widgets.get(pid).is_some_and(|p| {
                p.inheritable_forbidden_aspects_parent
                    & !host.widgets.get(index).unwrap().forbidden_aspects
                    != 0
            }) {
                return Err(runtime_error("parent would grant forbidden aspects"));
            }
            host.widgets.add_child(pid, index);
        }
    }
    let pid = sim(state)?.widgets.get(index).and_then(|f| f.parent_id);
    let value = pid.map_or(Val::Nil, |p| reference(state, p));
    state.push(value);
    Ok(1)
}
fn attachment(state: &mut LuaState) -> LuaResult<u32> {
    let owner = id(state, stack_val(state, 1))?;
    let key = String::from_stack(state, 2)?;
    let v = stack_val(state, 3);
    if state.top - state.base == 2 {
        let child = sim(state)?
            .widgets
            .get(owner)
            .and_then(|f| f.children_keys.get(&key).copied());
        let result = child.map_or(Val::Nil, |c| reference(state, c));
        state.push(result);
        return Ok(1);
    }
    let child = if v.is_nil() {
        None
    } else {
        Some(id(state, v)?)
    };
    let mut s = sim_mut(state)?;
    let old_scroll_child = if key == "ScrollChild" {
        s.widgets.get(owner).and_then(|f| f.scroll_child_id)
    } else {
        None
    };
    let f = s
        .widgets
        .get_mut(owner)
        .ok_or_else(|| runtime_error("missing attachment owner"))?;
    match key.as_str() {
        "TooltipOwner" => f.tooltip_owner_id = child,
        "ScrollChild" => f.scroll_child_id = child,
        "StatusBarTexture" => f.statusbar_bar_id = child,
        _ => {}
    }
    if key == "TooltipOwner" {
        s.tooltips.entry(owner).or_default().owner_id = child;
        return Ok(0);
    }
    if let Some(c) = child {
        f.children_keys.insert(key.clone(), c);
        s.widgets.add_child(owner, c);
    } else {
        f.children_keys.remove(&key);
    }
    if key == "ScrollChild" {
        if let Some(old) = old_scroll_child.filter(|&old| Some(old) != child) {
            s.widgets.sync_scroll_child_subtree(old);
        }
        if let Some(c) = child {
            s.widgets.sync_scroll_child_subtree(c);
        }
    }
    Ok(0)
}
fn set_focus(state: &mut LuaState) -> LuaResult<u32> {
    properties::guard(state)?;
    let index = id(state, stack_val(state, 1))?;
    let focus = bool::from_stack(state, 2)?;
    crate::input_dispatch::set_focus(state, index, focus)?;
    Ok(0)
}
fn backdrop_method(state: &mut LuaState) -> LuaResult<u32> {
    let index = super::methods::frame_id_from_stack(state, 1)?;
    let op = String::from_stack(state, 2)?;
    match op.as_str() {
        "set" => {
            let val = stack_val(state, 3);
            if val.is_nil() {
                let mut s = sim_mut(state)?;
                if let Some(f) = s.widgets.get_mut_visual(index) {
                    f.backdrop.enabled = false;
                    f.backdrop.bg_file = None;
                    f.backdrop.edge_file = None;
                }
                return Ok(0);
            }
            let str_field = |state: &mut LuaState, tbl: Val, key: &str| -> Option<String> {
                let v = table_get(state, tbl, key);
                match v {
                    Val::Str(_) => val_to_string(state, v).filter(|s| !s.is_empty()),
                    Val::Num(n) => Some(format!("filedataid:{}", n as i64)),
                    _ => None,
                }
            };
            let num_field = |state: &mut LuaState, tbl: Val, key: &str| -> Option<f32> {
                match table_get(state, tbl, key) {
                    Val::Num(n) if n.is_finite() => Some(n as f32),
                    _ => None,
                }
            };
            let bool_field = |state: &mut LuaState, tbl: Val, key: &str, default: bool| -> bool {
                match table_get(state, tbl, key) {
                    Val::Bool(b) => b,
                    Val::Nil => default,
                    _ => true,
                }
            };
            let bg_file = str_field(state, val, "bgFile");
            let edge_file = str_field(state, val, "edgeFile");
            let edge_size = num_field(state, val, "edgeSize").unwrap_or(if edge_file.is_some() {
                16.0
            } else {
                0.0
            });
            let tile = bool_field(state, val, "tile", false);
            let tile_size = num_field(state, val, "tileSize").unwrap_or(0.0);
            let tile_edge = bool_field(state, val, "tileEdge", true);
            let insets_tbl = table_get(state, val, "insets");
            let inset_sides = if matches!(insets_tbl, Val::Table(_)) {
                (
                    num_field(state, insets_tbl, "left").unwrap_or(0.0),
                    num_field(state, insets_tbl, "right").unwrap_or(0.0),
                    num_field(state, insets_tbl, "top").unwrap_or(0.0),
                    num_field(state, insets_tbl, "bottom").unwrap_or(0.0),
                )
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            let mut s = sim_mut(state)?;
            if let Some(f) = s.widgets.get_mut_visual(index) {
                f.backdrop.enabled = bg_file.is_some() || edge_file.is_some();
                f.backdrop.bg_file = bg_file;
                f.backdrop.edge_file = edge_file;
                f.backdrop.edge_size = edge_size;
                f.backdrop.tile = tile;
                f.backdrop.tile_size = tile_size;
                f.backdrop.tile_edge = tile_edge;
                f.backdrop.inset_sides = inset_sides;
                f.backdrop.insets = inset_sides.0;
                if f.backdrop.bg_color == crate::widget::Color::default() {
                    f.backdrop.bg_color = crate::widget::Color::new(1.0, 1.0, 1.0, 1.0);
                }
                if f.backdrop.border_color == crate::widget::Color::default() {
                    f.backdrop.border_color = crate::widget::Color::new(1.0, 1.0, 1.0, 1.0);
                }
            }
        }
        "color" | "border" => {
            let r = Option::<f64>::from_stack(state, 3)?.unwrap_or(1.0) as f32;
            let g = Option::<f64>::from_stack(state, 4)?.unwrap_or(1.0) as f32;
            let b = Option::<f64>::from_stack(state, 5)?.unwrap_or(1.0) as f32;
            let a = Option::<f64>::from_stack(state, 6)?.unwrap_or(1.0) as f32;
            let color = crate::widget::Color::new(r, g, b, a);
            let mut s = sim_mut(state)?;
            if let Some(f) = s.widgets.get_mut_visual(index) {
                if op == "color" {
                    f.backdrop.bg_color = color;
                } else {
                    f.backdrop.border_color = color;
                }
            }
        }
        _ => {}
    }
    Ok(0)
}
pub(crate) fn install(lua: &mut Lua) -> LuaResult<()> {
    let host = lua.create_table();
    registry_set(
        lua.state_mut(),
        "engine.frame.host",
        Val::Table(host.gc_ref()),
    );
    for (name, fun) in [
        ("focus", set_focus as RustFn),
        ("attribute", attributes::method as RustFn),
        ("html", super::simple_html::method as RustFn),
        ("tooltip", super::tooltip::method as RustFn),
        ("attach", attachment as RustFn),
        ("animation", super::animation_runtime::method as RustFn),
        ("native", native::register as RustFn),
        ("copyMethods", super::methods::copy_plain_entries as RustFn),
        ("create", create as RustFn),
        ("isPublicObject", |s| {
            let value = stack_val(s, 1);
            let canonical = id(s, value)
                .ok()
                .is_some_and(|index| reference(s, index) == value);
            s.push(Val::Bool(canonical));
            Ok(1)
        }),
        ("bind", set_script),
        ("checkScriptBinding", properties::check_script_binding),
        ("getForbiddenAspects", properties::get_forbidden_aspects),
        (
            "getInheritableForbiddenAspects",
            properties::inheritable_aspects,
        ),
        ("layoutScriptAllowed", properties::layout_script_allowed),
        ("addForbiddenAspects", properties::add_forbidden_aspects),
        ("addSecretAspect", properties::add_secret_aspect),
        ("hasSecretAspect", properties::has_secret_aspect),
        ("events", reg_event),
        ("children", children),
        ("rect", rect),
        ("anchor", anchor),
        ("parent", parent),
        ("property", properties::property),
        ("mouseOver", properties::mouse_over),
        ("point", properties::get_point),
        ("visible", properties::visibility),
        ("backdrop", backdrop_method),
        ("guard", properties::guard),
    ] {
        bridge::table_set_rust_fn(lua.state_mut(), host.gc_ref(), name, fun)?;
    }
    let has_aspects = sim(lua.state_mut())?
        .profile
        .source_family
        .is_mainline_family();
    table_set(
        lua.state_mut(),
        Val::Table(host.gc_ref()),
        "hasForbiddenAspects",
        Val::Bool(has_aspects),
    );
    let boot = lua.load_bytes(
        include_bytes!(concat!(env!("OUT_DIR"), "/frame.luac")),
        "@engine/frame.lua",
    )?;
    let result = lua.call_function(&boot, &[Val::Table(host.gc_ref())])?;
    registry_set(lua.state_mut(), "engine.frame.host", Val::Nil);
    registry_set(lua.state_mut(), "frame.metatables", result[0]);
    registry_set(lua.state_mut(), "frame.xml", result[1]);
    Ok(())
}
