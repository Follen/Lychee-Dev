// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/layout.rs, GPL-3.0-only).
//! Layout computation helpers for WoW frame positioning.

use crate::fx_hash::{FxHashMap, FxHashSet};

mod layout_line;
mod layout_render_eligibility;
mod layout_slider_thumb;

use crate::UiRect as LayoutRect;
use crate::widget::{Anchor, AnchorPoint, WidgetRegistry, WidgetType};
use layout_line::resolve_line_frame_rect;
pub use layout_render_eligibility::{frame_has_layout_anchor, frame_has_render_layout};
pub use layout_slider_thumb::{has_sized_slider_thumb_binding, resolved_slider_thumb_rect};

/// Offset contributed by the designated scroll-child edge, in screen pixels.
fn scroll_edge_offset(child: &crate::widget::Frame, parent: &crate::widget::Frame) -> (f32, f32) {
    if parent.widget_type == WidgetType::ScrollFrame && parent.scroll_child_id == Some(child.id) {
        (
            parent.scroll_horizontal as f32 * child.effective_scale,
            parent.scroll_vertical as f32 * child.effective_scale,
        )
    } else {
        (0.0, 0.0)
    }
}

/// Cumulative scroll offset contributed by all ancestor ScrollFrames, in screen pixels.
fn cumulative_scroll_offset(registry: &WidgetRegistry, id: u64) -> (f32, f32) {
    let mut x = 0.0;
    let mut y = 0.0;
    let mut current_id = id;
    while let Some(child) = registry.get(current_id) {
        let Some(parent) = child.parent_id.and_then(|pid| registry.get(pid)) else {
            break;
        };
        let (dx, dy) = scroll_edge_offset(child, parent);
        x += dx;
        y += dy;
        current_id = parent.id;
    }
    (x, y)
}

/// Resolve an anchor's relative frame rect, accounting for scroll offset differences
/// when a frame outside a ScrollFrame (e.g. a dropdown menu or tooltip) anchors to a scrolled child.
fn relative_anchor_rect(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    anchor: &Anchor,
    parent_rect: LayoutRect,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> LayoutRect {
    match anchor.relative_to_id.map(|id| id as u64) {
        Some(target_id) if Some(target_id) != frame.parent_id => {
            let mut rect = compute_frame_rect_cached(
                registry,
                target_id,
                screen_width,
                screen_height,
                cache,
            )
            .rect;
            let (tx, ty) = cumulative_scroll_offset(registry, target_id);
            let (fx, fy) = cumulative_scroll_offset(registry, frame.id);
            rect.x -= tx - fx;
            rect.y -= ty - fy;
            rect
        }
        _ => parent_rect,
    }
}

/// Translate presentation geometry without changing logical anchors or layout.
/// Each designated scroll-child edge contributes once, including nested views.
pub fn apply_scroll_offsets(
    registry: &WidgetRegistry,
    id: u64,
    mut rect: LayoutRect,
) -> LayoutRect {
    let mut current_id = id;
    while let Some(child) = registry.get(current_id) {
        let Some(parent) = child.parent_id.and_then(|id| registry.get(id)) else {
            break;
        };
        let (x, y) = scroll_edge_offset(child, parent);
        rect.x -= x;
        rect.y -= y;
        current_id = parent.id;
    }
    rect
}

/// Cumulative presentation offsets for one traversal of an unchanged registry.
/// Descendants reuse their ancestors' offsets rather than walking to the root.
#[derive(Default)]
pub struct ScrollOffsetCache {
    offsets: FxHashMap<u64, (f32, f32)>,
    missing: Vec<u64>,
}

impl ScrollOffsetCache {
    pub fn apply(
        &mut self,
        registry: &WidgetRegistry,
        id: u64,
        mut rect: LayoutRect,
    ) -> LayoutRect {
        self.missing.clear();
        let mut current_id = id;
        while !self.offsets.contains_key(&current_id) {
            let Some(frame) = registry.get(current_id) else {
                break;
            };
            self.missing.push(current_id);
            let Some(parent_id) = frame.parent_id else {
                break;
            };
            current_id = parent_id;
        }

        let mut total = self.offsets.get(&current_id).copied().unwrap_or_default();
        for &frame_id in self.missing.iter().rev() {
            let frame = registry
                .get(frame_id)
                .expect("frame collected from registry");
            if let Some(parent) = frame.parent_id.and_then(|id| registry.get(id)) {
                let (x, y) = scroll_edge_offset(frame, parent);
                total.0 += x;
                total.1 += y;
            }
            self.offsets.insert(frame_id, total);
        }
        rect.x -= total.0;
        rect.y -= total.1;
        rect
    }
}

/// Cached layout result: computed rect, validity and effective scale.
#[derive(Clone, Copy, Debug, Default)]
pub struct CachedFrameLayout {
    pub rect: LayoutRect,
    pub rect_valid: bool,
    pub anchor_invalidated: bool,
    pub eff_scale: f32,
}

#[derive(Default, Debug)]
pub(crate) struct LayoutPass {
    pub(crate) cache: LayoutCache,
    pub(crate) ids: Vec<u64>,
    pub(crate) visible_stack: Vec<u64>,
    pub(crate) visited: FxHashSet<u64>,
}

impl LayoutPass {
    pub(crate) fn storage_estimate_bytes(&self) -> usize {
        (self.ids.capacity()
            + self.visible_stack.capacity()
            + self.visited.capacity()
            + self.cache.recomputed.capacity())
            * size_of::<u64>()
            + self.cache.slots.capacity() * size_of::<(u32, CachedFrameLayout)>()
            + self.cache.overflow.capacity() * size_of::<(u64, CachedFrameLayout)>()
    }
}

/// Each layout pass shares resolved parents and uses an in-progress sentinel for cycles.
/// Registry-owned passes reuse the slot array. A generation change invalidates it in O(1).
#[derive(Default, Debug)]
pub struct LayoutCache {
    generation: u32,
    slots: Vec<(u32, CachedFrameLayout)>,
    overflow: FxHashMap<u64, CachedFrameLayout>,
    recomputed: FxHashSet<u64>,
}

impl LayoutCache {
    pub(crate) fn reset(&mut self, dense_slots: usize) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.slots.clear();
            self.generation = 1;
        }
        self.slots.resize_with(dense_slots, Default::default);
        self.overflow.clear();
        self.recomputed.clear();
    }

    fn get(&self, id: u64) -> Option<CachedFrameLayout> {
        if id < self.slots.len() as u64 {
            let (generation, layout) = self.slots[id as usize];
            (generation == self.generation).then_some(layout)
        } else {
            self.overflow.get(&id).copied()
        }
    }

    fn insert(&mut self, id: u64, layout: CachedFrameLayout) {
        if id < self.slots.len() as u64 {
            self.slots[id as usize] = (self.generation, layout);
        } else {
            self.overflow.insert(id, layout);
        }
    }

    pub fn remove(&mut self, id: &u64) {
        if *id < self.slots.len() as u64 {
            self.slots[*id as usize].0 = 0;
        } else {
            self.overflow.remove(id);
        }
    }

    /// Claim `id` for a stored-rect rewrite in this pass. Rects depend only on
    /// registry state, never on stored `layout_rect`s, so a second rewrite in
    /// the same pass would produce the same result.
    pub fn claim_recompute(&mut self, id: u64) -> bool {
        self.recomputed.insert(id)
    }
}

/// Resolved edge constraints from multiple anchors.
struct AnchorEdges {
    left_x: Option<f32>,
    right_x: Option<f32>,
    top_y: Option<f32>,
    bottom_y: Option<f32>,
    center_x: Option<f32>,
    center_y: Option<f32>,
}

/// Resolved anchor targets keyed by the point on the frame being positioned.
struct AnchorPointTargets([Option<(f32, f32)>; 9]);

/// Resolve each anchor in a multi-anchor frame to edge constraints.
fn resolve_multi_anchor_edges(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    parent_rect: LayoutRect,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> AnchorEdges {
    let mut target = |anchor: &Anchor| {
        let relative_rect = relative_anchor_rect(
            registry,
            frame,
            anchor,
            parent_rect,
            screen_width,
            screen_height,
            cache,
        );
        resolve_anchor_target(registry, frame, anchor, relative_rect)
    };
    if let [top_left, bottom_right] = frame.anchors.as_slice()
        && top_left.point == AnchorPoint::TopLeft
        && bottom_right.point == AnchorPoint::BottomRight
    {
        let (left, top) = target(top_left);
        let (right, bottom) = target(bottom_right);
        return AnchorEdges {
            left_x: Some(left),
            top_y: Some(top),
            right_x: Some(right),
            bottom_y: Some(bottom),
            center_x: None,
            center_y: None,
        };
    }
    let mut targets = AnchorPointTargets([None; 9]);
    for anchor in &frame.anchors {
        set_anchor_target(&mut targets, anchor.point, target(anchor));
    }
    anchor_point_targets_to_edges(targets)
}

fn resolve_anchor_target(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    anchor: &crate::widget::Anchor,
    relative_rect: LayoutRect,
) -> (f32, f32) {
    let (anchor_x, anchor_y) = anchor_position(
        anchor.relative_point,
        relative_rect.x,
        relative_rect.y,
        relative_rect.width,
        relative_rect.height,
    );
    let scale = authored_layout_scale(registry, frame);
    (
        anchor_x + registry.round_layout_displacement(frame, anchor.x_offset) * scale,
        anchor_y - registry.round_layout_displacement(frame, anchor.y_offset) * scale,
    )
}

fn set_anchor_target(targets: &mut AnchorPointTargets, point: AnchorPoint, target: (f32, f32)) {
    targets.0[anchor_point_slot(point)] = Some(target);
}

fn anchor_point_targets_to_edges(targets: AnchorPointTargets) -> AnchorEdges {
    let target = |point| targets.0[anchor_point_slot(point)];

    AnchorEdges {
        left_x: target_x(target(AnchorPoint::TopLeft))
            .or_else(|| target_x(target(AnchorPoint::Left)))
            .or_else(|| target_x(target(AnchorPoint::BottomLeft))),
        right_x: target_x(target(AnchorPoint::TopRight))
            .or_else(|| target_x(target(AnchorPoint::Right)))
            .or_else(|| target_x(target(AnchorPoint::BottomRight))),
        top_y: target_y(target(AnchorPoint::TopLeft))
            .or_else(|| target_y(target(AnchorPoint::Top)))
            .or_else(|| target_y(target(AnchorPoint::TopRight))),
        bottom_y: target_y(target(AnchorPoint::BottomLeft))
            .or_else(|| target_y(target(AnchorPoint::Bottom)))
            .or_else(|| target_y(target(AnchorPoint::BottomRight))),
        center_x: target_x(target(AnchorPoint::Top))
            .or_else(|| target_x(target(AnchorPoint::Center)))
            .or_else(|| target_x(target(AnchorPoint::Bottom))),
        center_y: target_y(target(AnchorPoint::Left))
            .or_else(|| target_y(target(AnchorPoint::Center)))
            .or_else(|| target_y(target(AnchorPoint::Right))),
    }
}

fn anchor_point_slot(point: AnchorPoint) -> usize {
    match point {
        AnchorPoint::TopLeft => 0,
        AnchorPoint::Top => 1,
        AnchorPoint::TopRight => 2,
        AnchorPoint::Left => 3,
        AnchorPoint::Center => 4,
        AnchorPoint::Right => 5,
        AnchorPoint::BottomLeft => 6,
        AnchorPoint::Bottom => 7,
        AnchorPoint::BottomRight => 8,
    }
}

fn target_x(target: Option<(f32, f32)>) -> Option<f32> {
    target.map(|(x, _)| x)
}

fn target_y(target: Option<(f32, f32)>) -> Option<f32> {
    target.map(|(_, y)| y)
}

fn compute_rect_from_edges(
    registry: &WidgetRegistry,
    edges: AnchorEdges,
    frame: &crate::widget::Frame,
    parent_rect: LayoutRect,
    scale: f32,
) -> LayoutRect {
    if let (Some(left), Some(right), Some(top), Some(bottom)) =
        (edges.left_x, edges.right_x, edges.top_y, edges.bottom_y)
    {
        let (x, end_x) = if left > right {
            (right, left)
        } else {
            (left, right)
        };
        let (y, end_y) = if top > bottom {
            (bottom, top)
        } else {
            (top, bottom)
        };
        return LayoutRect::new(x, y, end_x - x, end_y - y);
    }
    let horizontal = resolve_axis_layout(
        edges.left_x,
        edges.right_x,
        edges.center_x,
        positive_size(registry.round_layout_dimension(frame, frame.width)),
        scale,
        parent_rect.x,
        parent_rect.width,
    );
    let vertical = resolve_axis_layout(
        edges.top_y,
        edges.bottom_y,
        edges.center_y,
        vertical_layout_size(registry, frame),
        scale,
        parent_rect.y,
        parent_rect.height,
    );

    rect_from_axis_layouts(horizontal, vertical)
}

fn positive_size(size: f32) -> Option<f32> {
    (size > 0.0).then_some(size)
}

fn intrinsic_layout_height(frame: &crate::widget::Frame) -> f32 {
    let scroll_height = frame
        .editbox_presentation
        .as_ref()
        .and_then(|presentation| presentation.scroll_content_height);
    frame.height.max(scroll_height.unwrap_or(0.0))
}

fn vertical_layout_size(registry: &WidgetRegistry, frame: &crate::widget::Frame) -> Option<f32> {
    let height = registry.round_layout_dimension(frame, intrinsic_layout_height(frame));
    if frame.fits_simple_html_contents() {
        return Some(height);
    }
    positive_size(height)
}

fn rect_from_axis_layouts(horizontal: AxisLayout, vertical: AxisLayout) -> LayoutRect {
    LayoutRect {
        x: horizontal.position,
        y: vertical.position,
        width: horizontal.size,
        height: vertical.size,
    }
}

struct AxisLayout {
    position: f32,
    size: f32,
}

fn resolve_axis_layout(
    start: Option<f32>,
    end: Option<f32>,
    center: Option<f32>,
    explicit_size: Option<f32>,
    scale: f32,
    parent_start: f32,
    parent_size: f32,
) -> AxisLayout {
    let (start, end) = if explicit_size.is_none() {
        complete_axis_bounds(start, end, center)
    } else {
        (start, end)
    };
    let (start, end) = normalize_bounds(start, end);
    let size = resolve_axis_size(start, end, explicit_size.unwrap_or_default(), scale);
    let position = resolve_axis_position(start, end, center, size, parent_start, parent_size);
    AxisLayout { position, size }
}

// An unset dimension can be constrained by an edge and the center as well
// as by two opposite edges (e.g. ChromieTimeFrame.Title: LEFT and TOP).
fn complete_axis_bounds(
    start: Option<f32>,
    end: Option<f32>,
    center: Option<f32>,
) -> (Option<f32>, Option<f32>) {
    match (start, end, center) {
        (Some(left), None, Some(mid)) if mid >= left => (Some(left), Some(2.0 * mid - left)),
        (None, Some(right), Some(mid)) if mid <= right => (Some(2.0 * mid - right), Some(right)),
        _ => (start, end),
    }
}

fn normalize_bounds(start: Option<f32>, end: Option<f32>) -> (Option<f32>, Option<f32>) {
    match (start, end) {
        (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
        _ => (start, end),
    }
}

fn resolve_axis_size(start: Option<f32>, end: Option<f32>, explicit_size: f32, scale: f32) -> f32 {
    match (start, end) {
        (Some(start), Some(end)) => end - start,
        _ if explicit_size > 0.0 => explicit_size * scale,
        _ => 0.0,
    }
}

fn resolve_axis_position(
    start: Option<f32>,
    end: Option<f32>,
    center: Option<f32>,
    size: f32,
    parent_start: f32,
    parent_size: f32,
) -> f32 {
    start
        .or_else(|| end.map(|end| end - size))
        .or_else(|| center.map(|center| center - size / 2.0))
        .unwrap_or_else(|| parent_start + (parent_size - size) / 2.0)
}

fn resolve_single_anchor(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    parent_rect: LayoutRect,
    eff_scale: f32,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> LayoutRect {
    let anchor = &frame.anchors[0];
    let width = registry.round_layout_dimension(frame, frame.width) * eff_scale;
    let height = registry.round_layout_dimension(frame, intrinsic_layout_height(frame)) * eff_scale;

    let relative_rect = relative_anchor_rect(
        registry,
        frame,
        anchor,
        parent_rect,
        screen_width,
        screen_height,
        cache,
    );
    let (target_x, target_y) = resolve_anchor_target(registry, frame, anchor, relative_rect);
    let (frame_x, frame_y) =
        frame_position_from_anchor(anchor.point, target_x, target_y, width, height);

    LayoutRect {
        x: frame_x,
        y: frame_y,
        width,
        height,
    }
}

pub fn compute_frame_rect_cached(
    registry: &WidgetRegistry,
    id: u64,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> CachedFrameLayout {
    if cache.generation == 0 {
        cache.generation = 1;
        cache
            .slots
            .resize_with(registry.slot_capacity(), Default::default);
    }
    if let Some(cached) = cache.get(id) {
        return cached;
    }
    // The cached sentinel also marks in-progress frames: recursive lookups
    // return it above, so no separate visiting set is needed.
    // Break parent/anchor cycles. Real WoW tolerates invalid layout graphs
    // without recursing forever; the unresolved edge falls back to zero rect
    // for the recursive leg, then the outer frame result overwrites it.
    cache.insert(id, missing_frame_layout());

    let result =
        if id == crate::widget::clamp_geometry::COORDINATE_ROOT as u64 && registry.retail_clamp {
            coordinate_root_layout(screen_width, screen_height)
        } else if let Some(frame) = registry.get(id) {
            resolve_uncached_frame_layout(registry, id, frame, screen_width, screen_height, cache)
        } else {
            missing_frame_layout()
        };
    cache_layout_result(cache, id, result)
}

fn coordinate_root_layout(screen_width: f32, screen_height: f32) -> CachedFrameLayout {
    CachedFrameLayout {
        rect: full_screen_rect(screen_width, screen_height),
        rect_valid: true,
        anchor_invalidated: false,
        eff_scale: 1.0,
    }
}

fn authored_layout_scale(registry: &WidgetRegistry, frame: &crate::widget::Frame) -> f32 {
    frame.anim_scale.map_or(frame.effective_scale, |animation| {
        if frame.ignore_parent_scale {
            animation.local_scale
        } else {
            animation.local_scale
                * frame
                    .parent_id
                    .and_then(|id| registry.get(id))
                    .map_or(1., |p| p.effective_scale)
        }
    })
}

fn resolve_uncached_frame_layout(
    registry: &WidgetRegistry,
    id: u64,
    frame: &crate::widget::Frame,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> CachedFrameLayout {
    if is_root_screen_frame(frame, id) {
        return root_frame_layout(frame, screen_width, screen_height);
    }

    let parent_rect = resolve_parent_rect(registry, frame, screen_width, screen_height, cache);
    let scale = frame.effective_scale;
    let layout_scale = authored_layout_scale(registry, frame);
    if let Some(parent) = frame.parent_id
        && matches!(
            frame.widget_type,
            WidgetType::Texture | WidgetType::FontString
        )
        && frame.anim_scale.is_none()
        && frame.anim_offset_x == 0.
        && frame.anim_offset_y == 0.
        && !frame.effective_screen_clamp(registry.retail_clamp)
        && let [first, last] = frame.anchors.as_slice()
        && first.point == AnchorPoint::TopLeft
        && last.point == AnchorPoint::BottomRight
        && [first, last].iter().all(|a| {
            a.relative_point == a.point
                && a.relative_to_id.map(|id| id as u64) == Some(parent)
                && a.x_offset == 0.
                && a.y_offset == 0.
        })
        && parent_rect.width >= 0.
        && parent_rect.height >= 0.
    {
        // Preserve the two rounded edge subtractions performed by the general solver.
        let rect = LayoutRect::new(
            parent_rect.x,
            parent_rect.y,
            (parent_rect.x + parent_rect.width) - parent_rect.x,
            (parent_rect.y + parent_rect.height) - parent_rect.y,
        );
        let (rect_valid, anchor_invalidated) = cached_target_rect_status(registry, parent, cache);
        return CachedFrameLayout {
            rect,
            rect_valid,
            anchor_invalidated,
            eff_scale: scale,
        };
    }
    let mut base_rect = resolve_frame_layout_rect(
        registry,
        frame,
        parent_rect,
        layout_scale,
        screen_width,
        screen_height,
        cache,
    );
    if let Some(animation) = frame.anim_scale {
        base_rect.x +=
            animation.origin_shift[0] * base_rect.width + animation.offset_shift[0] * layout_scale;
        base_rect.y +=
            animation.origin_shift[1] * base_rect.height + animation.offset_shift[1] * layout_scale;
        base_rect.width *= animation.factors[0];
        base_rect.height *= animation.factors[1];
    }
    let mut rect = apply_frame_layout_adjustments(
        base_rect,
        registry,
        frame,
        scale,
        screen_width,
        screen_height,
        cache,
    );
    maybe_clamp_frame_rect(registry, frame, &mut rect, screen_width, screen_height);

    let (rect_valid, anchor_invalidated) = frame_rect_status(registry, frame, id, cache);
    CachedFrameLayout {
        rect,
        rect_valid,
        anchor_invalidated,
        eff_scale: scale,
    }
}

fn missing_frame_layout() -> CachedFrameLayout {
    CachedFrameLayout {
        rect: LayoutRect::default(),
        rect_valid: false,
        anchor_invalidated: true,
        eff_scale: 1.0,
    }
}

fn root_frame_layout(
    frame: &crate::widget::Frame,
    screen_width: f32,
    screen_height: f32,
) -> CachedFrameLayout {
    CachedFrameLayout {
        rect: full_screen_rect(screen_width, screen_height),
        rect_valid: true,
        anchor_invalidated: false,
        eff_scale: frame.effective_scale,
    }
}

fn cached_target_rect_status(
    registry: &WidgetRegistry,
    target_id: u64,
    cache: &LayoutCache,
) -> (bool, bool) {
    let Some(target) = cache.get(target_id) else {
        return (false, false);
    };
    let anchor_invalidated = target.anchor_invalidated && registry.is_rect_dirty(target_id);
    (target.rect_valid && !anchor_invalidated, anchor_invalidated)
}

fn frame_rect_status(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    id: u64,
    cache: &LayoutCache,
) -> (bool, bool) {
    if is_root_screen_frame(frame, id) {
        return (true, false);
    }
    let has_layout_anchor = frame_has_layout_anchor(registry, frame, id)
        || layout_slider_thumb::has_sized_slider_thumb_binding(registry, frame);
    if !has_layout_anchor {
        return (false, false);
    }

    let (has_geometry_source, targets_valid, anchor_invalidated) =
        read_frame_anchor_target_status(registry, frame, cache);
    let has_position = !has_single_anchor_without_size(registry, frame);
    let rect_valid = has_geometry_source && targets_valid && has_position;
    (rect_valid, anchor_invalidated)
}

fn read_frame_anchor_target_status(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    cache: &LayoutCache,
) -> (bool, bool, bool) {
    let mut has_geometry_source = false;
    let mut targets_valid = true;
    let mut anchor_invalidated = false;
    if frame.anchors.is_empty() {
        if let Some(parent_id) = frame.parent_id {
            has_geometry_source = true;
            (targets_valid, anchor_invalidated) =
                cached_target_rect_status(registry, parent_id, cache);
        }
    } else {
        for anchor in &frame.anchors {
            has_geometry_source = true;
            let (target_valid, target_invalidated) =
                frame_anchor_target_rect_status(registry, frame, anchor, cache);
            targets_valid &= target_valid;
            anchor_invalidated |= target_invalidated;
        }
    }
    (has_geometry_source, targets_valid, anchor_invalidated)
}

fn frame_anchor_target_rect_status(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    anchor: &Anchor,
    cache: &LayoutCache,
) -> (bool, bool) {
    if anchor.relative_to_id.is_none() && anchor.relative_to.is_some() {
        return (false, false);
    }
    let target_id = anchor
        .relative_to_id
        .map(|target_id| target_id as u64)
        .or(frame.parent_id);
    let Some(target_id) = target_id else {
        return (true, false);
    };
    cached_target_rect_status(registry, target_id, cache)
}

fn has_single_anchor_without_size(registry: &WidgetRegistry, frame: &crate::widget::Frame) -> bool {
    // R88az z3 verifies an ordinary zero-size Frame, not a FontString.
    // INFERRED (R88h108, exact Retail 70783 TextureAndText widget with empty
    // text): an anchored FontString has coincident edges when its text
    // extent is zero. The native empty-text geometry result remains unknown.
    let text_extent = registry.retail_clamp && frame.widget_type == WidgetType::FontString;
    !text_extent && frame.anchors.len() == 1 && frame.width == 0.0 && frame.height == 0.0
}

fn cache_layout_result(
    cache: &mut LayoutCache,
    id: u64,
    result: CachedFrameLayout,
) -> CachedFrameLayout {
    cache.insert(id, result);
    result
}

fn is_root_screen_frame(frame: &crate::widget::Frame, id: u64) -> bool {
    frame.name.as_deref() == Some("UIParent") || (frame.parent_id.is_none() && id == 1)
}

fn full_screen_rect(screen_width: f32, screen_height: f32) -> LayoutRect {
    LayoutRect {
        x: 0.0,
        y: 0.0,
        width: screen_width,
        height: screen_height,
    }
}

fn resolve_parent_rect(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> LayoutRect {
    frame
        .parent_id
        .map(|parent_id| {
            compute_frame_rect_cached(registry, parent_id, screen_width, screen_height, cache).rect
        })
        .unwrap_or_else(|| full_screen_rect(screen_width, screen_height))
}

fn resolve_frame_layout_rect(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    parent_rect: LayoutRect,
    scale: f32,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> LayoutRect {
    if frame.anchors.is_empty() {
        return anchorless_rect(registry, frame, parent_rect, scale);
    }
    if frame.anchors.len() >= 2 {
        let edges = resolve_multi_anchor_edges(
            registry,
            frame,
            parent_rect,
            screen_width,
            screen_height,
            cache,
        );
        return compute_rect_from_edges(registry, edges, frame, parent_rect, scale);
    }
    resolve_single_anchor(
        registry,
        frame,
        parent_rect,
        scale,
        screen_width,
        screen_height,
        cache,
    )
}

fn anchorless_rect(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    parent_rect: LayoutRect,
    scale: f32,
) -> LayoutRect {
    if let Some(rect) = layout_slider_thumb::slider_thumb_rect(registry, frame, parent_rect) {
        return rect;
    }
    let width = registry.round_layout_dimension(frame, frame.width) * scale;
    let height = registry.round_layout_dimension(frame, intrinsic_layout_height(frame)) * scale;
    if width == 0.0 && height == 0.0 && is_statusbar_bar_child(registry, frame) {
        return parent_rect;
    }
    LayoutRect {
        x: parent_rect.x,
        y: parent_rect.y,
        width,
        height,
    }
}

fn is_statusbar_bar_child(registry: &WidgetRegistry, frame: &crate::widget::Frame) -> bool {
    frame
        .parent_id
        .and_then(|id| registry.get(id))
        .is_some_and(|parent| parent.statusbar_bar_id == Some(frame.id))
}

fn apply_frame_layout_adjustments(
    mut rect: LayoutRect,
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    scale: f32,
    screen_width: f32,
    screen_height: f32,
    cache: &mut LayoutCache,
) -> LayoutRect {
    rect.x += frame.anim_offset_x;
    rect.y += frame.anim_offset_y;
    if let Some(line_rect) =
        resolve_line_frame_rect(frame, registry, scale, screen_width, screen_height, cache)
    {
        return line_rect;
    }
    rect
}

fn maybe_clamp_frame_rect(
    registry: &WidgetRegistry,
    frame: &crate::widget::Frame,
    rect: &mut LayoutRect,
    screen_width: f32,
    screen_height: f32,
) {
    if frame.effective_screen_clamp(registry.retail_clamp) && rect.width > 0.0 && rect.height > 0.0
    {
        clamp_rect_to_screen(
            registry.retail_clamp,
            rect,
            screen_width,
            screen_height,
            frame.clamp_rect_insets,
            frame.effective_scale,
        );
    }
}

pub fn compute_frame_rect(
    registry: &WidgetRegistry,
    id: u64,
    screen_width: f32,
    screen_height: f32,
) -> LayoutRect {
    let cache = &mut registry.layout_pass.borrow_mut().cache;
    cache.reset(registry.slot_capacity());
    compute_frame_rect_cached(registry, id, screen_width, screen_height, cache).rect
}

fn clamp_rect_to_screen(
    retail: bool,
    rect: &mut LayoutRect,
    screen_w: f32,
    screen_h: f32,
    (left, right, top, bottom): (f32, f32, f32, f32),
    effective_scale: f32,
) {
    use crate::widget::clamp_geometry::retail_inset_to_public;

    let [left, right, top, bottom] =
        [left, right, top, bottom].map(|v| if retail { retail_inset_to_public(v) } else { v });
    let left_edge = -left * effective_scale;
    let right_edge = screen_w - right * effective_scale;
    let top_edge = top * effective_scale;
    let bottom_edge = screen_h + bottom * effective_scale;

    if retail {
        retail_clamp_rect(rect, left_edge, right_edge, top_edge, bottom_edge);
    } else {
        legacy_clamp_horizontal(rect, screen_w, left_edge, right_edge);
        legacy_clamp_vertical(rect, screen_h, top_edge, bottom_edge);
    }
}

fn retail_clamp_rect(rect: &mut LayoutRect, left: f32, right: f32, top: f32, bottom: f32) {
    // Y grows downward, so the native bottom correction moves y up
    // and the top correction moves y down.
    if rect.x < left {
        rect.x = left;
    }
    if rect.y + rect.height > bottom {
        rect.y = bottom - rect.height;
    }
    if rect.x + rect.width > right {
        rect.x = right - rect.width;
    }
    if rect.y < top {
        rect.y = top;
    }
}

fn legacy_clamp_horizontal(rect: &mut LayoutRect, width: f32, left: f32, right: f32) {
    if rect.width >= width {
        rect.x = 0.0;
    } else {
        if rect.x < left {
            rect.x = left;
        }
        if rect.x + rect.width > right {
            rect.x = right - rect.width;
        }
    }
}

fn legacy_clamp_vertical(rect: &mut LayoutRect, height: f32, top: f32, bottom: f32) {
    if rect.height >= height {
        rect.y = 0.0;
    } else {
        // Native checks the bottom boundary before the top boundary.
        if rect.y + rect.height > bottom {
            rect.y = bottom - rect.height;
        }
        if rect.y < top {
            rect.y = top;
        }
    }
}

pub fn anchor_position(point: AnchorPoint, x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
    match point {
        AnchorPoint::TopLeft => (x, y),
        AnchorPoint::Top => (x + w / 2.0, y),
        AnchorPoint::TopRight => (x + w, y),
        AnchorPoint::Left => (x, y + h / 2.0),
        AnchorPoint::Center => (x + w / 2.0, y + h / 2.0),
        AnchorPoint::Right => (x + w, y + h / 2.0),
        AnchorPoint::BottomLeft => (x, y + h),
        AnchorPoint::Bottom => (x + w / 2.0, y + h),
        AnchorPoint::BottomRight => (x + w, y + h),
    }
}

pub fn frame_position_from_anchor(
    point: AnchorPoint,
    anchor_x: f32,
    anchor_y: f32,
    w: f32,
    h: f32,
) -> (f32, f32) {
    match point {
        AnchorPoint::TopLeft => (anchor_x, anchor_y),
        AnchorPoint::Top => (anchor_x - w / 2.0, anchor_y),
        AnchorPoint::TopRight => (anchor_x - w, anchor_y),
        AnchorPoint::Left => (anchor_x, anchor_y - h / 2.0),
        AnchorPoint::Center => (anchor_x - w / 2.0, anchor_y - h / 2.0),
        AnchorPoint::Right => (anchor_x - w, anchor_y - h / 2.0),
        AnchorPoint::BottomLeft => (anchor_x, anchor_y - h),
        AnchorPoint::Bottom => (anchor_x - w / 2.0, anchor_y - h),
        AnchorPoint::BottomRight => (anchor_x - w, anchor_y - h),
    }
}

/// Measure in device pixels, then return the local coordinates used by frame layout and Lua.
pub(crate) fn font_string_metrics(
    f: &crate::widget::Frame,
    text: &str,
    max_width: Option<f32>,
    measurer: &dyn crate::TextMeasurer,
) -> crate::TextMetrics {
    let scale = f.effective_scale.max(f32::EPSILON);
    let m = measurer.measure(&crate::TextMeasureRequest {
        text,
        font_key: f.font.as_deref().unwrap_or("default"),
        font_height: (f.font_size * scale * f.text_scale as f32).max(1.),
        line_spacing: f.text_line_spacing * scale,
        justify_h: f.justify_h,
        max_width: max_width.map(|w| w * scale),
        word_wrap: f.word_wrap && max_width.is_some(),
    });
    crate::TextMetrics {
        width: m.width / scale,
        height: m.height / scale,
        baseline: m.baseline / scale,
        ..m
    }
}

pub(crate) fn measure_font_string(
    f: &mut crate::widget::Frame,
    measurer: &dyn crate::TextMeasurer,
) {
    let wrap = !f.width_is_text_auto && f.width > 0.;
    let measured = font_string_metrics(
        f,
        f.text.as_deref().unwrap_or_default(),
        wrap.then_some(f.width),
        measurer,
    );
    if !wrap {
        f.width = measured.width;
        f.width_is_text_auto = true;
    }
    if f.height <= 0. || f.height_is_text_auto {
        f.height = measured.height;
        f.height_is_text_auto = true;
    }
}

pub fn char_to_byte_index(s: &str, char_pos: usize) -> usize {
    s.char_indices()
        .nth(char_pos)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}
