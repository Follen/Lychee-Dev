// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (iced_app/hit_grid, mouse and mouse_drag, GPL-3.0-only).
pub(crate) mod keyboard;
pub(crate) mod mouse;
use crate::fx_hash::FxHashMap;
use crate::{
    scene_emit::{self, edit_caret, edit_content, screen_rect},
    *,
};
use lychee_lua_vm::{LuaApiMut, LuaResult};

/// A write may fail when another application has the Windows clipboard open.
pub trait ClipboardPort {
    fn read(&mut self) -> Option<String>;
    fn write(&mut self, text: &str) -> bool;
}
#[derive(Default)]
pub struct MemoryClipboard(pub String);
impl ClipboardPort for MemoryClipboard {
    fn read(&mut self) -> Option<String> {
        Some(self.0.clone())
    }
    fn write(&mut self, text: &str) -> bool {
        self.0 = text.to_owned();
        true
    }
}
pub struct ClipboardCallbacks<R, W> {
    pub read: R,
    pub write: W,
}
impl<R: FnMut() -> Option<String>, W: FnMut(&str) -> bool> ClipboardPort
    for ClipboardCallbacks<R, W>
{
    fn read(&mut self) -> Option<String> {
        (self.read)()
    }
    fn write(&mut self, text: &str) -> bool {
        (self.write)(text)
    }
}
#[derive(Debug, Default)]
pub struct InputDispatchResult {
    pub dirty: bool,
    pub handled: bool,
    pub ime_caret_rect: Option<UiRect>,
    pub lua_errors: Vec<String>,
}

/// Cursor for the canvas at the current pointer position.
pub fn desired_cursor(s: &SimState) -> CursorShape {
    if s.active_drag_frame.is_some() {
        return CursorShape::SizeAll;
    }
    if let Some((_, anchor)) = s.active_size_frame {
        return anchor.cursor_shape();
    }
    if s.pointer.hovered_hyperlink.is_some() {
        return CursorShape::Hand;
    }
    if s.pointer
        .hover
        .and_then(|id| s.widgets.get(id))
        .is_some_and(|f| f.widget_type == widget::WidgetType::EditBox)
    {
        return CursorShape::IBeam;
    }
    match s.custom_cursor.as_deref() {
        Some(name) if name.eq_ignore_ascii_case("TEXT") || name.eq_ignore_ascii_case("IBEAM") => {
            CursorShape::IBeam
        }
        Some(name) if !name.is_empty() => CursorShape::Hand,
        _ => CursorShape::Arrow,
    }
}

/// The index owns the frozen rectangles and stores their indices in 64 pixel cells.
#[derive(Default)]
pub struct HitGrid {
    regions: Vec<HitRegion>,
    cells: FxHashMap<(i32, i32), Vec<usize>>,
    large: Vec<usize>,
}
impl HitGrid {
    pub fn new(regions: &[HitRegion]) -> Self {
        let mut ordered = regions.to_vec();
        ordered.sort_by_key(|r| (r.strata, r.frame_level, r.creation_seq));
        Self::ordered(ordered)
    }
    pub(crate) fn from_state(s: &SimState) -> Self {
        Self::ordered(scene_emit::hit_regions(s))
    }
    pub fn from_scene(scene: &FrameScene) -> Self {
        Self::ordered(scene.hit_regions.clone())
    }
    fn ordered(regions: Vec<HitRegion>) -> Self {
        let mut grid = Self {
            regions,
            ..Self::default()
        };
        for (i, r) in grid.regions.iter().enumerate() {
            let [l, t, rr, b] = r.scissor_rect;
            let Some(bounds) = r.rect.intersect(&UiRect::new(
                l as f32,
                t as f32,
                rr as f32 - l as f32,
                b as f32 - t as f32,
            )) else {
                continue;
            };
            let (x, y) = Self::cell(bounds.x, bounds.y);
            let (right, bottom) = Self::cell(bounds.x + bounds.width, bounds.y + bounds.height);
            if (i64::from(right) - i64::from(x) + 1)
                .saturating_mul(i64::from(bottom) - i64::from(y) + 1)
                > 1024
            {
                grid.large.push(i);
                continue;
            }
            for col in x..=right {
                for row in y..=bottom {
                    grid.cells.entry((col, row)).or_default().push(i);
                }
            }
        }
        grid
    }
    fn cell(x: f32, y: f32) -> (i32, i32) {
        ((x / 64.).floor() as i32, (y / 64.).floor() as i32)
    }
    pub fn hit_test(&self, p: UiPoint, wheel: bool) -> Option<u64> {
        self.pick(p, |r| {
            if wheel {
                r.mouse_wheel_enabled
            } else {
                r.mouse_enabled
            }
        })
    }
    fn pick(&self, p: UiPoint, eligible: impl Fn(&HitRegion) -> bool) -> Option<u64> {
        let contains = |&i: &usize| {
            let r = &self.regions[i];
            let [l, t, rr, b] = r.scissor_rect;
            r.rect.contains(p)
                && p.x >= l as f32
                && p.y >= t as f32
                && p.x < rr as f32
                && p.y < b as f32
                && eligible(r)
        };
        // Both lists are in paint order. Once a cell hit is known, only large
        // regions painted above it can win.
        let local = self
            .cells
            .get(&Self::cell(p.x, p.y))
            .and_then(|cell| cell.iter().copied().rfind(&contains));
        self.large
            .iter()
            .rev()
            .copied()
            .take_while(|&i| local.is_none_or(|hit| i > hit))
            .find(contains)
            .or(local)
            .map(|i| self.regions[i].frame_id)
    }

    pub(crate) fn pick_all(&self, p: UiPoint, eligible: impl Fn(&HitRegion) -> bool) -> Vec<u64> {
        let contains = |i: usize| {
            let r = &self.regions[i];
            let [l, t, rr, b] = r.scissor_rect;
            r.rect.contains(p)
                && p.x >= l as f32
                && p.y >= t as f32
                && p.x < rr as f32
                && p.y < b as f32
                && eligible(r)
        };
        let mut indices = Vec::new();
        if let Some(cell) = self.cells.get(&Self::cell(p.x, p.y)) {
            indices.extend(cell.iter().copied().filter(|&i| contains(i)));
        }
        indices.extend(self.large.iter().copied().filter(|&i| contains(i)));
        indices.sort_unstable_by(|a, b| b.cmp(a));
        indices.dedup();
        let mut frames = Vec::with_capacity(indices.len());
        for i in indices {
            let id = self.regions[i].frame_id;
            if !frames.contains(&id) {
                frames.push(id);
            }
        }
        frames
    }

    pub(crate) fn pick_propagated(
        &self,
        p: UiPoint,
        s: &SimState,
        eligible: impl Fn(&widget::Frame) -> bool,
        propagates: impl Fn(&widget::Frame) -> bool,
    ) -> Vec<u64> {
        let mut out = Vec::new();
        for id in self.pick_all(p, |r| s.widgets.get(r.frame_id).is_some_and(&eligible)) {
            let Some(frame) = s.widgets.get(id) else {
                continue;
            };
            out.push(id);
            if !propagates(frame) {
                break;
            }
        }
        out
    }
}
pub(crate) fn focused(s: &SimState) -> Option<u64> {
    s.widgets
        .iter_editbox_ids()
        .filter(|&id| {
            s.widgets.get(id).is_some_and(|f| f.editbox_focused)
                && s.widgets.is_ancestor_visible(id)
        })
        .max()
}
pub(crate) fn set_focus(
    state: &mut lychee_lua_vm::vm::state::LuaState,
    id: u64,
    focus: bool,
) -> LuaResult<()> {
    use crate::lua_api::{frame, sim_mut};
    let mut s = sim_mut(state)?;
    let old = s
        .widgets
        .iter_editbox_ids()
        .find(|&i| s.widgets.get(i).is_some_and(|f| f.editbox_focused));
    if old == Some(id) && focus || !focus && old != Some(id) {
        return Ok(());
    }
    if let Some(old) = old {
        let f = s.widgets.get_mut(old).unwrap();
        f.editbox_focused = false;
        keyboard::clear_preedit(f);
        drop(s);
        frame::fire(state, old, "OnEditFocusLost", &[])?;
        s = sim_mut(state)?;
        // A focus-lost handler can move focus itself.
        if focused(&s).is_some() {
            return Ok(());
        }
    }
    if focus {
        s.widgets.get_mut(id).unwrap().editbox_focused = true;
        drop(s);
        frame::fire(state, id, "OnEditFocusGained", &[])?;
    }
    Ok(())
}
fn caret(s: &SimState) -> Option<UiRect> {
    let f = s.widgets.get(focused(s)?)?;
    let (text, cursor) = f.editbox_display(s.profile.source_family);
    let rect = edit_content(f, screen_rect(s, f));
    Some(edit_caret(
        s,
        f,
        rect,
        text.as_deref().unwrap_or(""),
        cursor,
    ))
}

pub fn dispatch_input(
    env: &mut WowLuaEnv,
    event: &HostInputEvent,
    clipboard: &mut dyn ClipboardPort,
) -> InputDispatchResult {
    env.state.borrow_mut().gameplay.keyboard.observe(event);
    let mut result = InputDispatchResult::default();
    scene_emit::resolve_layout(&mut env.state.borrow_mut());
    let state = env.lua.state_mut();
    let outcome: LuaResult<(bool, bool)> = (|| {
        let old_hover = env.state.borrow().pointer.hover;
        let old_epoch = env.state.borrow().visual_epoch();
        if let Some(handled) = mouse::dispatch(state, event)? {
            let s = env.state.borrow();
            let dirty = if matches!(event, HostInputEvent::MouseMove { .. }) {
                old_hover != s.pointer.hover
                    || old_epoch != s.visual_epoch()
                    || s.active_drag_frame.is_some()
                    || s.pointer.slider.is_some()
            } else {
                handled || old_hover != s.pointer.hover
            };
            Ok((handled, dirty))
        } else {
            let handled = keyboard::dispatch(state, event, clipboard)?;
            Ok((
                handled,
                handled || old_hover != env.state.borrow().pointer.hover,
            ))
        }
    })();
    match outcome {
        Ok((handled, dirty)) => {
            result.handled = handled;
            result.dirty = dirty;
        }
        Err(err) => {
            let message = err.to_string();
            env.state.borrow_mut().lua_errors.push(message.clone());
            result.lua_errors.push(message);
            result.dirty = true;
        }
    }
    scene_emit::resolve_layout(&mut env.state.borrow_mut());
    result.ime_caret_rect = caret(&env.state.borrow());
    result
}
impl WowLuaEnv {
    pub fn dispatch_input_with_clipboard(
        &mut self,
        event: &HostInputEvent,
        clipboard: &mut dyn ClipboardPort,
    ) -> InputDispatchResult {
        dispatch_input(self, event, clipboard)
    }
    pub fn hit_test(&self, point: UiPoint) -> Option<u64> {
        let mut s = self.state.borrow_mut();
        scene_emit::resolve_layout(&mut s);
        s.hit_grid()
            .pick(point, |r| r.mouse_enabled || r.mouse_wheel_enabled)
    }
    pub fn dispatch_input(&mut self, event: &HostInputEvent) -> LuaResult<bool> {
        let mut memory = std::mem::take(&mut self.state.borrow_mut().clipboard);
        let result = dispatch_input(self, event, &mut memory);
        self.state.borrow_mut().clipboard = memory;
        if let Some(err) = result.lua_errors.into_iter().next() {
            return Err(lychee_lua_vm::runtime_error(err));
        }
        Ok(result.handled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_large_regions_compete_in_frozen_paint_order() {
        let region = |id, width, wheel| HitRegion {
            frame_id: id,
            name: None,
            widget_type: "Frame".into(),
            rect: UiRect::new(0., 0., width, width),
            scissor_rect: [0, 0, 4096, 4096],
            strata: 0,
            frame_level: 0,
            creation_seq: id,
            mouse_enabled: true,
            mouse_wheel_enabled: wheel,
            alpha: 1.,
        };
        let grid = HitGrid::new(&[
            region(1, 4096., true),
            region(2, 128., true),
            region(3, 4096., false),
            region(4, 32., false),
        ]);
        assert_eq!(grid.hit_test(UiPoint { x: 5., y: 5. }, false), Some(4));
        assert_eq!(grid.hit_test(UiPoint { x: 64., y: 64. }, false), Some(3));
        assert_eq!(grid.hit_test(UiPoint { x: 64., y: 64. }, true), Some(2));
        assert_eq!(grid.hit_test(UiPoint { x: 512., y: 512. }, true), Some(1));
        assert_eq!(grid.hit_test(UiPoint { x: -1., y: -1. }, false), None);
    }
}
