// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/widget/registry/mod.rs, GPL-3.0-only).
//! Session widget registry for tracking all widgets.

mod anchor;
mod anchor_edits;
mod arena;
mod pixel_scale;
mod screen_clamp;
mod size_changes;

pub(crate) use size_changes::has_queryable_rect;
mod storage;

use super::Frame;
use crate::fx_hash::{FxHashMap, FxHashSet};
pub use anchor::AnchorCyclePath;
use arena::WidgetArena;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RenderDirtySource {
    pub frame_id: u64,
    pub method: &'static str,
}

#[derive(Debug, Default)]
pub struct RenderDirtyBatch {
    pub strata_mask: u16,
    pub frame_ids: Option<HashSet<u64>>,
    pub sources: HashMap<u64, HashSet<RenderDirtySource>>,
}

/// Registry of all widgets in the UI.
#[derive(Debug)]
pub struct WidgetRegistry {
    last_widget_id: u64,
    last_region_order: u64,
    pub(crate) retail_clamp: bool,
    layout_pixel_scale: pixel_scale::LayoutPixelScale,
    /// Widgets by ID.
    widgets: WidgetArena,
    /// Widget IDs by name.
    names: FxHashMap<String, u64>,
    /// Registered widget IDs in creation order.
    ordered_ids: Vec<u64>,
    /// Root widget IDs (`parent_id == None`) in ascending ID order.
    root_ids: BTreeSet<u64>,
    /// Monotonic counter bumped whenever widget geometry/hierarchy/input state may change.
    hit_epoch: u64,
    /// Monotonic counter bumped whenever any visible/rendered widget property may change.
    visual_epoch: Cell<u64>,
    /// Monotonic counter bumped whenever widget visibility/parentage/on_update_mode changes.
    visibility_epoch: u64,
    /// Existing parent-child edges for O(1) duplicate checks.
    child_links: FxHashSet<(u64, u64)>,
    /// Reverse event index for frames registered for a specific event.
    event_listeners: FxHashMap<String, FxHashSet<u64>>,
    /// Reverse event index for frames registered for every event.
    all_event_listeners: FxHashSet<u64>,
    /// Frame IDs whose visual properties changed since last render.
    render_dirty_ids: RefCell<FxHashSet<u64>>,
    /// Dirty provenance captured while a specific script/method is running.
    render_dirty_sources: RefCell<FxHashMap<u64, FxHashSet<RenderDirtySource>>>,
    /// Current source context for dirty attribution.
    current_dirty_source: RefCell<Option<RenderDirtySource>>,
    /// Reverse index: target_id -> set of frame IDs anchored to it.
    pub(super) anchor_dependents: FxHashMap<u64, HashSet<u64>>,
    /// Retail notification/propagation order, separate from the dirty index.
    pub(super) ordered_anchor_dependents: FxHashMap<u64, Vec<u64>>,
    /// Forward index: frame_id -> set of target IDs it is anchored to.
    pub(super) frame_anchor_targets: FxHashMap<u64, FxHashSet<u64>>,
    /// Frames with `rect_dirty = true`, for fast lookup in `ensure_layout_rects`.
    rect_dirty_ids: FxHashSet<u64>,
    /// Layout roots whose hit-grid entries must be repaired even after layout resolves.
    hit_grid_dirty_ids: FxHashSet<u64>,
    /// Frames with `layout_rect = None` that need layout computation.
    pending_layout_ids: FxHashSet<u64>,
    /// True after `clear_all_layout_rects()` so layout only walks currently visible frames.
    all_layout_cleared: bool,
    /// Cooldown widget IDs, so per-tick cooldown checks skip the full registry.
    cooldown_ids: Vec<u64>,
    /// EditBox widget IDs, so presentation updates skip the full registry.
    editbox_ids: Vec<u64>,
    /// Pre-edit anchor state for frames anchor-edited since the last dirty read.
    anchor_edit_baselines: RefCell<FxHashMap<u64, anchor_edits::AnchorEditBaseline>>,
    pub(crate) layout_pass: RefCell<crate::layout::LayoutPass>,
    rect_resolver: Option<fn(&WidgetRegistry, u64) -> Option<super::LayoutRect>>,
    /// Script-capable frames whose resolved size changed since the last OnSizeChanged dispatch.
    size_changed_ids: FxHashSet<u64>,
    /// Stage 1 pre-layout property tree (displayed, effective_alpha, effective_scale, scroll_offset).
    property_tree: super::PropertyTree,
}

impl Default for WidgetRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl WidgetRegistry {
    /// Retail forbids addon layout scripts on this frame and its layout dependents.
    pub(crate) fn restrict_layout_scripts(&mut self, id: u64) {
        const LAYOUT: u64 = crate::widget::UNTRUSTED_LAYOUT_SCRIPT_EXECUTION;
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let Some(frame) = self.widgets.get_mut(&id) else {
                continue;
            };
            if frame.inheritable_forbidden_aspects_layout & LAYOUT != 0 {
                continue;
            }
            frame.forbidden_aspects |= LAYOUT | 1;
            frame.inheritable_forbidden_aspects_parent |= LAYOUT;
            frame.inheritable_forbidden_aspects_layout |= LAYOUT;
            pending.extend_from_slice(&frame.children);
            if let Some(dependents) = self.anchor_dependents.get(&id) {
                pending.extend(dependents);
            }
        }
    }

    pub fn new() -> Self {
        Self::for_channel(lychee_core::ChannelId::Retail)
    }

    pub fn for_profile(profile: &crate::RuntimeProfile) -> Self {
        Self::for_channel(profile.channel)
    }

    fn for_channel(channel: lychee_core::ChannelId) -> Self {
        Self {
            last_widget_id: 0,
            last_region_order: 0,
            retail_clamp: channel == lychee_core::ChannelId::Retail,
            layout_pixel_scale: pixel_scale::LayoutPixelScale::default(),
            widgets: WidgetArena::default(),
            names: FxHashMap::default(),
            ordered_ids: Vec::new(),
            root_ids: BTreeSet::new(),
            hit_epoch: 0,
            visual_epoch: Cell::new(0),
            visibility_epoch: 0,
            child_links: FxHashSet::default(),
            event_listeners: FxHashMap::default(),
            all_event_listeners: FxHashSet::default(),
            render_dirty_ids: RefCell::new(FxHashSet::default()),
            render_dirty_sources: RefCell::new(FxHashMap::default()),
            current_dirty_source: RefCell::new(None),
            anchor_dependents: FxHashMap::default(),
            ordered_anchor_dependents: FxHashMap::default(),
            frame_anchor_targets: FxHashMap::default(),
            rect_dirty_ids: FxHashSet::default(),
            hit_grid_dirty_ids: FxHashSet::default(),
            pending_layout_ids: FxHashSet::default(),
            all_layout_cleared: false,
            cooldown_ids: Vec::new(),
            editbox_ids: Vec::new(),
            anchor_edit_baselines: RefCell::new(FxHashMap::default()),
            layout_pass: Default::default(),
            rect_resolver: None,
            size_changed_ids: FxHashSet::default(),
            property_tree: super::PropertyTree::default(),
        }
    }

    /// Allocate a new draw order, including when a region moves within its layer.
    pub fn next_region_order(&mut self) -> u64 {
        self.last_region_order += 1;
        self.last_region_order
    }

    /// Assign the frame its ID and draw order, then index its parent, anchors and listeners.
    pub fn register(&mut self, mut widget: Frame) -> u64 {
        self.last_widget_id += 1;
        let id = self.last_widget_id;
        widget.id = id;
        widget.region_order = self.next_region_order();
        let parent = widget
            .parent_id
            .filter(|parent| self.widgets.contains_key(parent));
        widget.parent_id = parent;
        self.inherit_creation_state(&mut widget);
        if let Some(ref name) = widget.name {
            self.names.insert(name.clone(), id);
        }
        if widget.layout_rect.is_none() {
            self.pending_layout_ids.insert(id);
        }
        let children = std::mem::take(&mut widget.children);
        match widget.widget_type {
            super::WidgetType::Cooldown => {
                self.cooldown_ids.push(id);
            }
            super::WidgetType::EditBox => {
                self.editbox_ids.push(id);
            }
            _ => {}
        }
        for event in &widget.registered_events {
            self.event_listeners
                .entry(event.clone())
                .or_default()
                .insert(id);
        }
        if widget.register_all_events {
            self.all_event_listeners.insert(id);
        }
        let is_visible =
            widget.is_displayed() && parent.is_none_or(|p| self.is_ancestor_visible(p));
        self.widgets.insert(id, widget);
        self.ordered_ids.push(id);
        self.visibility_epoch = self.visibility_epoch.wrapping_add(1);
        if is_visible {
            self.hit_epoch = self.hit_epoch.wrapping_add(1);
            self.bump_visual_epoch();
        }
        if let Some(parent) = parent {
            self.add_child(parent, id);
        } else {
            self.root_ids.insert(id);
            self.sync_property_subtree(id);
        }
        for child in children {
            self.add_child(id, child);
        }
        self.resolve_named_anchor_targets_for_frame(id);
        id
    }

    fn inherit_creation_state(&self, widget: &mut Frame) {
        let Some(parent) = widget.parent_id.and_then(|id| self.widgets.get(&id)) else {
            return;
        };
        widget.full_lockdown |= parent.is_fully_locked_down();
        widget.access_allowed &= parent.access_allowed;

        // Native SetToDefaults is implied by every nonempty forbidden mask.
        const SET_TO_DEFAULTS: u64 = 1;
        let inherited = parent.inheritable_forbidden_aspects_parent;
        if inherited == 0 {
            return;
        }
        widget.forbidden_aspects |= inherited | SET_TO_DEFAULTS;
        widget.inheritable_forbidden_aspects_parent |= inherited;
        widget.inheritable_forbidden_aspects_layout |=
            inherited & parent.inheritable_forbidden_aspects_layout;
    }

    pub fn register_preserving_existing_name(&mut self, widget: Frame) -> u64 {
        let existing_name_binding = widget
            .name
            .as_ref()
            .and_then(|name| self.names.get(name).map(|id| (name.clone(), *id)));
        let id = self.register(widget);
        if let Some((name, existing_id)) = existing_name_binding {
            self.names.insert(name, existing_id);
        }
        id
    }

    pub(crate) fn slot_capacity(&self) -> usize {
        self.widgets.slots.len()
    }

    /// Get a widget by ID.
    pub fn get(&self, id: u64) -> Option<&Frame> {
        self.widgets.get(&id)
    }

    /// Get a mutable widget by ID. Does not mark dirty.
    ///
    /// Use for non-visual mutations (event registration, attributes, input
    /// config, animation offsets, layout cache, parent-child bookkeeping).
    /// For visual mutations, use `get_mut_visual()` instead.
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Frame> {
        self.hit_epoch = self.hit_epoch.wrapping_add(1);
        self.widgets.get_mut(&id)
    }

    /// Mutable access for layout cache updates without invalidating `HitGrid`.
    pub(crate) fn get_mut_layout(&mut self, id: u64) -> Option<&mut Frame> {
        self.widgets.get_mut(&id)
    }

    /// Get a mutable widget by ID and mark it visually dirty.
    ///
    /// Use when changing visual properties: texture, text, alpha, color,
    /// visibility, size, anchors, draw_layer, frame_strata, backdrop, etc.
    pub fn get_mut_visual(&mut self, id: u64) -> Option<&mut Frame> {
        self.record_visual_dirty(id);
        self.widgets.get_mut(&id)
    }

    /// Current structural/input cache epoch for invalidating cached `HitGrid`s.
    pub fn hit_epoch(&self) -> u64 {
        self.hit_epoch
    }

    pub fn bump_hit_epoch(&mut self) {
        self.hit_epoch = self.hit_epoch.wrapping_add(1);
        self.bump_visual_epoch();
    }

    pub(crate) fn bump_hit_epoch_only(&mut self) {
        self.hit_epoch = self.hit_epoch.wrapping_add(1);
    }

    pub fn visual_epoch(&self) -> u64 {
        self.visual_epoch.get()
    }

    pub fn bump_visual_epoch(&self) {
        self.visual_epoch
            .set(self.visual_epoch.get().wrapping_add(1));
    }

    pub fn visibility_epoch(&self) -> u64 {
        self.visibility_epoch
    }

    pub fn bump_visibility_epoch(&mut self) {
        self.visibility_epoch = self.visibility_epoch.wrapping_add(1);
    }

    /// Sync `PropertyTree` scroll/visibility properties for a scroll-child subtree
    /// and invalidate any external frames anchored to descendants of that subtree.
    pub fn sync_scroll_child_subtree(&mut self, child_root: u64) {
        self.sync_property_subtree(child_root);
        let mut subtree = HashSet::new();
        let mut stack = vec![child_root];
        while let Some(cur) = stack.pop() {
            if !subtree.insert(cur) {
                continue;
            }
            if let Some(f) = self.widgets.get(&cur) {
                stack.extend(f.children.iter().copied());
            }
        }
        let mut external = Vec::new();
        for &node in &subtree {
            if let Some(deps) = self.anchor_dependents.get(&node) {
                for &dep in deps {
                    if !subtree.contains(&dep) {
                        external.push(dep);
                    }
                }
            }
        }
        for dep in external {
            self.mark_rect_dirty(dep);
        }
    }

    /// Record a scroll offset change: invalidates `HitGrid` and visual output
    /// without re-running layout on the entire scrolled subtree.
    pub fn mark_scroll_dirty(&mut self, id: u64) {
        if let Some(scroll_child) = self.widgets.get(&id).map(|f| f.scroll_child_id) {
            self.hit_grid_dirty_ids.insert(id);
            if self.is_ancestor_visible(id) {
                self.hit_epoch = self.hit_epoch.wrapping_add(1);
            }
            self.record_visual_dirty(id);
            if let Some(child_root) = scroll_child {
                self.sync_scroll_child_subtree(child_root);
            }
        }
    }

    pub(crate) fn sync_root_membership(&mut self, id: u64, parent_id: Option<u64>) {
        if parent_id.is_some() {
            self.root_ids.remove(&id);
        } else if self.widgets.contains_key(&id) {
            self.root_ids.insert(id);
        }
        self.hit_epoch = self.hit_epoch.wrapping_add(1);
        self.visibility_epoch = self.visibility_epoch.wrapping_add(1);
        self.bump_visual_epoch();
    }

    /// Root widget IDs (`parent_id == None`) in ascending ID order.
    pub fn root_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.root_ids.iter().copied()
    }

    /// Mark a frame as visually dirty (needs re-render).
    ///
    /// Call after changing visual properties: texture, text, alpha, color,
    /// visibility, size, anchors, tex_coords, atlas, blend_mode, vertex_color,
    /// nine_slice, backdrop, rotation, desaturated.
    pub fn mark_visual_dirty(&self, id: u64) {
        self.record_visual_dirty(id);
    }

    /// Mark all frames as visually dirty (e.g. after screen resize).
    pub fn mark_all_visual_dirty(&self) {
        // Insert a sentinel value that consumers check via has_dirty_frames().
        // Avoids iterating all 50K frames just to insert their IDs.
        self.render_dirty_ids.borrow_mut().insert(u64::MAX);
        self.bump_visual_epoch();
    }

    pub fn set_render_dirty_source(&self, source: Option<RenderDirtySource>) {
        *self.current_dirty_source.borrow_mut() = source;
    }

    /// Set (or update) the name of a widget, updating the names index.
    pub fn set_name(&mut self, id: u64, name: String) {
        if let Some(frame) = self.widgets.get_mut(&id) {
            if let Some(old) = &frame.name
                && self.names.get(old) == Some(&id)
            {
                self.names.remove(old);
            }
            self.names.insert(name.clone(), id);
            frame.name = Some(name);
        }
    }

    /// Get a widget by name.
    pub fn get_by_name(&self, name: &str) -> Option<&Frame> {
        self.names.get(name).and_then(|id| self.widgets.get(id))
    }

    /// Get a widget ID by name.
    pub fn get_id_by_name(&self, name: &str) -> Option<u64> {
        self.names.get(name).copied()
    }

    /// Iterate all (id, name) pairs in the registry.
    pub fn named_frames(&self) -> impl Iterator<Item = (u64, &String)> {
        self.names.iter().map(|(name, &id)| (id, name))
    }

    /// Get all widgets registered for a specific event.
    /// Individual RegisterEvent listeners fire before RegisterAllEvents listeners.
    /// Within each group, frames fire in creation order (ascending ID).
    pub fn get_event_listeners(&self, event: &str) -> Vec<u64> {
        let listeners = self.event_listeners.get(event);
        let mut individual = listeners
            .map(|listeners| listeners.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        let mut all_events = self
            .all_event_listeners
            .iter()
            .copied()
            .filter(|id| !listeners.is_some_and(|set| set.contains(id)))
            .collect::<Vec<_>>();
        individual.sort_unstable();
        all_events.sort_unstable();
        individual.extend(all_events);
        individual
    }

    pub fn register_event_listener(&mut self, id: u64, event: &str) -> bool {
        let was_inserted = self
            .widgets
            .get_mut(&id)
            .map(|frame| frame.registered_events.insert(event.to_string()))
            .unwrap_or(false);
        if was_inserted {
            self.event_listeners
                .entry(event.to_string())
                .or_default()
                .insert(id);
        }
        was_inserted
    }

    /// Register `event` with `units` replacing any previous filter; an empty
    /// list stores no filter. Returns (newly registered, registration changed).
    pub fn register_unit_event_listener(
        &mut self,
        id: u64,
        event: &str,
        units: Vec<String>,
    ) -> (bool, bool) {
        let Some(frame) = self.widgets.get_mut(&id) else {
            return (false, false);
        };
        let was_inserted = frame.registered_events.insert(event.to_string());
        let previous = if units.is_empty() {
            frame.registered_unit_events.remove(event)
        } else {
            frame
                .registered_unit_events
                .insert(event.to_string(), units.clone())
        };
        let filter_changed = previous.unwrap_or_default() != units;
        if was_inserted {
            self.event_listeners
                .entry(event.to_string())
                .or_default()
                .insert(id);
        }
        (was_inserted, was_inserted || filter_changed)
    }

    /// Remove the unit filter of a registered event; true when one was removed.
    pub fn clear_unit_event_filter(&mut self, id: u64, event: &str) -> bool {
        self.widgets
            .get_mut(&id)
            .is_some_and(|frame| frame.registered_unit_events.remove(event).is_some())
    }

    pub fn unregister_event_listener(&mut self, id: u64, event: &str) -> bool {
        let was_removed = self
            .widgets
            .get_mut(&id)
            .map(|frame| {
                frame.registered_unit_events.remove(event);
                frame.registered_events.remove(event)
            })
            .unwrap_or(false);
        if was_removed {
            self.remove_event_listener_index(id, event);
        }
        was_removed
    }

    pub fn unregister_all_event_listeners(&mut self, id: u64) {
        let registered_events = self
            .widgets
            .get_mut(&id)
            .map(|frame| {
                let registered_events = frame.registered_events.iter().cloned().collect::<Vec<_>>();
                frame.registered_events.clear();
                frame.registered_unit_events.clear();
                frame.register_all_events = false;
                registered_events
            })
            .unwrap_or_default();
        for event in registered_events {
            self.remove_event_listener_index(id, &event);
        }
        self.all_event_listeners.remove(&id);
    }

    pub fn register_all_event_listener(&mut self, id: u64) {
        if let Some(frame) = self.widgets.get_mut(&id) {
            frame.register_all_events = true;
            self.all_event_listeners.insert(id);
        }
    }

    fn remove_event_listener_index(&mut self, id: u64, event: &str) {
        if let Some(listeners) = self.event_listeners.get_mut(event) {
            listeners.remove(&id);
            if listeners.is_empty() {
                self.event_listeners.remove(event);
            }
        }
    }

    /// Frame-family contexts terminate on their stored value; generic
    /// regions delegate to their parent. Other native specializations are unknown.
    pub(crate) fn has_window_movement_context(&self, mut current: Option<u64>) -> bool {
        while let Some(frame) = current.and_then(|id| self.get(id)) {
            if frame.has_frame_carrier() {
                return frame.has_window_movement_context;
            }
            current = frame.parent_id;
        }
        false
    }

    pub(crate) fn copy_window_movement_context(&mut self, child: u64, parent: Option<u64>) {
        if self.retail_clamp {
            let context = self.has_window_movement_context(parent);
            if let Some(frame) = self.widgets.get_mut(&child)
                && frame.has_frame_carrier()
            {
                frame.has_window_movement_context = context;
            }
        }
    }

    /// Add a child to a parent widget.
    pub fn add_child(&mut self, parent_id: u64, child_id: u64) {
        if !self.widgets.contains_key(&parent_id) || !self.widgets.contains_key(&child_id) {
            return;
        }
        // Reparenting under a descendant would make visibility and scale walks cyclic.
        let mut ancestor = Some(parent_id);
        while let Some(id) = ancestor {
            if id == child_id {
                return;
            }
            ancestor = self.widgets.get(&id).and_then(|frame| frame.parent_id);
        }
        self.reparent_child_if_needed(parent_id, child_id);
        let new_link = if let Some(parent) = self.widgets.get_mut(&parent_id)
            && self.child_links.insert((parent_id, child_id))
        {
            parent.children.push(child_id);
            true
        } else {
            false
        };
        if new_link {
            self.copy_window_movement_context(child_id, Some(parent_id));
        }
        self.sync_property_subtree(child_id);
    }

    pub fn detach_child(&mut self, id: u64) {
        if let Some(old) = self.get(id).and_then(|f| f.parent_id) {
            self.child_links.remove(&(old, id));
            if let Some(frame) = self.get_mut(old) {
                frame.children.retain(|v| *v != id);
                frame.children_keys.retain(|_, v| *v != id);
            }
            if let Some(frame) = self.get_mut(id) {
                frame.parent_id = None;
            }
            self.root_ids.insert(id);
            self.sync_property_subtree(id);
            self.mark_rect_dirty(id);
        }
    }

    fn reparent_child_if_needed(&mut self, parent_id: u64, child_id: u64) {
        let old_parent_id = self
            .widgets
            .get(&child_id)
            .and_then(|child| child.parent_id);
        if old_parent_id != Some(parent_id) {
            if let Some(old_parent_id) = old_parent_id {
                self.child_links.remove(&(old_parent_id, child_id));
                if let Some(old_parent) = self.widgets.get_mut(&old_parent_id) {
                    old_parent.children.retain(|&id| id != child_id);
                    old_parent
                        .children_keys
                        .retain(|_, mapped_id| *mapped_id != child_id);
                }
            }
            if let Some(child) = self.widgets.get_mut(&child_id) {
                child.parent_id = Some(parent_id);
            }
            self.root_ids.remove(&child_id);
            self.hit_epoch = self.hit_epoch.wrapping_add(1);
        }
    }

    /// Iterate over all widget IDs.
    pub fn iter_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.ordered_ids.iter().copied()
    }

    /// IDs of all registered `Cooldown` widgets.
    pub fn cooldown_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.cooldown_ids.iter().copied()
    }

    /// IDs of all registered `EditBox` widgets.
    pub(crate) fn iter_editbox_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.editbox_ids.iter().copied()
    }

    /// Invalidate font-dependent presentation caches without losing pending input events.
    pub(crate) fn invalidate_editbox_presentations(&mut self) {
        for id in &self.editbox_ids {
            if let Some(presentation) = self
                .widgets
                .get_mut(id)
                .and_then(|frame| frame.editbox_presentation.as_mut())
            {
                presentation.input = None;
                presentation.cursor_geometry = None;
            }
        }
    }

    pub fn storage_estimate_bytes(&self) -> usize {
        storage::registry_storage_estimate_bytes(self)
    }

    /// Collect unique texture paths from all visible frames.
    pub fn visible_texture_paths(&self) -> Vec<String> {
        let mut paths = FxHashSet::default();
        for frame in self.widgets.values() {
            if !self.is_ancestor_visible(frame.id) {
                continue;
            }
            for path in [
                &frame.texture,
                &frame.normal_texture,
                &frame.pushed_texture,
                &frame.highlight_texture,
                &frame.disabled_texture,
            ]
            .into_iter()
            .flatten()
            {
                paths.insert(path.as_str());
            }
        }
        let mut paths: Vec<_> = paths.into_iter().map(str::to_owned).collect();
        paths.sort_unstable();
        paths
    }

    pub fn next_enumerable_id_after(&self, after_id: u64) -> Option<u64> {
        let start = self.ordered_ids.partition_point(|&id| id <= after_id);
        self.ordered_ids[start..]
            .iter()
            .copied()
            .find(|id| self.widgets.get(id).is_some_and(|frame| !frame.forbidden))
    }

    /// Clear all cached layout rects (e.g. after screen resize).
    pub fn clear_all_layout_rects(&mut self) {
        self.pending_layout_ids.clear();
        self.rect_dirty_ids.clear();
        for (id, frame) in self.widgets.iter_mut() {
            frame.layout_rect = None;
            frame.rect_valid = false;
            frame.anchor_invalidated = false;
            if frame.parent_id.is_none() {
                self.pending_layout_ids.insert(id);
            }
        }
        self.all_layout_cleared = true;
        self.hit_epoch = self.hit_epoch.wrapping_add(1);
        self.mark_all_visual_dirty();
    }

    pub(crate) fn full_redraw_pending_without_source(&self) -> bool {
        self.current_dirty_source.borrow().is_none()
            && self.render_dirty_ids.borrow().contains(&u64::MAX)
    }

    pub(crate) fn take_all_layout_cleared(&mut self) -> bool {
        std::mem::replace(&mut self.all_layout_cleared, false)
    }

    /// Check whether any frames have been visually dirtied since last drain.
    pub fn has_dirty_frames(&self) -> bool {
        self.settle_anchor_edits();
        !self.render_dirty_ids.borrow().is_empty()
    }

    /// Drain the set of visually dirty frame IDs and return a per-strata
    /// bitmask indicating which strata contain dirty frames.
    ///
    /// Bit `i` is set when at least one dirty frame lives in strata index `i`.
    /// The sentinel `u64::MAX` (from `mark_all_visual_dirty`) produces the
    /// all-strata mask `(1 << COUNT) - 1`.
    pub fn take_render_dirty(&self) -> u16 {
        self.settle_anchor_edits();
        let mut ids = self.render_dirty_ids.borrow_mut();
        let (mask, _) = self.render_dirty_mask(&ids);
        ids.clear();
        self.render_dirty_sources.borrow_mut().clear();
        mask
    }

    /// Drain the dirty set, returning both the strata bitmask and the set of
    /// dirty frame IDs. Returns `None` for the ID set when the sentinel
    /// (`u64::MAX`) was present, signalling that a full rebuild is needed.
    pub fn take_render_dirty_with_ids(&self) -> (u16, Option<HashSet<u64>>) {
        let batch = self.take_render_dirty_batch();
        (batch.strata_mask, batch.frame_ids)
    }

    pub fn take_render_dirty_batch(&self) -> RenderDirtyBatch {
        self.settle_anchor_edits();
        let mut ids = self.render_dirty_ids.borrow_mut();
        let (strata_mask, full_rebuild) = self.render_dirty_mask(&ids);
        let frame_ids = if full_rebuild {
            ids.clear();
            None
        } else {
            Some(ids.drain().collect())
        };
        let sources = self
            .render_dirty_sources
            .borrow_mut()
            .drain()
            .map(|(id, sources)| (id, sources.into_iter().collect()))
            .collect();
        RenderDirtyBatch {
            strata_mask,
            frame_ids,
            sources,
        }
    }

    fn render_dirty_mask(&self, ids: &FxHashSet<u64>) -> (u16, bool) {
        let all_mask = (1u16 << super::FrameStrata::COUNT) - 1;
        let has_sentinel = ids.contains(&u64::MAX);
        if has_sentinel {
            return (all_mask, true);
        }

        let mut mask: u16 = 0;
        for &id in ids {
            mask |= self.strata_bit_for(id);
            if mask == all_mask {
                break;
            }
        }
        (mask, false)
    }

    /// Return the strata bitmask for a single frame ID.
    ///
    /// Regions (Texture, FontString, Line) use their parent's strata.
    fn strata_bit_for(&self, id: u64) -> u16 {
        let Some(f) = self.widgets.get(&id) else {
            return 0;
        };
        let strata = match f.widget_type {
            super::WidgetType::Texture
            | super::WidgetType::FontString
            | super::WidgetType::Line => f
                .parent_id
                .and_then(|pid| self.widgets.get(&pid))
                .map(|p| p.frame_strata)
                .unwrap_or(f.frame_strata),
            _ => f.frame_strata,
        };
        1u16 << strata.as_index()
    }

    /// Set a widget's visibility flag and mark it visually dirty.
    ///
    /// Prefer `SimState::set_frame_visible` which also updates the OnUpdate cache.
    pub fn set_visible(&mut self, id: u64, visible: bool) {
        let parent_visible = self
            .widgets
            .get(&id)
            .and_then(|f| f.parent_id)
            .is_none_or(|pid| self.is_ancestor_visible(pid));
        if let Some(f) = self.widgets.get_mut(&id)
            && f.visible != visible
        {
            f.visible = visible;
            self.visibility_epoch = self.visibility_epoch.wrapping_add(1);
            if parent_visible {
                self.hit_epoch = self.hit_epoch.wrapping_add(1);
                self.bump_visual_epoch();
            }
            if visible {
                self.rect_dirty_ids.insert(id);
            }
            self.render_dirty_ids.borrow_mut().insert(id);
            self.record_dirty_source(id);
            self.sync_property_subtree(id);
        }
    }

    /// Check if a frame and all its ancestors are visible (shown).
    ///
    /// Matches WoW's `IsVisible()` semantics: a frame is visible when its
    /// own `visible` flag is true AND all ancestors are visible. A roleset-
    /// filtered frame is never visible, regardless of its shown state. Alpha does
    /// NOT affect visibility — a frame with alpha=0 is still "visible" and
    /// receives OnUpdate, events, etc.
    #[inline]
    pub fn is_ancestor_visible(&self, id: u64) -> bool {
        self.property_tree.get(id).is_some_and(|p| p.displayed)
    }

    /// Read the resolved Stage 1 pre-layout properties for a widget in O(1).
    #[inline]
    pub fn pre_layout_properties(&self, id: u64) -> super::PreLayoutProperties {
        self.property_tree
            .get(id)
            .unwrap_or(super::PreLayoutProperties::MISSING)
    }

    #[inline]
    pub fn property_epoch(&self) -> u64 {
        self.property_tree.epoch()
    }

    /// Recompute Stage 1 [`PreLayoutProperties`] (`displayed`, `effective_alpha`,
    /// `effective_scale`, `scroll_offset`) for `root_id` and its descendants in a
    /// single top-down pass.
    pub fn sync_property_subtree(&mut self, root_id: u64) {
        let Some((parent_props, scroll_edge)) = self.widgets.get(&root_id).map(|f| {
            let Some(pid) = f.parent_id else {
                return (super::PreLayoutProperties::ROOT, (0.0f32, 0.0f32));
            };
            let parent_props = self
                .property_tree
                .get(pid)
                .unwrap_or(super::PreLayoutProperties::ROOT);
            let edge = self
                .widgets
                .get(&pid)
                .filter(|p| {
                    p.widget_type == super::WidgetType::ScrollFrame
                        && p.scroll_child_id == Some(root_id)
                })
                .map_or((0.0, 0.0), |p| {
                    (p.scroll_horizontal as f32, p.scroll_vertical as f32)
                });
            (parent_props, edge)
        }) else {
            return;
        };

        let mut stack = vec![(root_id, parent_props, scroll_edge)];
        let mut any_changed = false;
        while let Some((id, parent_props, (edge_dx, edge_dy))) = stack.pop() {
            let Some(f) = self.widgets.get_mut(&id) else {
                continue;
            };
            let displayed = parent_props.displayed && f.is_displayed();
            let effective_alpha = if f.ignore_parent_alpha {
                f.alpha
            } else {
                parent_props.effective_alpha * f.alpha
            };
            let effective_scale = if f.ignore_parent_scale {
                f.scale
            } else {
                parent_props.effective_scale * f.scale
            };
            let scroll_offset = (
                parent_props.scroll_offset.0 + edge_dx * effective_scale,
                parent_props.scroll_offset.1 + edge_dy * effective_scale,
            );
            f.effective_alpha = effective_alpha;
            f.effective_scale = effective_scale;
            let next = super::PreLayoutProperties {
                displayed,
                effective_alpha,
                effective_scale,
                scroll_offset,
            };
            let is_scroll = f.widget_type == super::WidgetType::ScrollFrame;
            let scroll_child_id = f.scroll_child_id;
            let scroll_h = f.scroll_horizontal as f32;
            let scroll_v = f.scroll_vertical as f32;
            let child_count = f.children.len();
            if child_count > 0 {
                stack.reserve(child_count);
                for &child_id in f.children.iter().rev() {
                    let child_edge = if is_scroll && scroll_child_id == Some(child_id) {
                        (scroll_h, scroll_v)
                    } else {
                        (0.0, 0.0)
                    };
                    stack.push((child_id, next, child_edge));
                }
            }
            let _ = f;
            let prev = self.property_tree.set(id, next);
            if prev.is_some_and(|p| next.visual_changed(p)) {
                any_changed = true;
                if next.displayed || prev.is_some_and(|p| p.displayed) {
                    self.bump_visual_epoch();
                }
                if next.displayed && prev.is_some_and(|p| next.transform_changed(p)) {
                    self.hit_epoch = self.hit_epoch.wrapping_add(1);
                }
                self.render_dirty_ids.borrow_mut().insert(id);
                self.record_dirty_source(id);
            }
        }
        if any_changed {
            self.property_tree.bump_epoch();
        }
    }

    /// Recompute Stage 1 [`PreLayoutProperties`] for every root subtree.
    pub fn sync_all_properties(&mut self) {
        let root_ids: Vec<u64> = self.root_ids.iter().copied().collect();
        for id in root_ids {
            self.sync_property_subtree(id);
        }
    }

    /// Mark a frame as rect-dirty root. O(1), no subtree walk.
    /// Descendants discover dirtiness lazily via `is_rect_dirty` ancestor walk.
    pub fn mark_rect_dirty(&mut self, id: u64) {
        if self.widgets.contains_key(&id) {
            self.rect_dirty_ids.insert(id);
            self.hit_grid_dirty_ids.insert(id);
            if self.is_ancestor_visible(id) {
                self.hit_epoch = self.hit_epoch.wrapping_add(1);
            }
            self.record_visual_dirty(id);
        }
    }

    /// Collect all frames that need layout resolution, walking only dirty roots,
    /// their subtrees, and transitive anchor dependents instead of all widgets.
    pub fn dirty_layout_ids(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        self.collect_dirty_layout_ids(&mut ids, &mut FxHashSet::default());
        ids
    }

    pub(crate) fn collect_dirty_layout_ids(
        &self,
        ids: &mut Vec<u64>,
        visited: &mut FxHashSet<u64>,
    ) {
        ids.clear();
        visited.clear();
        for &id in self.rect_dirty_ids.iter().chain(&self.pending_layout_ids) {
            if self.widgets.contains_key(&id) && visited.insert(id) {
                ids.push(id);
            }
        }
        let mut next = 0;
        while let Some(&id) = ids.get(next) {
            next += 1;
            if let Some(f) = self.get(id) {
                ids.extend(
                    f.children
                        .iter()
                        .copied()
                        .filter(|child| visited.insert(*child)),
                );
            }
            if let Some(deps) = self.anchor_dependents.get(&id) {
                ids.extend(deps.iter().copied().filter(|dep| visited.insert(*dep)));
            }
        }
        ids.sort_unstable();
    }

    pub fn drain_hit_grid_dirty(&mut self) -> HashSet<u64> {
        self.hit_grid_dirty_ids.drain().collect()
    }

    /// Whether the next layout pass can change one or more cached frame rects.
    pub fn has_pending_layout_work(&self) -> bool {
        !self.pending_layout_ids.is_empty() || !self.rect_dirty_ids.is_empty()
    }

    /// Snapshot pending layout roots before a layout pass drains them.
    pub fn pending_layout_roots(&self) -> Vec<u64> {
        let mut roots: FxHashSet<u64> = self.pending_layout_ids.clone();
        roots.extend(self.rect_dirty_ids.iter().copied());
        self.prune_descendant_layout_roots(roots)
    }

    fn prune_descendant_layout_roots(&self, roots: FxHashSet<u64>) -> Vec<u64> {
        let mut pruned: Vec<u64> = roots
            .iter()
            .copied()
            .filter(|id| !self.has_layout_root_ancestor(*id, &roots))
            .collect();
        pruned.sort_unstable();
        pruned
    }

    fn has_layout_root_ancestor(&self, id: u64, roots: &FxHashSet<u64>) -> bool {
        let mut current = self.widgets.get(&id).and_then(|frame| frame.parent_id);
        while let Some(parent_id) = current {
            if roots.contains(&parent_id) {
                return true;
            }
            current = self
                .widgets
                .get(&parent_id)
                .and_then(|frame| frame.parent_id);
        }
        false
    }

    pub fn is_rect_dirty_self(&self, id: u64) -> bool {
        self.rect_dirty_ids.contains(&id)
    }

    /// Check if a frame or any ancestor is rect-dirty.
    pub fn is_rect_dirty(&self, id: u64) -> bool {
        let mut current = Some(id);
        while let Some(cid) = current {
            if self.rect_dirty_ids.contains(&cid) {
                return true;
            }
            current = self.widgets.get(&cid).and_then(|f| f.parent_id);
        }
        false
    }

    /// Walk up the parent chain and collect all frame IDs (including `id`)
    /// that are in `rect_dirty_ids`. Returns in bottom-up order.
    pub fn collect_dirty_ancestor_roots(&self, id: u64) -> Vec<u64> {
        let mut roots = Vec::new();
        let mut current = Some(id);
        while let Some(cid) = current {
            if self.is_rect_dirty_self(cid) {
                roots.push(cid);
            }
            current = self.widgets.get(&cid).and_then(|f| f.parent_id);
        }
        roots
    }

    pub fn clear_rect_dirty(&mut self, id: u64) {
        self.rect_dirty_ids.remove(&id);
    }

    pub fn clear_rect_dirty_subtree(&mut self, id: u64) {
        self.rect_dirty_ids.remove(&id);
        let children = self
            .widgets
            .get(&id)
            .map(|f| f.children.clone())
            .unwrap_or_default();
        for child_id in children {
            self.clear_rect_dirty_subtree(child_id);
        }
    }

    pub(crate) fn clear_layout_work(&mut self) {
        self.rect_dirty_ids.clear();
        self.pending_layout_ids.clear();
    }

    pub fn drain_rect_dirty(&mut self) -> HashSet<u64> {
        self.rect_dirty_ids.drain().collect()
    }

    pub fn drain_pending_layout(&mut self) -> HashSet<u64> {
        self.pending_layout_ids.drain().collect()
    }

    pub fn mark_layout_resolved(&mut self, id: u64) {
        self.pending_layout_ids.remove(&id);
    }

    fn is_visibly_rendered(&self, id: u64) -> bool {
        id == u64::MAX
            || (self.is_ancestor_visible(id)
                && self
                    .widgets
                    .get(&id)
                    .is_some_and(|f| f.effective_alpha > 0.0 || !f.children.is_empty()))
    }

    fn record_dirty_source(&self, id: u64) {
        let Some(source) = self.current_dirty_source.borrow().clone() else {
            return;
        };
        self.render_dirty_sources
            .borrow_mut()
            .entry(id)
            .or_default()
            .insert(source);
    }

    fn record_visual_dirty(&self, id: u64) {
        if self.is_visibly_rendered(id) {
            self.bump_visual_epoch();
        }
        self.render_dirty_ids.borrow_mut().insert(id);
        self.record_dirty_source(id);
    }
}

#[cfg(test)]
mod tests;
