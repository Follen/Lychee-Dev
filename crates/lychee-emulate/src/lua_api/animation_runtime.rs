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
mod line;
mod transforms;
use crate::widget::WidgetRegistry;
pub(super) use transforms::TargetPlayback;
mod path_runtime;
mod vertex_color;

fn resolve_anim_target_id(widgets: &WidgetRegistry, owner: u64, key: Option<&str>) -> Option<u64> {
    match key {
        None => Some(owner),
        Some(key) => key.split('.').try_fold(owner, |id, member| {
            widgets.get(id)?.children_keys.get(member).copied()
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
            let a = group.animations.get(*i)?;
            a.target_frame_id.or_else(|| {
                resolve_anim_target_id(&s.widgets, group.owner_frame_id, a.child_key.as_deref())
            })
        });
        drop(s);
        return target
            .map(|id| frame::reference(state, id))
            .into_stack(state);
    }
    if op == "SetTarget" {
        let target_id = if matches!(value, Val::Nil) {
            None
        } else {
            Some(frame::id(state, value)?)
        };
        let mut s = sim_mut(state)?;
        if let Some((g, i)) = s.anim_frame_to_anim.get(&id).copied()
            && let Some(group) = s.animation_groups.get_mut(&g)
            && let Some(a) = group.animations.get_mut(i)
        {
            a.target_frame_id = target_id;
        }
        return Ok(0);
    }
    if op == "SetTargetKey" || op == "SetChildKey" {
        let key = Option::<String>::from_stack(state, 3)?;
        let mut s = sim_mut(state)?;
        if let Some((g, i)) = s.anim_frame_to_anim.get(&id).copied()
            && let Some(group) = s.animation_groups.get_mut(&g)
            && let Some(a) = group.animations.get_mut(i)
        {
            a.child_key = key;
            a.target_frame_id = None;
        }
        return Ok(0);
    }
    if op == "GetTargetKey" || op == "GetChildKey" {
        let key = {
            let s = sim(state)?;
            s.anim_frame_to_anim
                .get(&id)
                .and_then(|(g, i)| s.animation_groups.get(g)?.animations.get(*i))
                .and_then(|a| a.child_key.clone())
        };
        return key.into_stack(state);
    }
    let number = if matches!(
        op.as_str(),
        "SetOrder"
            | "SetDuration"
            | "SetStartDelay"
            | "SetEndDelay"
            | "SetFromAlpha"
            | "SetToAlpha"
            | "SetFromPercent"
            | "SetToPercent"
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
            "SetFromPercent" => {
                a.from_percent = number.min(1.);
                Val::Nil
            }
            "GetFromPercent" => Val::Num(a.from_percent),
            "SetToPercent" => {
                a.to_percent = number.min(1.);
                Val::Nil
            }
            "GetToPercent" => Val::Num(a.to_percent),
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
                    g.reverse = false;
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
    if callback == Some("OnPlay") {
        advance_group(state, id, 0.)?;
    }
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
    for (target, playback) in std::mem::take(&mut group.targets) {
        playback.restore(&mut s.widgets, target, false);
    }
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
        .iter()
        .filter_map(|(&id, g)| (g.playing || g.pending_finish).then_some(id))
        .collect::<Vec<_>>();
    for id in ids {
        advance_group(state, id, dt)?;
    }
    Ok(())
}
fn advance_group(state: &mut LuaState, id: u64, dt: f64) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let super::SimState {
        animation_groups,
        widgets,
        viewport,
        ..
    } = &mut *s;
    let group = animation_groups.get_mut(&id).unwrap();
    if !group.playing && !group.pending_finish {
        return Ok(());
    }
    let mut orders = BTreeMap::<u32, (f64, Vec<usize>)>::new();
    for (index, animation) in group.animations.iter().enumerate() {
        let (duration, indices) = orders.entry(animation.order).or_default();
        *duration = duration.max(animation.total_time());
        indices.push(index);
    }
    let duration = orders.values().map(|(length, _)| length).sum::<f64>();
    let distance = dt * group.speed_multiplier;
    let moved = if group.reverse {
        group.elapsed - distance
    } else {
        group.elapsed + distance
    };
    let at_edge = duration == 0.
        || distance > 0.
            && if group.reverse {
                moved <= 0.
            } else {
                moved >= duration
            };
    let finished =
        group.pending_finish || at_edge && (group.looping == LoopType::None || duration == 0.);
    if finished {
        group.elapsed = if group.reverse { 0. } else { duration };
        group.playing = false;
        group.paused = false;
        group.pending_finish = false;
        group.done = true;
    } else if at_edge && group.looping == LoopType::Bounce {
        let phase = (if group.reverse { -moved } else { moved }).rem_euclid(2. * duration);
        group.reverse = phase >= duration;
        group.elapsed = duration - (phase - duration).abs();
    } else if at_edge {
        group.elapsed = moved.rem_euclid(duration);
    } else {
        group.elapsed = moved;
    }
    for playback in group.targets.values_mut() {
        playback.begin_sample();
    }
    let mut order_start = 0.;
    for (order_duration, indices) in orders.into_values() {
        for index in indices {
            let a = &mut group.animations[index];
            let time = group.elapsed - order_start - a.start_delay;
            a.elapsed = time.clamp(0., a.duration);
            if time < 0.
                || a.anim_type == AnimationType::Animation
                || (finished && !(group.set_to_final_alpha && a.anim_type == AnimationType::Alpha))
            {
                continue;
            }
            let Some(id) = a.target_frame_id.or_else(|| {
                resolve_anim_target_id(widgets, group.owner_frame_id, a.child_key.as_deref())
            }) else {
                continue;
            };
            let Some(frame) = widgets.get(id) else {
                continue;
            };
            let progress = if a.duration == 0. {
                1.
            } else {
                a.elapsed / a.duration
            };
            group.targets.entry(id).or_default().sample(
                a,
                smooth_progress(progress, &a.smoothing),
                frame,
                widgets,
                *viewport,
            );
        }
        order_start += order_duration;
    }
    if finished {
        for (id, playback) in group.targets.drain() {
            playback.restore(widgets, id, group.set_to_final_alpha);
        }
    } else {
        for (id, playback) in &group.targets {
            playback.apply(widgets, *id);
        }
    }
    let mut done = Vec::new();
    if finished {
        done.extend(
            s.anim_frame_to_anim
                .iter()
                .filter_map(|(frame, (group, index))| (*group == id).then_some((*index, *frame))),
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
    Ok(())
}

fn smooth_progress(progress: f64, smoothing: &str) -> f64 {
    match smoothing {
        "IN" => progress * progress,
        "OUT" => 1.0 - (1.0 - progress).powi(2),
        "IN_OUT" if progress < 0.5 => 2.0 * progress * progress,
        "IN_OUT" => 1.0 - 2.0 * (1.0 - progress).powi(2),
        _ => progress,
    }
}
