// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0
// (iced_app/frame_collect, strata_emit and button_vis, GPL-3.0-only).
mod text;
mod texture;

use crate::{
    layout_v2,
    widget::{AttributeValue, Color, DrawLayer, Frame, WidgetType},
    *,
};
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

pub(crate) fn resolve_layout(s: &mut SimState) {
    if !s.widgets.has_pending_layout_work() {
        return;
    }
    let dirty: Vec<_> = s
        .widgets
        .iter_ids()
        .filter(|&id| {
            s.widgets.is_rect_dirty(id)
                || s.widgets.get(id).is_some_and(|f| f.layout_rect.is_none())
        })
        .collect();
    // Measure all pending strings before resolving anchors which can reference a later sibling.
    for &id in &dirty {
        if let Some(f) = s.widgets.get_mut(id)
            && f.widget_type == WidgetType::FontString
        {
            layout_v2::measure_font_string(f, s.text_measurer.as_ref());
        }
    }
    let mut cache = layout_v2::LayoutCache::default();
    for id in dirty {
        let layout = layout_v2::compute_frame_rect_cached(
            &s.widgets,
            id,
            s.viewport.width,
            s.viewport.height,
            &mut cache,
        );
        let f = s.widgets.get_mut(id).unwrap();
        f.layout_rect = Some(layout.rect);
        f.rect_valid = layout.rect_valid;
        s.widgets.mark_layout_resolved(id);
        s.widgets.note_layout_size(id);
        s.widgets.clear_rect_dirty(id);
    }
}

pub(crate) fn screen_rect(s: &SimState, f: &Frame) -> UiRect {
    layout_v2::apply_scroll_offsets(&s.widgets, f.id, f.layout_rect.unwrap_or_default())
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
pub(crate) fn hit_region(s: &SimState, f: &Frame) -> Option<HitRegion> {
    if !f.has_hit_grid_input()
        || f.forbidden
        || f.is_fully_locked_down()
        || !s.widgets.is_ancestor_visible(f.id)
    {
        return None;
    }
    let (l, r, t, b) = f.hit_rect_insets;
    let k = f.effective_scale;
    let mut rect = screen_rect(s, f);
    rect = UiRect::new(
        rect.x + l * k,
        rect.y + t * k,
        rect.width - (l + r) * k,
        rect.height - (t + b) * k,
    );
    let clip = clip_rect(s, f)?;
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
    })
}

pub(crate) fn hit_regions(s: &SimState) -> Vec<HitRegion> {
    let mut regions = s
        .widgets
        .iter_ids()
        .filter_map(|id| hit_region(s, s.widgets.get(id)?))
        .collect::<Vec<_>>();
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

/// Emit a frozen scene. Slots returned by the caller belong to its texture resolver.
pub fn emit_scene(s: &mut SimState, mut lookup: &mut dyn FnMut(&str) -> Option<u32>) -> FrameScene {
    emit_scene_with_lookup(s, &mut lookup)
}
pub fn emit_scene_with_lookup(s: &mut SimState, lookup: &mut dyn SceneTextureLookup) -> FrameScene {
    resolve_layout(s);
    let mut scene = FrameScene::empty(0, 0, s.viewport.width as u32, s.viewport.height as u32, 1.);
    scene.hit_regions = hit_regions(s);
    let mut order = Vec::new();
    for id in s.widgets.iter_ids() {
        let f = s.widgets.get(id).unwrap();
        let region = matches!(
            f.widget_type,
            WidgetType::Texture | WidgetType::Line | WidgetType::FontString
        );
        let owner = if region {
            f.parent_id.and_then(|p| s.widgets.get(p)).unwrap_or(f)
        } else {
            f
        };
        let slot = region.then(|| slot_visible(s, f, owner)).flatten();
        if f.is_mask
            || f.effective_alpha <= 0.
            || !slot.unwrap_or(f.is_displayed())
            || !s.widgets.is_ancestor_visible(owner.id)
            || (region
                && (!owner.is_draw_layer_enabled(f.draw_layer)
                    || (f.draw_layer == DrawLayer::Highlight
                        && slot.is_none()
                        && !s.is_hovered(owner.id)
                        && !owner.highlight_locked)))
        {
            continue;
        }
        let key = (
            owner.frame_strata,
            s.raised_frame_level(owner.id),
            owner.frame_level,
            owner.raise_order,
            owner.region_order,
            region,
            f.draw_layer,
            f.draw_sub_layer,
            f.region_order,
        );
        order.push((key, id, owner.id));
    }
    order.sort_unstable();
    for ((strata, ..), id, owner) in order {
        let f = s.widgets.get(id).unwrap();
        let owner = s.widgets.get(owner).unwrap();
        let mut rect = screen_rect(s, f);
        if f.anchors.is_empty()
            && owner.id != id
            && slot_visible(s, f, owner).is_some()
            && (rect.width <= 0. || rect.height <= 0.)
        {
            rect = screen_rect(s, owner);
        }
        if f.widget_type == WidgetType::FontString
            && (owner.button_state == 1 || s.is_pressed(owner.id))
        {
            rect.x += owner.pushed_text_offset.0 * owner.effective_scale;
            rect.y -= owner.pushed_text_offset.1 * owner.effective_scale;
        }
        let Some(clip) = clip_rect(s, f) else {
            continue;
        };
        if rect.intersect(&clip).is_none() {
            continue;
        }
        let clip = scissor(clip);
        let list = &mut scene.strata_batches[strata.as_index()];
        if f.backdrop.enabled || f.widget_type == WidgetType::GameTooltip {
            texture::backdrop(f, rect, clip, list, lookup);
        }
        match f.widget_type {
            WidgetType::Texture
            | WidgetType::Line
            | WidgetType::Cooldown
            | WidgetType::StatusBar => texture::emit(s, f, owner, rect, clip, list, lookup),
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
        if f.widget_type == WidgetType::Cooldown {
            texture::cooldown_edge(f, rect, clip, list, lookup);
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
    pub fn emit_scene(&self, lookup: &mut dyn FnMut(&str) -> Option<u32>) -> FrameScene {
        emit_scene(&mut self.state.borrow_mut(), lookup)
    }
}
