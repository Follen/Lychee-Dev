// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/iced_app/mouse.rs, GPL-3.0-only).
use super::HitGrid;
use crate::lua_api::{
    SimState, frame,
    methods::{self, create_string},
    sim, sim_mut,
};
use crate::scene_emit::{
    self, color_select_surfaces, edit_caret, edit_content, enabled, screen_rect,
};
use crate::{
    HostInputEvent, MouseButton, UiPoint,
    widget::{Frame, WidgetType},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
enum ColorSelectDragTarget {
    Wheel,
    ValueBar,
}

#[derive(Default)]
pub(crate) struct PointerState {
    pub(super) hover: Option<u64>,
    hover_chain: Vec<u64>,
    pub(super) hovered_hyperlink: Option<(u64, String, String)>,
    pub(super) slider: Option<u64>,
    color_select: Option<(u64, ColorSelectDragTarget)>,
    size_origin: Option<(UiPoint, (f32, f32))>,
    position: Option<UiPoint>,
    last_click: Option<(u64, MouseButton, u64, UiPoint)>,
    buttons_down: BTreeSet<MouseButton>,
    pressed: BTreeMap<MouseButton, (Vec<u64>, UiPoint)>,
    drag: Option<(MouseButton, u64)>,
}

impl SimState {
    pub(crate) fn cancel_moving(&mut self) {
        if let Some(id) = self.active_drag_frame.take()
            && let Some(frame) = self.widgets.get_mut_visual(id)
        {
            frame.is_moving = false;
        }
    }

    pub(crate) fn cancel_sizing(&mut self) {
        if let Some((id, _)) = self.active_size_frame.take()
            && let Some(f) = self.widgets.get_mut_layout(id)
        {
            f.is_sizing = false;
        }
        self.pointer.size_origin = None;
    }

    pub(crate) fn cursor_position(&self) -> (f64, f64) {
        self.pointer.position.map_or((0., 0.), |p| {
            (p.x.into(), (self.viewport.height - p.y).into())
        })
    }
    pub(crate) fn hovered_frame(&self) -> Option<u64> {
        self.pointer.hover
    }
    pub(crate) fn is_hovered(&self, id: u64) -> bool {
        self.pointer.hover == Some(id) || self.pointer.hover_chain.contains(&id)
    }
    pub(crate) fn is_mouse_over(&self, id: u64, offsets: (f32, f32, f32, f32)) -> bool {
        let Some(p) = self.pointer.position else {
            return false;
        };
        if !self.widgets.is_ancestor_visible(id) {
            return false;
        }
        let Some(f) = self.widgets.get(id) else {
            return false;
        };
        let r = screen_rect(self, f);
        if r.width <= 0. || r.height <= 0. {
            return false;
        }
        let (top, bottom, left, right) = offsets;
        let k = f.effective_scale;
        let min_x = r.x + left * k;
        let max_x = r.x + r.width + right * k;
        let min_y = r.y - top * k;
        let max_y = r.y + r.height - bottom * k;
        if !(p.x >= min_x && p.x < max_x && p.y >= min_y && p.y < max_y) {
            return false;
        }
        let Some(clip) = scene_emit::clip_state(self, id).visible_rect() else {
            return false;
        };
        clip.contains(p)
    }
    pub(crate) fn mouse_foci(&self) -> Vec<u64> {
        let Some(p) = self.pointer.position else {
            return Vec::new();
        };
        let grid = self.hit_grid();
        grid.pick_propagated(
            p,
            self,
            |f| f.mouse_enabled || f.mouse_motion_enabled,
            |f| f.propagate_mouse_motion || f.propagate_mouse_clicks,
        )
    }
    pub(crate) fn frame_stack(&self) -> Vec<u64> {
        let Some(p) = self.pointer.position else {
            return Vec::new();
        };
        self.hit_grid().pick_all(p, |_| true)
    }
    pub(crate) fn is_pressed(&self, id: u64) -> bool {
        self.pointer
            .pressed
            .values()
            .any(|(pressed, _)| pressed.contains(&id))
    }
    pub(crate) fn is_mouse_button_down(&self, button: Option<MouseButton>) -> bool {
        match button {
            Some(button) => self.pointer.buttons_down.contains(&button),
            None => !self.pointer.buttons_down.is_empty(),
        }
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
fn move_frame(state: &mut LuaState, from: UiPoint, to: UiPoint) -> LuaResult<()> {
    let Some(id) = sim(state)?.active_drag_frame else {
        return Ok(());
    };
    if !frame::can_change_protected_state_for(state, id) {
        sim_mut(state)?.cancel_moving();
        return Ok(());
    }
    let mut s = sim_mut(state)?;
    let (clamped, before) = match s.widgets.get(id) {
        Some(f) if f.is_moving => (
            f.effective_screen_clamp(s.widgets.retail_clamp),
            screen_rect(&s, f),
        ),
        _ => return Ok(()),
    };
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let k = if let Some(f) = s.widgets.get_mut_for_anchor_edit(id)
        && f.is_moving
    {
        let k = f.effective_scale.max(f32::EPSILON);
        for a in &mut f.anchors {
            a.x_offset += dx / k;
            a.y_offset -= dy / k;
        }
        s.widgets.mark_anchor_rect_dirty(id);
        k
    } else {
        return Ok(());
    };
    if clamped {
        scene_emit::resolve_layout(&mut s);
        let after = s
            .widgets
            .get(id)
            .map(|f| screen_rect(&s, f))
            .unwrap_or(before);
        let actual_dx = after.x - before.x;
        let actual_dy = after.y - before.y;
        let excess_x = dx - actual_dx;
        let excess_y = dy - actual_dy;
        if (excess_x.abs() > 0.01 || excess_y.abs() > 0.01)
            && let Some(f) = s.widgets.get_mut_for_anchor_edit(id)
        {
            for a in &mut f.anchors {
                a.x_offset -= excess_x / k;
                a.y_offset += excess_y / k;
            }
            s.widgets.mark_anchor_rect_dirty(id);
        }
    }
    Ok(())
}

fn size_frame(state: &mut LuaState, from: UiPoint, to: UiPoint) -> LuaResult<()> {
    let Some((id, anchor)) = sim(state)?.active_size_frame else {
        return Ok(());
    };
    if !frame::can_change_protected_state_for(state, id) {
        sim_mut(state)?.cancel_sizing();
        return Ok(());
    }
    let mut s = sim_mut(state)?;
    let current = s.widgets.resolved_size(id);
    let (start, size) = *s.pointer.size_origin.get_or_insert((from, current));
    let Some(f) = s.widgets.get_mut_layout(id).filter(|f| f.is_sizing) else {
        return Ok(());
    };
    let scale = f.effective_scale.max(f32::EPSILON);
    let (min_w, min_h) = f.resize_bounds_min;
    let (max_w, max_h) = f
        .resize_bounds_max
        .unwrap_or((f32::INFINITY, f32::INFINITY));
    // The handle sits at -1, 0, or 1 on each axis. Its opposite edge stays fixed.
    let (x_dir, y_dir) = crate::layout::anchor_position(anchor.into(), -1., -1., 2., 2.);
    let dimension = |initial, current, displacement, dir, min: f32, max: f32| {
        if dir == 0. {
            return current;
        }
        let min = min.max(1.);
        f32::clamp(initial + displacement / scale * dir, min, max.max(min))
    };
    let width = dimension(size.0, current.0, to.x - start.x, x_dir, min_w, max_w);
    let height = dimension(size.1, current.1, to.y - start.y, y_dir, min_h, max_h);
    if (width, height) == current {
        return Ok(());
    }
    let (dw, dh) = (width - current.0, height - current.1);
    let left = if x_dir < 0. { -dw } else { 0. };
    let top = if y_dir < 0. { -dh } else { 0. };
    for a in &mut f.anchors {
        let (dx, dy) = crate::layout::anchor_position(a.point, left, top, dw, dh);
        a.x_offset += dx;
        a.y_offset -= dy;
    }
    f.set_size(width, height);
    s.widgets.mark_rect_dirty(id);
    scene_emit::resolve_layout(&mut s);
    let changed = s.widgets.take_size_change(id);
    drop(s);
    if let Some((w, h)) = changed {
        frame::fire(
            state,
            id,
            "OnSizeChanged",
            &[Val::Num(w.into()), Val::Num(h.into())],
        )?;
    }
    Ok(())
}

fn begin_color_select(state: &mut LuaState, id: u64, p: UiPoint) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let (wheel, bar) = color_select_surfaces(&s, s.widgets.get(id).unwrap());
    let target = if wheel.contains(p) {
        ColorSelectDragTarget::Wheel
    } else if bar.contains(p) {
        ColorSelectDragTarget::ValueBar
    } else {
        return Ok(());
    };
    s.pointer.color_select = Some((id, target));
    drop(s);
    drag_color(state, id, target, p)
}

fn drag_color(
    state: &mut LuaState,
    id: u64,
    target: ColorSelectDragTarget,
    p: UiPoint,
) -> LuaResult<()> {
    let s = sim(state)?;
    let Some(f) = s.widgets.get(id) else {
        return Ok(());
    };
    let (wheel, bar) = color_select_surfaces(&s, f);
    let (h, sat, v) = f.color_select_hsv;
    let hsv = match target {
        ColorSelectDragTarget::Wheel if wheel.width > 0. && wheel.height > 0. => {
            // Scale each radius separately for an explicitly sized elliptical texture.
            let dx = (p.x - wheel.x) / (wheel.width * 0.5) - 1.;
            let dy = 1. - (p.y - wheel.y) / (wheel.height * 0.5);
            (
                dy.atan2(dx).to_degrees().rem_euclid(360.),
                dx.hypot(dy).min(1.),
                v,
            )
        }
        ColorSelectDragTarget::ValueBar if bar.height > 0. => {
            (h, sat, (1. - (p.y - bar.y) / bar.height).clamp(0., 1.))
        }
        _ => return Ok(()),
    };
    if hsv == f.color_select_hsv {
        return Ok(());
    }
    drop(s);
    frame::set_color_select_hsv(state, id, (hsv.0.into(), hsv.1.into(), hsv.2.into()), true)
}

fn fire_link(
    state: &mut LuaState,
    script: &str,
    (id, target, label): &(u64, String, String),
) -> LuaResult<()> {
    let target = create_string(state, target);
    let label = create_string(state, label);
    frame::fire(state, *id, script, &[target, label])
}

fn refresh_link(state: &mut LuaState, hover: Option<u64>, p: UiPoint) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    let next = hover.and_then(|id| {
        if !matches!(
            s.widgets.get(id)?.widget_type,
            WidgetType::SimpleHTML | WidgetType::MessageFrame | WidgetType::FontString
        ) {
            return None;
        }
        scene_emit::clicked_link(&s, id, p, p).map(|(target, label)| (id, target, label))
    });
    if s.pointer.hovered_hyperlink == next {
        return Ok(());
    }
    let old = std::mem::replace(&mut s.pointer.hovered_hyperlink, next.clone());
    s.bump_visual_epoch();
    drop(s);
    if let Some(link) = old {
        fire_link(state, "OnHyperlinkLeave", &link)?;
    }
    if let Some(link) = next {
        fire_link(state, "OnHyperlinkEnter", &link)?;
    }
    Ok(())
}

fn wheel(
    state: &mut LuaState,
    grid: &HitGrid,
    p: UiPoint,
    delta: f32,
    horizontal: bool,
) -> LuaResult<bool> {
    let mut s = sim_mut(state)?;
    let Some(id) = hit(&s, grid, p, |f| f.mouse_wheel_enabled) else {
        return Ok(false);
    };
    if horizontal
        && s.scripts
            .get(id, crate::event::ScriptHandler::OnMouseWheel)
            .is_none()
        && let Some(f) = s
            .widgets
            .get(id)
            .filter(|f| f.widget_type == WidgetType::ScrollFrame)
        && let Some(child) = f.scroll_child_id
    {
        let limit = (s.widgets.resolved_size(child).0 - s.widgets.resolved_size(id).0).max(0.);
        let offset = (f.scroll_horizontal + f64::from(delta)).clamp(0., limit.into());
        if offset != f.scroll_horizontal {
            s.widgets.get_mut_layout(id).unwrap().scroll_horizontal = offset;
            s.widgets.mark_scroll_dirty(id);
        }
    } else {
        drop(s);
        frame::fire(state, id, "OnMouseWheel", &[Val::Num(delta.into())])?;
    }
    Ok(true)
}

/// Reconcile active hover targets after layout/visibility changes without pointer motion
/// (e.g., when a page switch or popup dismissal hides the currently hovered button).
pub(crate) fn reconcile_hover(state: &mut LuaState) -> LuaResult<()> {
    let check = {
        let s = sim(state)?;
        let Some(p) = s.pointer.position else {
            return Ok(());
        };
        let stale = s
            .pointer
            .hover_chain
            .iter()
            .any(|&id| !s.widgets.is_ancestor_visible(id));
        stale.then_some(p)
    };
    let Some(p) = check else {
        return Ok(());
    };
    let grid = sim(state)?.hit_grid();
    let _ = refresh_hover(state, &grid, p)?;
    Ok(())
}

fn refresh_hover(state: &mut LuaState, grid: &HitGrid, p: UiPoint) -> LuaResult<Option<u64>> {
    let new_chain = grid.pick_propagated(
        p,
        &*sim(state)?,
        |f| f.mouse_motion_enabled,
        |f| f.propagate_mouse_motion,
    );
    let target = new_chain.first().copied();
    let old_chain = {
        let mut s = sim_mut(state)?;
        let changed = s.pointer.hover_chain != new_chain;
        let old = std::mem::replace(&mut s.pointer.hover_chain, new_chain.clone());
        s.pointer.hover = target;
        if changed {
            s.bump_visual_epoch();
        }
        old
    };
    if old_chain != new_chain {
        for &id in &old_chain {
            if !new_chain.contains(&id) {
                frame::fire(state, id, "OnLeave", &[Val::Bool(true)])?;
            }
        }
        for &id in &new_chain {
            if !old_chain.contains(&id) && sim(state)?.widgets.is_ancestor_visible(id) {
                frame::fire(state, id, "OnEnter", &[Val::Bool(true)])?;
            }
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

fn raise_toplevel_ancestor(s: &mut SimState, id: u64) {
    let top = std::iter::successors(s.widgets.get(id), |f| {
        f.parent_id.and_then(|pid| s.widgets.get(pid))
    })
    .take_while(|f| !matches!(f.name.as_deref(), Some("UIParent" | "WorldFrame")))
    .find(|f| f.toplevel && f.visible)
    .map(|f| f.id);
    if let Some(top_id) = top {
        s.top_level_visibility(top_id, true);
    }
}

fn is_descendant_of(s: &SimState, id: u64, ancestor: u64) -> bool {
    std::iter::successors(Some(id), |&cur| s.widgets.get(cur)?.parent_id)
        .any(|cur| cur == ancestor)
}

fn button_edge(
    state: &mut LuaState,
    grid: &HitGrid,
    p: UiPoint,
    button: MouseButton,
    down: bool,
) -> LuaResult<bool> {
    let targets = grid.pick_propagated(
        p,
        &*sim(state)?,
        |f| {
            f.mouse_enabled
                && !f
                    .pass_through_buttons
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(button.wow_name()))
        },
        |f| f.propagate_mouse_clicks,
    );
    let released_capture = sim(state)?.pointer.pressed.contains_key(&button);
    let value = create_string(state, button.wow_name());
    if down {
        sim_mut(state)?.pointer.buttons_down.insert(button);
        frame::event(state, "GLOBAL_MOUSE_DOWN", &[value])?;
        if button == MouseButton::Left {
            let blur = {
                let s = sim(state)?;
                super::focused(&s).filter(|&fid| {
                    !targets
                        .iter()
                        .any(|&tid| tid == fid || is_descendant_of(&s, tid, fid))
                })
            };
            if let Some(focused_id) = blur {
                super::set_focus(state, focused_id, false)?;
            }
        }
        // Re-validate targets after GLOBAL_MOUSE_DOWN / OnEditFocusLost re-entry so
        // frames hidden during those callbacks neither capture press nor receive OnMouseDown/Up.
        let live_targets: Vec<u64> = {
            let s = sim(state)?;
            targets
                .iter()
                .copied()
                .filter(|&id| {
                    s.widgets.is_ancestor_visible(id)
                        && s.widgets.get(id).is_some_and(|f| f.mouse_enabled)
                })
                .collect()
        };
        if !live_targets.is_empty() {
            {
                let mut s = sim_mut(state)?;
                if let Some(&top_target) = live_targets.first() {
                    raise_toplevel_ancestor(&mut s, top_target);
                }
                s.pointer.pressed.insert(button, (live_targets.clone(), p));
                s.bump_visual_epoch();
            }
            for &id in &live_targets {
                let kind = {
                    let s = sim(state)?;
                    if !s.widgets.is_ancestor_visible(id) {
                        continue;
                    }
                    let Some(f) = s.widgets.get(id).filter(|f| f.mouse_enabled) else {
                        continue;
                    };
                    f.widget_type
                };
                if button == MouseButton::Left {
                    match kind {
                        WidgetType::EditBox => place_caret(state, id, p)?,
                        WidgetType::Slider => {
                            sim_mut(state)?.pointer.slider = Some(id);
                            slide(state, id, p)?;
                        }
                        WidgetType::ColorSelect => begin_color_select(state, id, p)?,
                        _ => {}
                    }
                }
                frame::fire(state, id, "OnMouseDown", &[value])?;
                let still_live = {
                    let s = sim(state)?;
                    s.widgets.is_ancestor_visible(id)
                        && s.widgets.get(id).is_some_and(|f| f.mouse_enabled)
                };
                if still_live {
                    click(state, id, button, true)?;
                }
            }
        }
    } else {
        sim_mut(state)?.pointer.buttons_down.remove(&button);
        if button == MouseButton::Left {
            let mut s = sim_mut(state)?;
            s.pointer.slider = None;
            s.pointer.color_select = None;
        }
        let mut pressed = {
            let mut s = sim_mut(state)?;
            let pressed = s.pointer.pressed.remove(&button);
            if pressed.is_some() {
                s.bump_visual_epoch();
            }
            pressed
        };
        let drag = sim(state)?.pointer.drag.filter(|(b, _)| *b == button);
        if let Some((_, id)) = drag {
            sim_mut(state)?.pointer.drag = None;
            // A sizing grip may stop its owner in either script. Deliver the release first.
            if sim(state)?.active_size_frame.is_some()
                && let Some((grips, _)) = pressed.take()
            {
                for grip in grips {
                    frame::fire(state, grip, "OnMouseUp", &[value])?;
                }
            }
            stop_drag(state, id, value)?;
        }
        if let Some((pressed_ids, down_pos)) = pressed {
            for id in pressed_ids {
                frame::fire(state, id, "OnMouseUp", &[value])?;
                let still_clickable = targets.contains(&id)
                    && drag.is_none()
                    && {
                        let s = sim(state)?;
                        s.widgets.is_ancestor_visible(id)
                            && s.widgets.get(id).is_some_and(|f| f.mouse_enabled)
                    };
                if still_clickable {
                    let link = crate::scene_emit::clicked_link(&*sim(state)?, id, down_pos, p);
                    if let Some((target, label)) = link {
                        let target = create_string(state, &target);
                        let label = create_string(state, &label);
                        frame::fire(state, id, "OnHyperlinkClick", &[target, label, value])?;
                    }
                    let still_live = {
                        let s = sim(state)?;
                        s.widgets.is_ancestor_visible(id)
                            && s.widgets.get(id).is_some_and(|f| f.mouse_enabled)
                    };
                    if !still_live {
                        continue;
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
        frame::event(state, "GLOBAL_MOUSE_UP", &[value])?;
    }
    Ok(!targets.is_empty() || !down && released_capture)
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

fn release_button(
    state: &mut LuaState,
    grid: &HitGrid,
    p: UiPoint,
    button: MouseButton,
) -> LuaResult<bool> {
    let sizing = sim(state)?.active_size_frame;
    let released = button_edge(state, grid, p, button, false);
    if button == MouseButton::Left
        && let Some((id, _)) = sizing
        && sim(state)?.active_size_frame == sizing
    {
        frame::finish_movement(state, id)?;
    }
    released
}

pub(super) fn dispatch(state: &mut LuaState, event: &HostInputEvent) -> LuaResult<Option<bool>> {
    use HostInputEvent::*;
    let (x, y) = match *event {
        MouseMove { x, y }
        | MouseDown { x, y, .. }
        | MouseUp { x, y, .. }
        | MouseClick { x, y, .. }
        | MouseWheel { x, y, .. }
        | MouseWheelHorizontal { x, y, .. } => (x, y),
        FocusLost => {
            let old = std::mem::take(&mut sim_mut(state)?.pointer);
            let sizing = sim(state)?.active_size_frame;
            if let Some((id, _)) = sizing {
                frame::finish_movement(state, id)?;
            }
            if let Some(link) = old.hovered_hyperlink {
                fire_link(state, "OnHyperlinkLeave", &link)?;
            }
            for id in old.hover_chain {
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
    let grid = sim(state)?.hit_grid();
    let hover = refresh_hover(state, &grid, p)?;
    let handled = match *event {
        MouseDown { button, .. } => button_edge(state, &grid, p, button, true)?,
        MouseUp { button, .. } => release_button(state, &grid, p, button)?,
        MouseClick { button, .. } => {
            button_edge(state, &grid, p, button, true)?;
            crate::scene_emit::resolve_layout(&mut *sim_mut(state)?);
            let grid = sim(state)?.hit_grid();
            release_button(state, &grid, p, button)?
        }
        MouseWheel { delta, .. } => wheel(state, &grid, p, delta, false)?,
        MouseWheelHorizontal { delta, .. } => wheel(state, &grid, p, delta, true)?,
        MouseMove { .. } => {
            refresh_link(state, hover, p)?;
            let drag = {
                let s = sim(state)?;
                s.pointer.pressed.iter().find_map(|(button, (ids, start))| {
                    if s.pointer.drag.is_some() || (p.x - start.x).hypot(p.y - start.y) < 4. {
                        return None;
                    }
                    ids.iter().copied().find_map(|id| {
                        let f = s.widgets.get(id)?;
                        f.registered_drag_buttons
                            .iter()
                            .any(|k| k.eq_ignore_ascii_case(button.wow_name()))
                            .then_some((*button, id))
                    })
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
            move_frame(state, from, p)?;
            size_frame(state, from, p)?;
            let color = sim(state)?.pointer.color_select;
            if let Some((id, target)) = color {
                drag_color(state, id, target, p)?;
            }
            let slider = sim(state)?.pointer.slider;
            if let Some(id) = slider {
                slide(state, id, p)?;
            }
            let s = sim(state)?;
            hover.is_some()
                || slider.is_some()
                || color.is_some()
                || s.active_drag_frame.is_some()
                || s.active_size_frame.is_some()
        }
        _ => unreachable!(),
    };
    Ok(Some(handled))
}
