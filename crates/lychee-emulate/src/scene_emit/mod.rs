// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (iced_app/frame_collect, strata_emit and button_vis, GPL-3.0-only).
mod color_select;
mod minimap;
mod text;
mod texture;

use crate::{
    layout,
    widget::{AttributeValue, Color, DrawLayer, Frame, WidgetType},
    *,
};
pub(crate) use color_select::surfaces as color_select_surfaces;
pub(crate) use text::{clicked_link, edit_caret, edit_content};
/// Maps an asset name to a host slot. Source dimensions enable native-size tiling and
/// sliced loose images without any filesystem or GPU access in the simulator.
pub trait SceneTextureLookup {
    fn resolve(&mut self, path: &str) -> Option<u32>;
    fn dimensions(&self, _slot: u32) -> Option<[u32; 2]> {
        None
    }
}
impl<F: FnMut(&str) -> Option<u32>> SceneTextureLookup for F {
    fn resolve(&mut self, path: &str) -> Option<u32> {
        self(path)
    }
}
pub(crate) type Lookup<'a> = dyn SceneTextureLookup + 'a;

fn collect_visible_ids(s: &SimState) -> std::collections::HashSet<u64> {
    let mut visible = std::collections::HashSet::with_capacity(2048);
    let mut stack: Vec<u64> = s.widgets.root_ids().collect();
    while let Some(id) = stack.pop() {
        let Some(f) = s.widgets.get(id) else {
            continue;
        };
        if !f.is_displayed() {
            continue;
        }
        visible.insert(id);
        stack.extend_from_slice(&f.children);
    }
    visible
}

pub(crate) fn resolve_layout(s: &mut SimState) {
    if !s.widgets.has_pending_layout_work() {
        return;
    }
    let visible_dirty: Vec<u64> = if s.widgets.take_all_layout_cleared() {
        let _ = s.widgets.drain_rect_dirty();
        let _ = s.widgets.drain_pending_layout();
        let mut out: Vec<u64> = collect_visible_ids(s).into_iter().collect();
        out.sort_unstable();
        out
    } else {
        let dirty = s.widgets.dirty_layout_ids();
        let _ = s.widgets.drain_rect_dirty();
        let _ = s.widgets.drain_pending_layout();
        if dirty.len() > 256 {
            let visible_set = collect_visible_ids(s);
            let mut out = Vec::with_capacity(visible_set.len().min(dirty.len()));
            for id in dirty {
                if visible_set.contains(&id) {
                    out.push(id);
                } else if let Some(f) = s.widgets.get_mut_layout(id) {
                    f.layout_rect = None;
                    f.rect_valid = false;
                }
            }
            out
        } else {
            let mut out = Vec::with_capacity(dirty.len());
            for id in dirty {
                if s.widgets.is_ancestor_visible(id) {
                    out.push(id);
                } else if let Some(f) = s.widgets.get_mut_layout(id) {
                    f.layout_rect = None;
                    f.rect_valid = false;
                }
            }
            out
        }
    };

    // Measure all pending visible strings before resolving anchors which can reference a later sibling.
    for &id in &visible_dirty {
        if let Some(f) = s.widgets.get_mut_layout(id)
            && f.widget_type == WidgetType::FontString
        {
            layout::measure_font_string(f, s.text_measurer.as_ref());
        }
    }
    let mut cache = layout::LayoutCache::default();
    let mut any_moved = false;
    for id in visible_dirty {
        let layout = layout::compute_frame_rect_cached(
            &s.widgets,
            id,
            s.viewport.width,
            s.viewport.height,
            &mut cache,
        );
        let moved = if let Some(f) = s.widgets.get_mut_layout(id) {
            let prev_rect = f.layout_rect;
            let prev_valid = f.rect_valid;
            f.layout_rect = Some(layout.rect);
            f.rect_valid = layout.rect_valid;
            prev_rect != Some(layout.rect) || prev_valid != layout.rect_valid
        } else {
            false
        };
        if moved {
            any_moved = true;
            s.widgets.mark_visual_dirty(id);
        }
        s.widgets.note_layout_size(id);
    }
    if any_moved {
        s.widgets.bump_hit_epoch_only();
    }
}

pub(crate) fn screen_rect(s: &SimState, f: &Frame) -> UiRect {
    layout::apply_scroll_offsets(&s.widgets, f.id, f.layout_rect.unwrap_or_default())
}

pub(crate) fn clip_rect(s: &SimState, f: &Frame) -> Option<UiRect> {
    let mut clip = UiRect::new(0., 0., s.viewport.width, s.viewport.height);
    let mut child = f;
    while let Some(parent) = child.parent_id.and_then(|id| s.widgets.get(id)) {
        if parent.clips_children || parent.scroll_child_id == Some(child.id) {
            clip = clip.intersect(&screen_rect(s, parent))?;
        }
        child = parent;
    }
    Some(clip)
}
pub(crate) fn scissor(r: UiRect) -> [i32; 4] {
    [
        r.x.floor() as i32,
        r.y.floor() as i32,
        (r.x + r.width).ceil() as i32,
        (r.y + r.height).ceil() as i32,
    ]
}
fn hit_region_from_rect(f: &Frame, mut rect: UiRect, clip: UiRect) -> Option<HitRegion> {
    if !f.has_hit_grid_input() || f.forbidden || f.is_fully_locked_down() {
        return None;
    }
    let (l, r, t, b) = f.hit_rect_insets;
    let k = f.effective_scale;
    rect = UiRect::new(
        rect.x + l * k,
        rect.y + t * k,
        rect.width - (l + r) * k,
        rect.height - (t + b) * k,
    );
    rect.intersect(&clip)?;
    Some(HitRegion {
        frame_id: f.id,
        name: f.name.clone(),
        widget_type: f.widget_type.as_str().into(),
        rect,
        scissor_rect: scissor(clip),
        strata: f.frame_strata as u8,
        frame_level: f.frame_level,
        creation_seq: f.region_order,
        mouse_enabled: f.mouse_enabled,
        mouse_wheel_enabled: f.mouse_wheel_enabled,
        alpha: f.effective_alpha,
    })
}

#[inline]
fn push_children_top_down(
    s: &SimState,
    parent: &Frame,
    parent_rect: UiRect,
    scroll_dx: f32,
    scroll_dy: f32,
    clip: UiRect,
    stack: &mut Vec<(u64, f32, f32, UiRect)>,
) {
    if parent.children.is_empty() {
        return;
    }
    let clipped = if parent.clips_children {
        match clip.intersect(&parent_rect) {
            Some(c) => Some(c),
            None => return,
        }
    } else {
        None
    };
    let is_scroll = parent.widget_type == WidgetType::ScrollFrame;
    for &child_id in &parent.children {
        let is_scroll_child = parent.scroll_child_id == Some(child_id);
        let child_clip = if let Some(c) = clipped {
            c
        } else if is_scroll_child {
            match clip.intersect(&parent_rect) {
                Some(c) => c,
                None => continue,
            }
        } else {
            clip
        };
        let (cdx, cdy) = if is_scroll && is_scroll_child {
            let scale = s.widgets.get(child_id).map_or(1.0, |c| c.effective_scale);
            (
                scroll_dx + parent.scroll_horizontal as f32 * scale,
                scroll_dy + parent.scroll_vertical as f32 * scale,
            )
        } else {
            (scroll_dx, scroll_dy)
        };
        stack.push((child_id, cdx, cdy, child_clip));
    }
}

pub(crate) fn hit_regions(s: &SimState) -> Vec<HitRegion> {
    let mut regions = Vec::new();
    let root_clip = UiRect::new(0., 0., s.viewport.width, s.viewport.height);
    let mut stack: Vec<(u64, f32, f32, UiRect)> = s
        .widgets
        .root_ids()
        .map(|id| (id, 0.0, 0.0, root_clip))
        .collect();
    while let Some((id, scroll_dx, scroll_dy, clip)) = stack.pop() {
        let Some(f) = s.widgets.get(id) else {
            continue;
        };
        if !f.is_displayed() {
            continue;
        }
        let mut rect = f.layout_rect.unwrap_or_default();
        rect.x -= scroll_dx;
        rect.y -= scroll_dy;
        if let Some(region) = hit_region_from_rect(f, rect, clip) {
            regions.push(region);
        }
        push_children_top_down(s, f, rect, scroll_dx, scroll_dy, clip, &mut stack);
    }
    regions.sort_by_key(|r| {
        let f = s.widgets.get(r.frame_id).unwrap();
        (
            r.strata,
            s.raised_frame_level(f.id),
            r.frame_level,
            f.raise_order,
            r.creation_seq,
        )
    });
    regions
}

pub(crate) fn enabled(f: &Frame) -> bool {
    !matches!(
        f.attributes.get("__enabled"),
        Some(AttributeValue::Boolean(false))
    )
}

fn slot_visible(s: &SimState, f: &Frame, parent: &Frame) -> Option<bool> {
    if !matches!(
        parent.widget_type,
        WidgetType::Button | WidgetType::CheckButton
    ) {
        return None;
    }
    let down = s.is_pressed(parent.id) || parent.button_state == 1;
    let enabled = enabled(parent);
    for (name, visible) in [
        (
            "NormalTexture",
            enabled && (!down || !parent.children_keys.contains_key("PushedTexture")),
        ),
        ("PushedTexture", enabled && down),
        ("DisabledTexture", !enabled),
        (
            "HighlightTexture",
            enabled && (parent.highlight_locked || s.is_hovered(parent.id)),
        ),
    ] {
        if parent.children_keys.get(name) == Some(&f.id) {
            return Some(visible);
        }
    }
    None
}

pub(super) fn rgba(c: Color, alpha: f32) -> [f32; 4] {
    [c.r, c.g, c.b, c.a * alpha]
}

fn colored_vertex(position: [f32; 2], color: [f32; 4]) -> UiVertex {
    UiVertex {
        position,
        color,
        tex_slot: -1,
        mask0_slot: -1,
        mask1_slot: -1,
        mask2_slot: -1,
        flags: UiBlendMode::Blend as u32,
        cell_bounds: [0., 0., 1., 1.],
        ..UiVertex::default()
    }
}

fn rect_vertices(rect: UiRect, colors: [[f32; 4]; 4]) -> [UiVertex; 4] {
    let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    std::array::from_fn(|i| {
        let [u, v] = corners[i];
        UiVertex {
            local_uv: [u, v],
            tex_coords: [u, v],
            ..colored_vertex(
                [rect.x + rect.width * u, rect.y + rect.height * v],
                colors[i],
            )
        }
    })
}

fn ring(rect: UiRect, thickness: f32, segments: usize, mut draw: impl FnMut([[f32; 2]; 4])) {
    let rx = rect.width * 0.5;
    let ry = rect.height * 0.5;
    let point = |i: usize, inset: f32| {
        let angle = (i % segments) as f32 * std::f32::consts::TAU / segments as f32;
        let (sin, cos) = angle.sin_cos();
        [
            rect.x + rx + (rx - inset).max(0.) * cos,
            rect.y + ry + (ry - inset).max(0.) * sin,
        ]
    };
    for i in 0..segments {
        draw([
            point(i, 0.),
            point(i + 1, 0.),
            point(i + 1, thickness),
            point(i, thickness),
        ]);
    }
}

/// Emit a frozen scene. Slots returned by the caller belong to its texture resolver.
pub fn emit_scene(s: &mut SimState, mut lookup: &mut dyn FnMut(&str) -> Option<u32>) -> FrameScene {
    emit_scene_with_lookup(s, &mut lookup)
}
pub fn emit_scene_with_lookup(s: &mut SimState, lookup: &mut dyn SceneTextureLookup) -> FrameScene {
    emit_scene_inner(s, lookup, true)
}
pub fn emit_scene_visual_with_lookup(
    s: &mut SimState,
    lookup: &mut dyn SceneTextureLookup,
) -> FrameScene {
    emit_scene_inner(s, lookup, false)
}
fn read_post_process(s: &SimState) -> PostProcessConfig {
    let read_f32 = |name: &str, default: f32| -> f32 {
        s.cvars
            .get(&s.world, s.data_provider.as_ref(), name)
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    let contrast_raw = read_f32("contrast", 50.0);
    let brightness_raw = read_f32("brightness", 50.0);
    let gamma_raw = read_f32("gamma", 1.0);
    let cb_mode = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), "colorblindSimulator")
        .and_then(|v| v.trim().parse::<u8>().ok())
        .unwrap_or(0)
        .min(3);
    let cb_strength = read_f32("colorblindWeaknessFactor", 0.5).clamp(0.0, 1.0);
    PostProcessConfig {
        contrast: (contrast_raw / 50.0).clamp(0.0, 2.0),
        brightness: ((brightness_raw - 50.0) / 100.0).clamp(-0.5, 0.5),
        gamma: 1.0 / gamma_raw.clamp(0.3, 2.8),
        colorblind_mode: cb_mode,
        colorblind_strength: cb_strength,
    }
}

fn emit_scene_inner(
    s: &mut SimState,
    lookup: &mut dyn SceneTextureLookup,
    include_hit_regions: bool,
) -> FrameScene {
    resolve_layout(s);
    let mut scene = FrameScene::empty(0, 0, s.viewport.width as u32, s.viewport.height as u32, 1.);
    scene.post_process = read_post_process(s);
    let root_clip = UiRect::new(0., 0., s.viewport.width, s.viewport.height);
    let mut order = Vec::with_capacity(512);
    let mut stack: Vec<(u64, f32, f32, UiRect)> = s
        .widgets
        .root_ids()
        .map(|id| (id, 0.0, 0.0, root_clip))
        .collect();
    while let Some((id, scroll_dx, scroll_dy, clip)) = stack.pop() {
        let Some(f) = s.widgets.get(id) else {
            continue;
        };
        let region = matches!(
            f.widget_type,
            WidgetType::Texture | WidgetType::Line | WidgetType::FontString
        );
        let mut rect = f.layout_rect.unwrap_or_default();
        rect.x -= scroll_dx;
        rect.y -= scroll_dy;
        if !region {
            if !f.is_displayed() {
                continue;
            }
            if include_hit_regions && let Some(hr) = hit_region_from_rect(f, rect, clip) {
                scene.hit_regions.push(hr);
            }
            push_children_top_down(s, f, rect, scroll_dx, scroll_dy, clip, &mut stack);
            if f.is_mask || f.effective_alpha <= 0. {
                continue;
            }
            if f.widget_type == WidgetType::ColorSelect {
                let parts_clip = if f.clips_children {
                    rect.intersect(&clip)
                } else {
                    Some(clip)
                };
                if let Some(parts_clip) = parts_clip {
                    let raised_level = s.raised_frame_level(id);
                    for (part, child, bounds) in
                        color_select::parts(s, f, rect, scroll_dx, scroll_dy)
                    {
                        let layer = child.map_or(part.layer(), |c| c.draw_layer);
                        if child.is_some_and(|c| {
                            !c.is_displayed() || c.effective_alpha <= 0. || c.is_mask
                        }) || !f.is_draw_layer_enabled(layer)
                            || (layer == DrawLayer::Highlight
                                && !s.is_hovered(id)
                                && !f.highlight_locked)
                            || bounds.intersect(&parts_clip).is_none()
                        {
                            continue;
                        }
                        let key = (
                            f.frame_strata,
                            raised_level,
                            f.frame_level,
                            f.raise_order,
                            f.region_order,
                            true,
                            layer,
                            child.map_or(0, |c| c.draw_sub_layer),
                            child.map_or(f.region_order, |c| c.region_order),
                        );
                        order.push((
                            key,
                            child.map_or(id, |c| c.id),
                            id,
                            bounds,
                            parts_clip,
                            Some(part),
                        ));
                    }
                }
            }
            let emits_self = f.backdrop.enabled
                || matches!(
                    f.widget_type,
                    WidgetType::Cooldown
                        | WidgetType::Minimap
                        | WidgetType::StatusBar
                        | WidgetType::Model
                        | WidgetType::PlayerModel
                        | WidgetType::ModelScene
                        | WidgetType::EditBox
                        | WidgetType::MessageFrame
                        | WidgetType::GameTooltip
                        | WidgetType::SimpleHTML
                );
            if !emits_self || rect.intersect(&clip).is_none() {
                continue;
            }
            let key = (
                f.frame_strata,
                s.raised_frame_level(f.id),
                f.frame_level,
                f.raise_order,
                f.region_order,
                false,
                f.draw_layer,
                f.draw_sub_layer,
                f.region_order,
            );
            order.push((key, id, id, rect, clip, None));
        } else {
            let owner = f.parent_id.and_then(|p| s.widgets.get(p)).unwrap_or(f);
            let slot = slot_visible(s, f, owner);
            let displayed = f.is_displayed();
            if displayed {
                if include_hit_regions && let Some(hr) = hit_region_from_rect(f, rect, clip) {
                    scene.hit_regions.push(hr);
                }
                push_children_top_down(s, f, rect, scroll_dx, scroll_dy, clip, &mut stack);
            }
            if f.is_mask
                || (owner.widget_type == WidgetType::ColorSelect
                    && color_select::is_attachment(owner, id))
                || f.effective_alpha <= 0.
                || !slot.unwrap_or(displayed)
                || !owner.is_draw_layer_enabled(f.draw_layer)
                || (f.draw_layer == DrawLayer::Highlight
                    && slot.is_none()
                    && !s.is_hovered(owner.id)
                    && !owner.highlight_locked)
            {
                continue;
            }
            if f.anchors.is_empty()
                && owner.id != id
                && slot.is_some()
                && (rect.width <= 0. || rect.height <= 0.)
            {
                let mut orect = owner.layout_rect.unwrap_or_default();
                orect.x -= scroll_dx;
                orect.y -= scroll_dy;
                rect = orect;
            }
            if f.widget_type == WidgetType::FontString
                && (owner.button_state == 1 || s.is_pressed(owner.id))
            {
                rect.x += owner.pushed_text_offset.0 * owner.effective_scale;
                rect.y -= owner.pushed_text_offset.1 * owner.effective_scale;
            }
            if f.vertex_offsets.is_none() && rect.intersect(&clip).is_none() {
                continue;
            }
            let key = (
                owner.frame_strata,
                s.raised_frame_level(owner.id),
                owner.frame_level,
                owner.raise_order,
                owner.region_order,
                true,
                f.draw_layer,
                f.draw_sub_layer,
                f.region_order,
            );
            order.push((key, id, owner.id, rect, clip, None));
        }
    }
    if include_hit_regions {
        scene.hit_regions.sort_by_key(|r| {
            let f = s.widgets.get(r.frame_id).unwrap();
            (
                r.strata,
                s.raised_frame_level(f.id),
                r.frame_level,
                f.raise_order,
                r.creation_seq,
            )
        });
    }
    order.sort_unstable_by_key(|(key, _, _, _, _, part)| (*key, *part));
    for ((strata, ..), id, owner, rect, clip, part) in order {
        let f = s.widgets.get(id).unwrap();
        let owner = s.widgets.get(owner).unwrap();
        let clip = scissor(clip);
        let list = &mut scene.strata_batches[strata.as_index()];
        if let Some(part) = part {
            if id != owner.id && texture::has_content(f) {
                texture::emit(s, f, owner, rect, clip, list, lookup);
            } else {
                color_select::emit(
                    part,
                    owner.color_select_hsv,
                    f.effective_alpha,
                    rect,
                    clip,
                    list,
                );
            }
            continue;
        }
        if f.backdrop.enabled || f.widget_type == WidgetType::GameTooltip {
            texture::backdrop(f, rect, clip, list, lookup);
        }
        match f.widget_type {
            WidgetType::Texture | WidgetType::Line | WidgetType::StatusBar => {
                texture::emit(s, f, owner, rect, clip, list, lookup)
            }
            WidgetType::Cooldown => {
                texture::emit(s, f, owner, rect, clip, list, lookup);
                let now = s.clock.seconds();
                if (0.0..f.cooldown_duration).contains(&f.cooldown_elapsed_since_start(now)) {
                    texture::cooldown_edge(f, rect, clip, list, lookup);
                }
                text::cooldown_countdown(s, f, rect, clip, list);
                texture::cooldown_bling(f, now, rect, clip, list, lookup);
            }
            WidgetType::Minimap => minimap::emit(f, rect, clip, list, lookup),
            WidgetType::Model | WidgetType::PlayerModel | WidgetType::ModelScene => {
                scene.unsupported_3d.push(Unsupported3dRegion {
                    frame_id: id,
                    name: f.name.clone(),
                    widget_type: f
                        .object_type_name
                        .clone()
                        .unwrap_or_else(|| f.widget_type.as_str().into()),
                    rect,
                })
            }
            WidgetType::FontString
            | WidgetType::EditBox
            | WidgetType::MessageFrame
            | WidgetType::GameTooltip
            | WidgetType::SimpleHTML => {
                if let Some(overlay) = text::emit(s, f, rect, clip, list, lookup) {
                    scene.focused_editbox = Some(overlay);
                }
            }
            _ => {}
        }
    }
    scene
}
impl WowLuaEnv {
    /// Produce the dense, one-based path table consumed by a deferred host uploader.
    pub fn emit_scene_interned(&self) -> FrameScene {
        let mut paths = Vec::new();
        let mut slots = std::collections::HashMap::new();
        let mut scene = self.emit_scene(&mut |path| {
            Some(*slots.entry(path.to_owned()).or_insert_with(|| {
                paths.push(path.to_owned());
                paths.len() as u32
            }))
        });
        scene.texture_table = paths;
        scene
    }
    pub fn emit_scene_with_lookup(&self, lookup: &mut dyn SceneTextureLookup) -> FrameScene {
        emit_scene_with_lookup(&mut self.state.borrow_mut(), lookup)
    }
    pub fn emit_scene_visual_with_lookup(&self, lookup: &mut dyn SceneTextureLookup) -> FrameScene {
        emit_scene_visual_with_lookup(&mut self.state.borrow_mut(), lookup)
    }
    pub fn emit_scene(&self, lookup: &mut dyn FnMut(&str) -> Option<u32>) -> FrameScene {
        emit_scene(&mut self.state.borrow_mut(), lookup)
    }
}
