// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/iced_app/mouse.rs, GPL-3.0-only).
use super::HitGrid;
use crate::lua_api::{
    SimState, frame,
    methods::{self, create_string},
    sim, sim_mut,
};
use crate::scene_emit::{edit_caret, edit_content, enabled, screen_rect};
use crate::{
    HostInputEvent, MouseButton, UiPoint,
    widget::{Frame, WidgetType},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct PointerState {
    pub(super) hover: Option<u64>,
    pub(super) slider: Option<u64>,
    position: Option<UiPoint>,
    last_click: Option<(u64, MouseButton, u64, UiPoint)>,
    pressed: BTreeMap<MouseButton, (u64, UiPoint)>,
    drag: Option<(MouseButton, u64)>,
}

impl SimState {
    pub(crate) fn cursor_position(&self) -> (f64, f64) {
        self.pointer.position.map_or((0., 0.), |p| {
            (p.x.into(), (self.viewport.height - p.y).into())
        })
    }
    pub(crate) fn hovered_frame(&self) -> Option<u64> {
        self.pointer.hover
    }
    pub(crate) fn is_hovered(&self, id: u64) -> bool {
        self.pointer.hover == Some(id)
    }
    pub(crate) fn is_pressed(&self, id: u64) -> bool {
        self.pointer
            .pressed
            .values()
            .any(|&(pressed, _)| pressed == id)
    }
}

fn hit(s: &SimState, grid: &HitGrid, p: UiPoint, eligible: impl Fn(&Frame) -> bool) -> Option<u64> {
    grid.pick(p, |r| s.widgets.get(r.frame_id).is_some_and(&eligible))
}

fn place_caret(state: &mut LuaState, id: u64, p: UiPoint) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let f = s.widgets.get(id).unwrap();
    let text = f.text.as_deref().unwrap_or_default();
    let rect = edit_content(f, screen_rect(&s, f));
    // Binary-search insertion boundaries on the line under the pointer.
    let caret = |pos| edit_caret(&s, f, rect, text, pos);
    let (mut lo, mut hi) = (0, text.chars().count());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let a = caret(mid);
        let b = caret(mid + 1);
        let trailing = if !f.editbox_multi_line {
            p.x >= (a.x + b.x) * 0.5
        } else if a.y != b.y {
            p.y >= b.y
        } else {
            p.y >= a.y + a.height || (p.y >= a.y && p.x >= (a.x + b.x) * 0.5)
        };
        if trailing { lo = mid + 1 } else { hi = mid }
    }
    let f = s.widgets.get_mut(id).unwrap();
    f.editbox_cursor_pos = lo as i32;
    f.editbox_highlight_range = None;
    drop(s);
    super::set_focus(state, id, true)
}
fn slide(state: &mut LuaState, id: u64, p: UiPoint) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let f = s.widgets.get(id).unwrap();
    let r = screen_rect(&s, f);
    let thumb = f
        .children_keys
        .get("ThumbTexture")
        .and_then(|i| s.widgets.get(*i))
        .map(|t| screen_rect(&s, t))
        .unwrap_or_default();
    let (pos, extent, handle) = if f.slider_orientation == "VERTICAL" {
        (p.y - r.y, r.height, thumb.height)
    } else {
        (p.x - r.x, r.width, thumb.width)
    };
    let fraction = ((pos - handle * 0.5) / (extent - handle).max(1.)).clamp(0., 1.) as f64;
    let mut value = f.slider_min + fraction * (f.slider_max - f.slider_min);
    if f.slider_obey_step_on_drag && f.slider_step > 0. {
        value = f.slider_min + ((value - f.slider_min) / f.slider_step).round() * f.slider_step;
    }
    value = value.max(f.slider_min).min(f.slider_max);
    if value == f.slider_value {
        return Ok(());
    }
    s.widgets.get_mut_visual(id).unwrap().slider_value = value;
    s.widgets.mark_rect_dirty(id);
    drop(s);
    frame::fire(
        state,
        id,
        "OnValueChanged",
        &[Val::Num(value), Val::Bool(true)],
    )
}
fn move_frame(s: &mut SimState, from: UiPoint, to: UiPoint) {
    if let Some(id) = s.active_drag_frame
        && let Some(f) = s.widgets.get_mut_for_anchor_edit(id)
        && f.is_moving
    {
        let k = f.effective_scale.max(f32::EPSILON);
        for a in &mut f.anchors {
            a.x_offset += (to.x - from.x) / k;
            a.y_offset -= (to.y - from.y) / k;
        }
        s.widgets.mark_anchor_rect_dirty(id);
    }
}
fn refresh_hover(state: &mut LuaState, grid: &HitGrid, p: UiPoint) -> LuaResult<Option<u64>> {
    let target = hit(&*sim(state)?, grid, p, |f| f.mouse_motion_enabled);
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
        let invoke = methods::registry_get(state, "frame.xml");
        let call = create_string(state, "call");
        let click = create_string(state, "Click");
        let name = create_string(state, name);
        methods::call_function_state(state, invoke, &[call, object, click, name, Val::Bool(down)])?;
    }
    Ok(())
}

fn button_edge(
    state: &mut LuaState,
    grid: &HitGrid,
    p: UiPoint,
    button: MouseButton,
    down: bool,
) -> LuaResult<bool> {
    let target = hit(&*sim(state)?, grid, p, |f| {
        f.mouse_enabled
            && !f
                .pass_through_buttons
                .iter()
                .any(|b| b.eq_ignore_ascii_case(button.wow_name()))
    });
    let released_capture = sim(state)?.pointer.pressed.contains_key(&button);
    let value = create_string(state, button.wow_name());
    if down {
        if let Some(id) = target {
            sim_mut(state)?.pointer.pressed.insert(button, (id, p));
            let kind = sim(state)?.widgets.get(id).unwrap().widget_type;
            if button == MouseButton::Left {
                if kind == WidgetType::EditBox {
                    place_caret(state, id, p)?;
                }
                if kind == WidgetType::Slider {
                    sim_mut(state)?.pointer.slider = Some(id);
                    slide(state, id, p)?;
                }
            }
            frame::fire(state, id, "OnMouseDown", &[value])?;
            click(state, id, button, true)?;
        }
    } else {
        if button == MouseButton::Left {
            sim_mut(state)?.pointer.slider = None;
        }
        let pressed = sim_mut(state)?.pointer.pressed.remove(&button);
        let drag = sim(state)?.pointer.drag.filter(|(b, _)| *b == button);
        if let Some((_, id)) = drag {
            sim_mut(state)?.pointer.drag = None;
            stop_drag(state, id, value)?;
        }
        if let Some((id, down_pos)) = pressed {
            frame::fire(state, id, "OnMouseUp", &[value])?;
            if Some(id) == target && drag.is_none() {
                let link = crate::scene_emit::clicked_link(&*sim(state)?, id, down_pos, p);
                if let Some((target, label)) = link {
                    let target = create_string(state, &target);
                    let label = create_string(state, &label);
                    frame::fire(state, id, "OnHyperlinkClick", &[target, label, value])?;
                }
                click(state, id, button, false)?;
                let mut s = sim_mut(state)?;
                if s.widgets.get(id).is_some_and(|f| {
                    enabled(f)
                        && matches!(f.widget_type, WidgetType::Button | WidgetType::CheckButton)
                }) {
                    let now = s.clock.now_us;
                    let double = s.pointer.last_click.is_some_and(|(prev, b, t, last)| {
                        prev == id
                            && b == button
                            && now.saturating_sub(t) <= 500_000
                            && (last.x - p.x).hypot(last.y - p.y) <= 4.
                    });
                    s.pointer.last_click = (!double).then_some((id, button, now, p));
                    drop(s);
                    if double {
                        frame::fire(state, id, "OnDoubleClick", &[value])?;
                    }
                }
            }
        }
    }
    Ok(target.is_some() || !down && released_capture)
}

fn stop_drag(state: &mut LuaState, id: u64, button: Val) -> LuaResult<()> {
    let moving = sim(state)?.active_drag_frame;
    let script = frame::fire(state, id, "OnDragStop", &[button]);
    if let Some(id) = moving
        && sim(state)?.active_drag_frame == Some(id)
    {
        frame::finish_movement(state, id)?;
    }
    script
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
                stop_drag(state, id, arg)?;
            }
            return Ok(None);
        }
        _ => return Ok(None),
    };
    let p = UiPoint { x, y };
    let previous = sim_mut(state)?.pointer.position.replace(p).unwrap_or(p);
    let grid = HitGrid::from_state(&*sim(state)?);
    let hover = refresh_hover(state, &grid, p)?;
    let handled = match *event {
        MouseDown { button, .. } => button_edge(state, &grid, p, button, true)?,
        MouseUp { button, .. } => button_edge(state, &grid, p, button, false)?,
        MouseClick { button, .. } => {
            button_edge(state, &grid, p, button, true)?;
            crate::scene_emit::resolve_layout(&mut *sim_mut(state)?);
            let grid = HitGrid::from_state(&*sim(state)?);
            button_edge(state, &grid, p, button, false)?
        }
        MouseWheel { delta, .. } => {
            let id = hit(&*sim(state)?, &grid, p, |f| f.mouse_wheel_enabled);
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
            let from = drag
                .and_then(|(b, _)| sim(state).ok()?.pointer.pressed.get(&b).map(|(_, p)| *p))
                .unwrap_or(previous);
            move_frame(&mut *sim_mut(state)?, from, p);
            let slider = sim(state)?.pointer.slider;
            if let Some(id) = slider {
                slide(state, id, p)?;
            }
            hover.is_some() || slider.is_some() || sim(state)?.active_drag_frame.is_some()
        }
        _ => unreachable!(),
    };
    Ok(Some(handled))
}
