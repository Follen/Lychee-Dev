// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/animations/runtime.rs, GPL-3.0-only).
use super::{
    animation::{AnimationType, LoopType},
    frame,
    methods::{create_string, val_to_string},
    sim, sim_mut,
};
use crate::bridge::{FromStack, IntoStack, stack_val};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::collections::BTreeMap;
mod flipbook;
mod path_runtime;
mod vertex_color;

fn resolve_anim_target_id(sim: &super::SimState, owner: u64, key: Option<&str>) -> Option<u64> {
    match key {
        None => Some(owner),
        Some(key) => key.split('.').try_fold(owner, |id, member| {
            sim.widgets.get(id)?.children_keys.get(member).copied()
        }),
    }
}

pub(crate) fn method(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame::id(state, stack_val(state, 1))?;
    let op = String::from_stack(state, 2)?;
    let value = stack_val(state, 3);
    if op == "GetAnimationGroups" || op == "GetAnimations" {
        let s = sim(state)?;
        let mut ids = if op == "GetAnimationGroups" {
            s.animation_groups
                .iter()
                .filter_map(|(&k, g)| (g.owner_frame_id == id).then_some(k))
                .collect::<Vec<_>>()
        } else {
            s.anim_frame_to_anim
                .iter()
                .filter_map(|(&k, &(g, _))| (g == id).then_some(k))
                .collect()
        };
        drop(s);
        ids.sort_unstable();
        for &id in &ids {
            let o = frame::reference(state, id);
            state.push(o);
        }
        return Ok(ids.len() as u32);
    }
    if op == "GetTarget" {
        let s = sim(state)?;
        let target = s.anim_frame_to_anim.get(&id).and_then(|(g, i)| {
            let group = s.animation_groups.get(g)?;
            resolve_anim_target_id(
                &s,
                group.owner_frame_id,
                group.animations.get(*i)?.child_key.as_deref(),
            )
        });
        drop(s);
        return target
            .map(|id| frame::reference(state, id))
            .into_stack(state);
    }
    let number = if matches!(
        op.as_str(),
        "SetOrder"
            | "SetDuration"
            | "SetStartDelay"
            | "SetEndDelay"
            | "SetFromAlpha"
            | "SetToAlpha"
            | "SetSpeedMultiplier"
    ) {
        let n = f64::from_stack(state, 3)?;
        if !n.is_finite() {
            return Err(runtime_error("invalid animation value"));
        }
        n.max(0.)
    } else {
        0.
    };
    if op == "Stop" {
        stop(state, id)?;
        return Ok(0);
    }
    let mut s = sim_mut(state)?;
    let mut callback = None;
    let v = if let Some((g, i)) = s.anim_frame_to_anim.get(&id).copied() {
        let group = s.animation_groups.get_mut(&g).unwrap();
        let a = &mut group.animations[i];
        match op.as_str() {
            "GetParent" | "GetRegionParent" => {
                let target = if op == "GetParent" {
                    g
                } else {
                    group.owner_frame_id
                };
                drop(s);
                return frame::reference(state, target).into_stack(state);
            }
            "SetDuration" => {
                a.duration = number;
                Val::Nil
            }
            "GetDuration" => Val::Num(a.duration),
            "SetStartDelay" => {
                a.start_delay = number;
                Val::Nil
            }
            "GetStartDelay" => Val::Num(a.start_delay),
            "SetEndDelay" => {
                a.end_delay = number;
                Val::Nil
            }
            "GetEndDelay" => Val::Num(a.end_delay),
            "SetOrder" => {
                a.order = number as u32;
                Val::Nil
            }
            "GetOrder" => Val::Num(a.order.into()),
            "SetFromAlpha" => {
                a.from_alpha = number;
                Val::Nil
            }
            "GetFromAlpha" => Val::Num(a.from_alpha),
            "SetToAlpha" => {
                a.to_alpha = number;
                Val::Nil
            }
            "GetToAlpha" => Val::Num(a.to_alpha),
            "SetSmoothing" => {
                a.smoothing = String::from_stack(state, 3)?;
                Val::Nil
            }
            "GetSmoothing" => {
                let v = a.smoothing.clone();
                drop(s);
                return v.into_stack(state);
            }
            "GetElapsed" => Val::Num(a.elapsed),
            "GetProgress" => Val::Num(if a.duration > 0. {
                a.elapsed / a.duration
            } else {
                0.
            }),
            _ => return Err(runtime_error("unknown animation method")),
        }
    } else {
        let g = s
            .animation_groups
            .get_mut(&id)
            .ok_or_else(|| runtime_error("expected animation group"))?;
        match op.as_str() {
            "Play" => {
                if !g.playing && !g.paused {
                    g.elapsed = 0.;
                    g.saved_alphas.clear();
                }
                g.playing = true;
                g.paused = false;
                g.done = false;
                callback = Some("OnPlay");
                Val::Nil
            }
            "Finish" => {
                g.pending_finish = true;
                Val::Nil
            }
            "Pause" => {
                callback = Some("OnPause");
                g.paused = true;
                g.playing = false;
                Val::Nil
            }
            "IsPlaying" => Val::Bool(g.playing),
            "IsPaused" => Val::Bool(g.paused),
            "IsDone" => Val::Bool(g.done),
            "SetLooping" => {
                g.looping = LoopType::parse(&val_to_string(state, value).unwrap_or_default());
                Val::Nil
            }
            "GetLooping" => {
                let name = match g.looping {
                    LoopType::None => "NONE",
                    LoopType::Repeat => "REPEAT",
                    LoopType::Bounce => "BOUNCE",
                };
                drop(s);
                return create_string(state, name).into_stack(state);
            }
            "SetToFinalAlpha" => {
                g.set_to_final_alpha = bool::from_stack(state, 3)?;
                Val::Nil
            }
            "GetToFinalAlpha" => Val::Bool(g.set_to_final_alpha),
            "GetDuration" => Val::Num(g.total_duration()),
            "GetElapsed" => Val::Num(g.elapsed),
            "GetProgress" => Val::Num(if g.total_duration() > 0. {
                g.elapsed / g.total_duration()
            } else {
                0.
            }),
            "SetSpeedMultiplier" => {
                g.speed_multiplier = number;
                Val::Nil
            }
            "GetSpeedMultiplier" => Val::Num(g.speed_multiplier),
            _ => return Err(runtime_error("unknown animation group method")),
        }
    };
    drop(s);
    if let Some(script) = callback {
        frame::fire(state, id, script, &[])?;
    }
    if v.is_nil() {
        Ok(0)
    } else {
        v.into_stack(state)
    }
}
fn stop(state: &mut LuaState, id: u64) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let group = s
        .animation_groups
        .get_mut(&id)
        .ok_or_else(|| runtime_error("unknown animation group"))?;
    if !group.playing && !group.paused && !group.pending_finish {
        return Ok(());
    }
    group.playing = false;
    group.paused = false;
    group.pending_finish = false;
    group.done = false;
    group.elapsed = 0.;
    for a in &mut group.animations {
        a.elapsed = 0.;
    }
    let alphas = std::mem::take(&mut group.saved_alphas);
    for (id, alpha) in alphas {
        if let Some(f) = s.widgets.get_mut(id) {
            f.alpha = alpha;
            let p = f.parent_id;
            let inherited = p
                .and_then(|p| s.widgets.get(p))
                .map_or(1., |f| f.effective_alpha);
            s.widgets.propagate_effective_alpha(id, inherited);
        }
    }
    vertex_color::restore_group_vertex_colors(&mut s, id);
    path_runtime::restore_group_motion_offsets(&mut s, id);
    drop(s);
    frame::fire(state, id, "OnStop", &[])
}

pub(crate) fn stop_owner(state: &mut LuaState, owner: u64) -> LuaResult<()> {
    let groups = sim(state)?
        .animation_groups
        .iter()
        .filter_map(|(&id, g)| (g.owner_frame_id == owner).then_some(id))
        .collect::<Vec<_>>();
    for id in groups {
        stop(state, id)?;
    }
    Ok(())
}

pub(crate) fn advance(state: &mut LuaState, dt: f64) -> LuaResult<()> {
    let ids = sim(state)?
        .animation_groups
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for id in ids {
        let mut s = sim_mut(state)?;
        let super::SimState {
            animation_groups,
            widgets,
            ..
        } = &mut *s;
        let group = animation_groups.get_mut(&id).unwrap();
        if !group.playing && !group.pending_finish {
            continue;
        }
        let duration = group.total_duration();
        let distance = dt * group.speed_multiplier;
        let moved = if group.reverse {
            group.elapsed - distance
        } else {
            group.elapsed + distance
        };
        let at_edge = duration == 0. || moved >= duration || moved < 0.;
        let finished =
            group.pending_finish || at_edge && (group.looping == LoopType::None || duration == 0.);
        if finished {
            group.elapsed = if group.reverse { 0. } else { duration };
            group.playing = false;
            group.paused = false;
            group.pending_finish = false;
            group.done = true;
        } else if at_edge && group.looping == LoopType::Bounce {
            let phase = moved.rem_euclid(2. * duration);
            group.reverse = (phase >= duration) != group.reverse;
            group.elapsed = duration - (phase - duration).abs();
        } else {
            group.elapsed = moved.rem_euclid(duration);
        }
        let mut offsets = BTreeMap::<u32, f64>::new();
        for a in &group.animations {
            let order = offsets.entry(a.order).or_default();
            *order = order.max(a.total_time());
        }
        let mut total = 0.;
        for offset in offsets.values_mut() {
            let duration = *offset;
            *offset = total;
            total += duration;
        }
        let owner = group.owner_frame_id;
        for a in &mut group.animations {
            let time = group.elapsed - offsets[&a.order] - a.start_delay;
            a.elapsed = time.clamp(0., a.duration);
            if a.anim_type == AnimationType::Alpha && time >= 0. {
                let target = a
                    .child_key
                    .as_ref()
                    .and_then(|key| widgets.get(owner)?.children_keys.get(key).copied())
                    .unwrap_or(owner);
                if let Some(f) = widgets.get_mut(target) {
                    let old = *group.saved_alphas.entry(target).or_insert(f.alpha);
                    let fraction = if a.duration == 0. {
                        1.
                    } else {
                        vertex_color::animation_progress(a, time + a.start_delay)
                    };
                    f.alpha = if finished && !group.set_to_final_alpha {
                        old
                    } else {
                        (a.from_alpha + (a.to_alpha - a.from_alpha) * fraction) as f32
                    };
                    let parent = f.parent_id;
                    let inherited = parent
                        .and_then(|p| widgets.get(p))
                        .map_or(1., |p| p.effective_alpha);
                    widgets.propagate_effective_alpha(target, inherited);
                }
            }
        }
        flipbook::apply_group_flipbook_state(&mut s, id);
        vertex_color::apply_group_vertex_color_state(&mut s, id);
        path_runtime::apply_group_motion_state(&mut s, id);
        let mut done = Vec::new();
        if finished {
            done.extend(
                s.anim_frame_to_anim
                    .iter()
                    .filter_map(|(frame, (group, index))| {
                        (*group == id).then_some((*index, *frame))
                    }),
            );
            done.sort_unstable();
        }
        drop(s);
        for (_, child) in done {
            frame::fire(state, child, "OnFinished", &[])?;
        }
        if finished {
            frame::fire(state, id, "OnFinished", &[])?;
        } else if at_edge {
            frame::fire(state, id, "OnLoop", &[])?;
        }
    }
    Ok(())
}
