// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (iced_app/frame_collect, strata_emit and button_vis, GPL-3.0-only).
mod color_select;
mod minimap;
pub(crate) mod text;
mod texture;

use crate::{
    fx_hash::FxHashMap,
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

fn file_data_slot(lookup: &mut Lookup<'_>, id: i64) -> Option<u32> {
    use std::io::{Cursor, Write};
    // Prefix plus a signed 64-bit decimal ID fits in 31 ASCII bytes.
    let mut path = Cursor::new([0; 31]);
    write!(path, "filedataid:{id}").ok()?;
    lookup.resolve(std::str::from_utf8(&path.get_ref()[..path.position() as usize]).ok()?)
}

type DrawKey = (
    crate::widget::FrameStrata,
    u64,
    i32,
    i32,
    u64,
    bool,
    DrawLayer,
    i32,
    u64,
);
type DrawItem = (
    DrawKey,
    u64,
    u64,
    UiRect,
    UiRect,
    Option<color_select::Part>,
);

#[derive(Default)]
pub(crate) struct SceneScratch {
    slots: FxHashMap<String, u32>,
    order: Vec<DrawItem>,
    stack: Vec<(u64, UiRect)>,
}

fn visit_visible(s: &SimState, stack: &mut Vec<u64>, mut visit: impl FnMut(u64)) {
    stack.clear();
    stack.extend(s.widgets.root_ids());
    stack.reverse();
    while let Some(id) = stack.pop() {
        if let Some(f) = s.widgets.get(id)
            && f.is_displayed()
        {
            visit(id);
            stack.extend(f.children.iter().rev().copied());
        }
    }
}

pub(crate) fn resolve_layout(s: &mut SimState) {
    if !s.widgets.has_pending_layout_work() {
        return;
    }
    let mut pass = s.widgets.layout_pass.take();
    let ids = &mut pass.ids;
    let full_layout = s.widgets.take_all_layout_cleared();
    let full_redraw = full_layout && s.widgets.full_redraw_pending_without_source();
    if full_layout {
        ids.clear();
        visit_visible(s, &mut pass.visible_stack, |id| ids.push(id));
        ids.sort_unstable();
        ids.dedup();
    } else {
        s.widgets.collect_dirty_layout_ids(ids, &mut pass.visited);
        let bulk = ids.len() > 256;
        if bulk {
            pass.visited.clear();
            visit_visible(s, &mut pass.visible_stack, |id| {
                pass.visited.insert(id);
            });
        }
        ids.retain(|&id| {
            let visible = if bulk {
                pass.visited.contains(&id)
            } else {
                s.widgets.is_ancestor_visible(id)
            };
            if !visible && let Some(frame) = s.widgets.get_mut_layout(id) {
                frame.layout_rect = None;
                frame.rect_valid = false;
            }
            visible
        });
    }
    s.widgets.clear_layout_work();

    // Measure all pending visible strings before resolving anchors which can reference a later sibling.
    for &id in ids.iter() {
        if let Some(f) = s.widgets.get_mut_layout(id)
            && f.widget_type == WidgetType::FontString
        {
            layout::measure_font_string(f, s.text_measurer.as_ref());
        }
    }
    pass.cache.reset(s.widgets.slot_capacity());
    let mut any_moved = false;
    let mut resized_pinned_texts = Vec::new();
    for &id in ids.iter() {
        let layout = layout::compute_frame_rect_cached(
            &s.widgets,
            id,
            s.viewport.width,
            s.viewport.height,
            &mut pass.cache,
        );
        let moved = if let Some(f) = s.widgets.get_mut_layout(id) {
            if f.widget_type == WidgetType::FontString
                && f.has_pinned_horizontal_span()
                && !f.has_pinned_vertical_span()
                && f.explicit_height().is_none()
                && layout.rect.width > 0.
            {
                let pinned_w = layout.rect.width / f.effective_scale.max(f32::EPSILON);
                let measured = layout::font_string_metrics(
                    f,
                    f.text.as_deref().unwrap_or_default(),
                    Some(pinned_w),
                    s.text_measurer.as_ref(),
                );
                if (f.height - measured.height).abs() > 0.01 {
                    f.height = measured.height;
                    f.height_is_text_auto = true;
                    resized_pinned_texts.push(id);
                }
            }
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
            if !full_redraw {
                s.widgets.mark_visual_dirty(id);
            }
        }
        s.widgets.note_layout_size(id);
    }
    if !resized_pinned_texts.is_empty() {
        // Pull in transitive anchor dependents of resized pinned FontStrings so siblings
        // anchored to their bottom/center settle in the same layout pass.
        for &tid in &resized_pinned_texts {
            s.widgets.mark_rect_dirty(tid);
        }
        let mut settle_ids = Vec::new();
        s.widgets
            .collect_dirty_layout_ids(&mut settle_ids, &mut pass.visited);
        s.widgets.clear_layout_work();
        settle_ids.extend_from_slice(ids);
        settle_ids.sort_unstable();
        settle_ids.dedup();
        pass.cache.reset(s.widgets.slot_capacity());
        for &id in &settle_ids {
            if !s.widgets.is_ancestor_visible(id) {
                continue;
            }
            let layout = layout::compute_frame_rect_cached(
                &s.widgets,
                id,
                s.viewport.width,
                s.viewport.height,
                &mut pass.cache,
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
                if !full_redraw {
                    s.widgets.mark_visual_dirty(id);
                }
            }
            s.widgets.note_layout_size(id);
        }
    }
    *s.widgets.layout_pass.get_mut() = pass;
    if any_moved {
        if full_redraw {
            s.widgets.bump_visual_epoch();
        }
        s.widgets.bump_hit_epoch_only();
    }
}

pub(crate) fn screen_rect(s: &SimState, f: &Frame) -> UiRect {
    layout::apply_scroll_offsets(&s.widgets, f.id, f.layout_rect.unwrap_or_default())
}

/// Stage 3 post-layout clip state for `id`, computed from resolved ancestor
/// `screen_rect`s and viewport bounds on the same layout revision.
pub(crate) fn clip_state(s: &SimState, id: u64) -> crate::widget::ClipState {
    let Some(mut child) = s.widgets.get(id) else {
        return crate::widget::ClipState::FullyClipped;
    };
    let mut clip = UiRect::new(0., 0., s.viewport.width, s.viewport.height);
    while let Some(parent) = child.parent_id.and_then(|pid| s.widgets.get(pid)) {
        if parent.clips_children || parent.scroll_child_id == Some(child.id) {
            let Some(next) = clip.intersect(&screen_rect(s, parent)) else {
                return crate::widget::ClipState::FullyClipped;
            };
            clip = next;
        }
        child = parent;
    }
    crate::widget::ClipState::Visible(clip)
}

pub(crate) fn clip_rect(s: &SimState, f: &Frame) -> Option<UiRect> {
    clip_state(s, f.id).visible_rect()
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
    parent: &Frame,
    parent_rect: UiRect,
    clip: UiRect,
    stack: &mut Vec<(u64, UiRect)>,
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
    for &child_id in parent.children.iter().rev() {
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
        stack.push((child_id, child_clip));
    }
}

pub(crate) fn hit_regions(s: &SimState) -> Vec<HitRegion> {
    let mut regions = Vec::new();
    let root_clip = UiRect::new(0., 0., s.viewport.width, s.viewport.height);
    let mut stack: Vec<(u64, UiRect)> = s.widgets.root_ids().map(|id| (id, root_clip)).collect();
    while let Some((id, clip)) = stack.pop() {
        let Some(f) = s.widgets.get(id) else {
            continue;
        };
        let props = s.widgets.pre_layout_properties(id);
        if !props.displayed {
            continue;
        }
        let mut rect = f.layout_rect.unwrap_or_default();
        rect.x -= props.scroll_offset.0;
        rect.y -= props.scroll_offset.1;
        if let Some(region) = hit_region_from_rect(f, rect, clip) {
            regions.push(region);
        }
        push_children_top_down(f, rect, clip, &mut stack);
    }
    sort_hit_regions(s, &mut regions);
    regions
}

fn sort_hit_regions(s: &SimState, regions: &mut [HitRegion]) {
    regions.sort_by_cached_key(|r| {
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
    let slots = &parent.children_keys;
    let down = || parent.button_state == 1 || s.is_pressed(parent.id);
    if slots.get("NormalTexture") == Some(&f.id) {
        Some(enabled(parent) && (!down() || !slots.contains_key("PushedTexture")))
    } else if slots.get("PushedTexture") == Some(&f.id) {
        Some(enabled(parent) && down())
    } else if slots.get("DisabledTexture") == Some(&f.id) {
        Some(!enabled(parent))
    } else if slots.get("HighlightTexture") == Some(&f.id) {
        Some(enabled(parent) && (parent.highlight_locked || s.is_hovered(parent.id)))
    } else {
        None
    }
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
    let mut scratch = std::mem::take(&mut s.scene_scratch);
    let SceneScratch { order, stack, .. } = &mut scratch;
    stack.extend(s.widgets.root_ids().map(|id| (id, root_clip)));
    let mut quad_counts = [0; 10];
    let mut text_counts = [0; 10];
    while let Some((id, clip)) = stack.pop() {
        let Some(f) = s.widgets.get(id) else {
            continue;
        };
        let props = s.widgets.pre_layout_properties(id);
        let (scroll_dx, scroll_dy) = props.scroll_offset;
        let region = matches!(
            f.widget_type,
            WidgetType::Texture | WidgetType::Line | WidgetType::FontString
        );
        let mut rect = f.layout_rect.unwrap_or_default();
        rect.x -= scroll_dx;
        rect.y -= scroll_dy;
        if !region {
            if !props.displayed {
                continue;
            }
            if include_hit_regions && let Some(hr) = hit_region_from_rect(f, rect, clip) {
                scene.hit_regions.push(hr);
            }
            push_children_top_down(f, rect, clip, stack);
            if f.is_mask || props.effective_alpha <= 0. {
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
                push_children_top_down(f, rect, clip, stack);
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
            let strata = owner.frame_strata.as_index();
            if f.widget_type == WidgetType::FontString {
                text_counts[strata] += 1;
            } else {
                quad_counts[strata] += 1;
            }
            order.push((key, id, owner.id, rect, clip, None));
        }
    }
    if include_hit_regions {
        sort_hit_regions(s, &mut scene.hit_regions);
    }
    order.sort_unstable_by_key(|(key, _, _, _, _, part)| (*key, *part));
    for (index, batch) in scene.strata_batches.iter_mut().enumerate() {
        let quads = quad_counts[index];
        batch.vertices.reserve_exact(quads * 4);
        batch.indices.reserve_exact(quads * 6);
        batch.runs.reserve_exact(quads);
        batch.text_runs.reserve_exact(text_counts[index]);
    }
    for ((strata, ..), id, owner, rect, clip, part) in order.drain(..) {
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
    s.scene_scratch = scratch;
    scene
}
impl WowLuaEnv {
    /// Produce the dense, one-based path table consumed by a deferred host uploader.
    pub fn emit_scene_interned(&self) -> FrameScene {
        let mut state = self.state.borrow_mut();
        let mut slots = std::mem::take(&mut state.scene_scratch.slots);
        let mut scene = emit_scene(&mut state, &mut |path| {
            if let Some(&slot) = slots.get(path) {
                return Some(slot);
            }
            let slot = slots.len() as u32 + 1;
            slots.insert(path.to_owned(), slot);
            Some(slot)
        });
        scene.texture_table.resize_with(slots.len(), String::new);
        for (path, slot) in slots.drain() {
            scene.texture_table[slot as usize - 1] = path;
        }
        state.scene_scratch.slots = slots;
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
