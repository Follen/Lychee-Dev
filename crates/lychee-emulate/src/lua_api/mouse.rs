// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/iced_app/mouse.rs, GPL-3.0-only).
use super::{SimState, frame, methods::create_string, sim, sim_mut};
use crate::{
    HostInputEvent, MouseButton, UiPoint,
    widget::{Frame, WidgetType},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct PointerState {
    hover: Option<u64>,
    pressed: BTreeMap<MouseButton, (u64, UiPoint)>,
    drag: Option<(MouseButton, u64)>,
}

pub(super) fn hit(s: &SimState, point: UiPoint, eligible: impl Fn(&Frame) -> bool) -> Option<u64> {
    let rect = |id| {
        if !s.widgets.is_rect_dirty(id)
            && let Some(rect) = s.widgets.get(id).and_then(|f| f.layout_rect)
        {
            return rect;
        }
        crate::layout_v2::compute_frame_rect(&s.widgets, id, s.viewport.width, s.viewport.height)
    };
    s.widgets
        .iter_ids()
        .filter(|&id| {
            let Some(f) = s.widgets.get(id) else {
                return false;
            };
            if !eligible(f)
                || f.forbidden
                || f.is_fully_locked_down()
                || !s.widgets.is_ancestor_visible(id)
            {
                return false;
            }
            let mut region = rect(id);
            let (left, right, top, bottom) = f.hit_rect_insets;
            region.x += left;
            region.y += top;
            region.width -= left + right;
            region.height -= top + bottom;
            if !region.contains(point) {
                return false;
            }
            let mut parent = f.parent_id;
            while let Some(id) = parent {
                let Some(f) = s.widgets.get(id) else {
                    return false;
                };
                if f.clips_children && !rect(id).contains(point) {
                    return false;
                }
                parent = f.parent_id;
            }
            true
        })
        .max_by_key(|&id| {
            let f = s.widgets.get(id).unwrap();
            (
                f.frame_strata as u8,
                s.raised_frame_level(id),
                f.frame_level,
                f.raise_order,
                id,
            )
        })
}

fn refresh_hover(state: &mut LuaState, p: UiPoint) -> LuaResult<Option<u64>> {
    let target = hit(&*sim(state)?, p, |f| f.mouse_motion_enabled);
    let old = std::mem::replace(&mut sim_mut(state)?.pointer.hover, target);
    if old != target {
        if let Some(id) = old {
            frame::fire(state, id, "OnLeave", &[Val::Bool(true)])?;
        }
        if let Some(id) = target {
            frame::fire(state, id, "OnEnter", &[Val::Bool(true)])?;
        }
    }
    Ok(target)
}

fn click(state: &mut LuaState, id: u64, button: MouseButton, down: bool) -> LuaResult<()> {
    let name = button.wow_name();
    let registered = sim(state)?.widgets.get(id).is_some_and(|f| {
        if f.registered_click_buttons.is_empty() {
            return matches!(f.widget_type, WidgetType::Button | WidgetType::CheckButton)
                && button == MouseButton::Left
                && !down;
        }
        if !matches!(f.widget_type, WidgetType::Button | WidgetType::CheckButton) {
            return false;
        }
        let edge = if down { "Down" } else { "Up" };
        let specific = format!("{name}{edge}");
        let any = format!("Any{edge}");
        f.registered_click_buttons
            .iter()
            .any(|v| v.eq_ignore_ascii_case(&specific) || v.eq_ignore_ascii_case(&any))
    });
    if registered {
        let object = frame::reference(state, id);
        let invoke = super::methods::registry_get(state, "frame.xml");
        let call = create_string(state, "call");
        let click = create_string(state, "Click");
        let name = create_string(state, name);
        super::methods::call_function_state(
            state,
            invoke,
            &[call, object, click, name, Val::Bool(down)],
        )?;
    }
    Ok(())
}

fn button_edge(
    state: &mut LuaState,
    p: UiPoint,
    button: MouseButton,
    down: bool,
) -> LuaResult<bool> {
    let target = hit(&*sim(state)?, p, |f| {
        (f.mouse_enabled || f.widget_type == WidgetType::EditBox)
            && !f
                .pass_through_buttons
                .iter()
                .any(|b| b.eq_ignore_ascii_case(button.wow_name()))
    });
    let value = create_string(state, button.wow_name());
    if down {
        if let Some(id) = target {
            sim_mut(state)?.pointer.pressed.insert(button, (id, p));
            frame::fire(state, id, "OnMouseDown", &[value])?;
            click(state, id, button, true)?;
        }
    } else {
        let pressed = sim_mut(state)?.pointer.pressed.remove(&button);
        let drag = sim(state)?.pointer.drag.filter(|(b, _)| *b == button);
        if let Some((_, id)) = drag {
            sim_mut(state)?.pointer.drag = None;
            frame::fire(state, id, "OnDragStop", &[value])?;
        }
        if let Some((id, _)) = pressed {
            frame::fire(state, id, "OnMouseUp", &[value])?;
            if Some(id) == target && drag.is_none() {
                click(state, id, button, false)?;
            }
        }
    }
    Ok(target.is_some())
}

pub(super) fn dispatch(state: &mut LuaState, event: &HostInputEvent) -> LuaResult<Option<bool>> {
    use HostInputEvent::*;
    let (x, y) = match *event {
        MouseMove { x, y }
        | MouseDown { x, y, .. }
        | MouseUp { x, y, .. }
        | MouseClick { x, y, .. }
        | MouseWheel { x, y, .. } => (x, y),
        FocusLost => {
            let old = std::mem::take(&mut sim_mut(state)?.pointer);
            if let Some(id) = old.hover {
                frame::fire(state, id, "OnLeave", &[Val::Bool(true)])?;
            }
            if let Some((b, id)) = old.drag {
                let arg = create_string(state, b.wow_name());
                frame::fire(state, id, "OnDragStop", &[arg])?;
            }
            return Ok(None);
        }
        _ => return Ok(None),
    };
    let p = UiPoint { x, y };
    let hover = refresh_hover(state, p)?;
    let handled = match *event {
        MouseDown { button, .. } => button_edge(state, p, button, true)?,
        MouseUp { button, .. } => button_edge(state, p, button, false)?,
        MouseClick { button, .. } => {
            button_edge(state, p, button, true)?;
            button_edge(state, p, button, false)?
        }
        MouseWheel { delta, .. } => {
            let id = hit(&*sim(state)?, p, |f| f.mouse_wheel_enabled);
            if let Some(id) = id {
                frame::fire(state, id, "OnMouseWheel", &[Val::Num(delta.into())])?;
            }
            id.is_some()
        }
        MouseMove { .. } => {
            let drag = {
                let s = sim(state)?;
                s.pointer.pressed.iter().find_map(|(button, (id, start))| {
                    let f = s.widgets.get(*id)?;
                    (s.pointer.drag.is_none()
                        && (p.x - start.x).hypot(p.y - start.y) >= 4.
                        && f.registered_drag_buttons
                            .iter()
                            .any(|k| k.eq_ignore_ascii_case(button.wow_name())))
                    .then_some((*button, *id))
                })
            };
            if let Some((button, id)) = drag {
                sim_mut(state)?.pointer.drag = drag;
                let arg = create_string(state, button.wow_name());
                frame::fire(state, id, "OnDragStart", &[arg])?;
            }
            hover.is_some()
        }
        _ => unreachable!(),
    };
    Ok(Some(handled))
}
