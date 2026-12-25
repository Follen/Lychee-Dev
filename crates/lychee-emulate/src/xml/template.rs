// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/template.rs, GPL-3.0-only).
//! Template registry for virtual frames.

use super::{
    AnimationGroupXml, AnimationXml, FontStringXml, FrameChildElement, FrameXml, TextureXml,
};
use crate::SourceFamily;
use lychee_lua_vm::Val;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Stores a template (virtual frame) with its widget type.
#[derive(Debug, Clone)]
pub struct TemplateEntry {
    pub name: String,
    pub widget_type: String,
    pub frame: FrameXml,
    pub local_source: Option<Val>,
    /// Taint of the XML declaration, independent of the frame constructor's caller.
    pub declaration_taint: Option<String>,
}

/// Template info for C_XMLUtil.GetTemplateInfo.
#[derive(Debug, Clone)]
pub struct TemplateKeyValueInfo {
    pub key: String,
    pub value: String,
    pub value_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TemplateInfo {
    pub frame_type: String,
    pub template_name: String,
    pub width: f32,
    pub height: f32,
    pub key_values: Vec<TemplateKeyValueInfo>,
}

/// XML declarations and derived caches owned by one session generation.
#[derive(Debug)]
pub struct XmlTemplateStore {
    family: SourceFamily,
    entries: HashMap<String, Arc<TemplateEntry>>,
    canonical_names: HashMap<String, String>,
    chain_cache: HashMap<String, Arc<Vec<Arc<TemplateEntry>>>>,
    lifecycle_cache: HashMap<String, (bool, bool)>,
    textures: HashMap<String, TextureXml>,
    texture_names: HashMap<String, String>,
    font_strings: HashMap<String, FontStringXml>,
    font_string_names: HashMap<String, String>,
    animation_groups: HashMap<String, AnimationGroupXml>,
    anim_group_names: HashMap<String, String>,
    pub(super) animations: HashMap<String, AnimationXml>,
}

impl Default for XmlTemplateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl XmlTemplateStore {
    pub fn new() -> Self {
        Self::for_family(SourceFamily::Mainline)
    }

    pub fn for_family(family: SourceFamily) -> Self {
        Self {
            family,
            entries: HashMap::new(),
            canonical_names: HashMap::new(),
            chain_cache: HashMap::new(),
            lifecycle_cache: HashMap::new(),
            textures: HashMap::new(),
            texture_names: HashMap::new(),
            font_strings: HashMap::new(),
            font_string_names: HashMap::new(),
            animation_groups: HashMap::new(),
            anim_group_names: HashMap::new(),
            animations: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        *self = Self::for_family(self.family);
    }

    pub fn register_frame_template(&mut self, name: &str, widget_type: &str, frame: FrameXml) {
        self.register_template_with_local_source(name, widget_type, frame, None, None);
    }

    pub fn register_template_with_local_source(
        &mut self,
        name: &str,
        widget_type: &str,
        frame: FrameXml,
        local_source: Option<Val>,
        declaration_taint: Option<String>,
    ) {
        let lower = name.to_ascii_lowercase();
        if self.family == SourceFamily::WrathTitan
            && let Some(previous) = self.canonical_names.get(&lower)
        {
            let replaces_bootstrap = self.entries[previous].local_source.is_none()
                && local_source.is_some()
                && declaration_taint.is_none();
            if !replaces_bootstrap
                && (self.entries[previous].declaration_taint.is_none()
                    || declaration_taint.is_some())
            {
                tracing::warn!("Duplicate virtual frame template: {name}");
                return;
            }
            self.entries.remove(previous);
        }
        self.entries.insert(
            name.to_owned(),
            Arc::new(TemplateEntry {
                name: name.to_owned(),
                widget_type: widget_type.to_owned(),
                frame,
                local_source,
                declaration_taint,
            }),
        );
        self.canonical_names.insert(lower, name.to_owned());
        self.chain_cache.clear();
        self.lifecycle_cache.clear();
    }

    pub fn get_template(&self, name: &str) -> Option<&TemplateEntry> {
        self.lookup(name).map(Arc::as_ref)
    }

    fn lookup(&self, name: &str) -> Option<&Arc<TemplateEntry>> {
        self.entries.get(name).or_else(|| {
            let canonical = self.canonical_names.get(&name.to_ascii_lowercase())?;
            self.entries.get(canonical)
        })
    }

    pub fn get_template_chain(&mut self, names: &str) -> Arc<Vec<Arc<TemplateEntry>>> {
        let names = names.trim();
        if let Some(chain) = self.chain_cache.get(names) {
            return Arc::clone(chain);
        }
        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        for name in names
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            self.collect_chain(name, &mut visited, &mut chain);
        }
        let chain = Arc::new(chain);
        self.chain_cache
            .insert(names.to_owned(), Arc::clone(&chain));
        chain
    }

    fn collect_chain(
        &self,
        name: &str,
        visited: &mut HashSet<String>,
        chain: &mut Vec<Arc<TemplateEntry>>,
    ) {
        let Some(entry) = self.lookup(name) else {
            return;
        };
        if !visited.insert(entry.name.clone()) {
            return;
        }
        if let Some(inherits) = &entry.frame.inherits {
            for parent in inherits
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                self.collect_chain(parent, visited, chain);
            }
        }
        chain.push(Arc::clone(entry));
    }

    pub fn get_template_lifecycle_flags(&mut self, names: &str) -> (bool, bool) {
        let key = names.trim();
        if let Some(flags) = self.lifecycle_cache.get(key) {
            return *flags;
        }
        let chain = self.get_template_chain(key);
        let mut on_load = false;
        let mut on_show = false;
        for entry in chain.iter() {
            let Some(scripts) = entry.frame.scripts() else {
                continue;
            };
            on_load |= !scripts.on_load.is_empty();
            on_show |= !scripts.on_show.is_empty();
            if on_load && on_show {
                break;
            }
        }

        let flags = (on_load, on_show);
        self.lifecycle_cache.insert(key.to_owned(), flags);
        flags
    }

    pub fn register_intrinsic_templates(&mut self) {
        for spec in intrinsic_frame_templates() {
            self.register_frame_template(spec.name, spec.widget_type, intrinsic_frame_xml(spec));
        }
        self.register_frame_template("ButtonFrameTemplate", "Frame", button_frame_template_xml());
        super::profile_templates::register_all(self, self.family);
    }

    pub fn register_texture_template(&mut self, name: &str, texture: TextureXml) {
        self.texture_names
            .insert(name.to_ascii_lowercase(), name.to_owned());
        self.textures.insert(name.to_owned(), texture);
    }

    pub fn get_texture_template(&self, name: &str) -> Option<&TextureXml> {
        self.textures.get(name).or_else(|| {
            let key = self.texture_names.get(&name.to_ascii_lowercase())?;
            self.textures.get(key)
        })
    }

    pub fn register_font_string_template(&mut self, name: &str, font_string: FontStringXml) {
        self.font_string_names
            .insert(name.to_ascii_lowercase(), name.to_owned());
        self.font_strings.insert(name.to_owned(), font_string);
    }

    pub fn get_font_string_template(&self, name: &str) -> Option<&FontStringXml> {
        self.font_strings.get(name).or_else(|| {
            let key = self.font_string_names.get(&name.to_ascii_lowercase())?;
            self.font_strings.get(key)
        })
    }

    pub fn register_anim_group_template(&mut self, name: &str, group: AnimationGroupXml) {
        self.anim_group_names
            .insert(name.to_ascii_lowercase(), name.to_owned());
        self.animation_groups.insert(name.to_owned(), group);
    }

    pub fn get_anim_group_template(&self, name: &str) -> Option<&AnimationGroupXml> {
        self.animation_groups.get(name).or_else(|| {
            let key = self.anim_group_names.get(&name.to_ascii_lowercase())?;
            self.animation_groups.get(key)
        })
    }

    pub fn collect_anim_group_mixins(&self, group: &AnimationGroupXml) -> Vec<String> {
        collect_inherited_mixins(group.inherits.as_deref(), group.mixin.as_deref(), |name| {
            self.get_anim_group_template(name)
                .and_then(|p| p.mixin.clone())
        })
    }

    pub fn collect_font_string_mixins(
        &self,
        inherits: Option<&str>,
        own_mixin: Option<&str>,
    ) -> Vec<String> {
        collect_inherited_mixins(inherits, own_mixin, |name| {
            self.get_font_string_template(name)
                .and_then(|p| p.mixin.clone())
        })
    }

    pub fn collect_texture_mixins(&self, texture: &TextureXml) -> Vec<String> {
        collect_inherited_mixins(
            texture.inherits.as_deref(),
            texture.mixin.as_deref(),
            |name| {
                self.get_texture_template(name)
                    .and_then(|p| p.mixin.clone())
            },
        )
    }

    pub fn collect_texture_key_values(&self, texture: &TextureXml) -> Vec<TemplateKeyValueInfo> {
        let mut values = Vec::new();
        collect_texture_key_values_from_inherits(
            &self.textures,
            texture.inherits.as_deref(),
            &mut HashSet::new(),
            &mut values,
        );
        append_texture_key_values(texture, &mut values);
        values
    }

    pub fn get_texture_template_size(&self, name: &str) -> Option<(f32, f32)> {
        let size = self.get_texture_template(name)?.size.as_ref()?;
        let (width, height) = (size.x?, size.y?);
        (width > 0.0 && height > 0.0).then_some((width, height))
    }

    pub fn resolve_texture_inheritance(&self, texture: &TextureXml) -> TextureXml {
        let Some(inherits) = &texture.inherits else {
            return texture.clone();
        };
        let templates: Vec<_> = inherits
            .split(',')
            .map(str::trim)
            .filter_map(|name| self.textures.get(name).cloned())
            .collect();
        merge_texture_template_chain(texture, &templates)
    }

    /// Get template info (type, width, height) by resolving inheritance chain.
    pub fn get_template_info(&mut self, name: &str) -> Option<TemplateInfo> {
        let chain = self.get_template_chain(name);
        if chain.is_empty() {
            return self.get_texture_template_info(name);
        }
        let frame_type = resolve_frame_type(&chain);
        let (width, height) = resolve_chain_size(&chain);
        let template_name = chain
            .last()
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| name.to_string());
        let key_values = collect_key_values(&chain);
        Some(TemplateInfo {
            frame_type,
            template_name,
            width,
            height,
            key_values,
        })
    }

    fn get_texture_template_info(&self, name: &str) -> Option<TemplateInfo> {
        let template = self.get_texture_template(name)?;
        let texture = self.resolve_texture_inheritance(template);
        let size = texture.size.as_ref();
        let key_values = texture
            .key_values
            .iter()
            .flat_map(|values| &values.values)
            .map(|value| TemplateKeyValueInfo {
                key: value.key.clone(),
                value: value.value.clone(),
                value_type: value.value_type.clone(),
            })
            .collect();
        Some(TemplateInfo {
            frame_type: "Texture".to_string(),
            template_name: name.to_string(),
            width: size.and_then(|size| size.x).unwrap_or(0.0),
            height: size.and_then(|size| size.y).unwrap_or(0.0),
            key_values,
        })
    }
}

/// Resolve the frame type from an inheritance chain.
///
/// The most derived entry's widget_type wins. The chain is base-to-derived;
/// e.g. `<Button inherits="FrameTemplate">` is a Button, not a Frame.
/// However, many templates inherit from Frame-based parents without explicitly
/// redefining their type. The last entry in the chain is the template itself
/// (most derived) — use its type if non-empty, otherwise fall back to parents.
fn resolve_frame_type(chain: &[Arc<TemplateEntry>]) -> String {
    chain
        .last()
        .filter(|e| !e.widget_type.is_empty())
        .map(|e| e.widget_type.clone())
        .or_else(|| {
            chain
                .iter()
                .find(|e| !e.widget_type.is_empty())
                .map(|e| e.widget_type.clone())
        })
        .unwrap_or_else(|| "Frame".to_string())
}

/// Collect key-value pairs from all entries in the inheritance chain.
fn collect_key_values(chain: &[Arc<TemplateEntry>]) -> Vec<TemplateKeyValueInfo> {
    chain
        .iter()
        .flat_map(|entry| entry.frame.all_key_values())
        .flat_map(|key_values| key_values.values.iter())
        .map(|key_value| TemplateKeyValueInfo {
            key: key_value.key.clone(),
            value: key_value.value.clone(),
            value_type: key_value.value_type.clone(),
        })
        .collect()
}

/// Resolve (width, height) across the inheritance chain.
/// Most derived entry wins. Within an entry, direct `x`/`y` attrs override `AbsDimension`.
fn resolve_chain_size(chain: &[Arc<TemplateEntry>]) -> (f32, f32) {
    let mut width: f32 = 0.0;
    let mut height: f32 = 0.0;
    for entry in chain {
        let Some(size) = entry.frame.size() else {
            continue;
        };
        if let Some(ref abs) = size.abs_dimension {
            if let Some(x) = abs.x {
                width = x;
            }
            if let Some(y) = abs.y {
                height = y;
            }
        }
        if let Some(x) = size.x {
            width = x;
        }
        if let Some(y) = size.y {
            height = y;
        }
    }
    (width, height)
}

struct IntrinsicFrameTemplate {
    name: &'static str,
    widget_type: &'static str,
    inherits: &'static str,
    mixin: &'static str,
}

fn intrinsic_frame_templates() -> &'static [IntrinsicFrameTemplate] {
    &[
        IntrinsicFrameTemplate {
            name: "WoWScrollBoxList",
            widget_type: "Frame",
            inherits: "ScrollBoxBaseTemplate",
            mixin: "ScrollBoxListMixin",
        },
        IntrinsicFrameTemplate {
            name: "WoWScrollBox",
            widget_type: "Frame",
            inherits: "ScrollBoxBaseTemplate",
            mixin: "ScrollBoxBaseMixin",
        },
        IntrinsicFrameTemplate {
            name: "WoWTrimScrollBar",
            widget_type: "EventFrame",
            inherits: "WowTrimScrollBarTemplate",
            mixin: "",
        },
        IntrinsicFrameTemplate {
            name: "UIThemeContainerFrame",
            widget_type: "Frame",
            inherits: "",
            mixin: "UIThemeContainerMixin",
        },
    ]
}

fn intrinsic_frame_xml(spec: &IntrinsicFrameTemplate) -> FrameXml {
    FrameXml {
        inherits: Some(spec.inherits.to_string()),
        mixin: intrinsic_mixin(spec.mixin),
        is_virtual: Some(true),
        ..Default::default()
    }
}

fn intrinsic_mixin(mixin: &str) -> Option<String> {
    if mixin.is_empty() {
        None
    } else {
        Some(mixin.to_string())
    }
}

fn button_frame_template_xml() -> FrameXml {
    FrameXml {
        is_virtual: Some(true),
        children: vec![button_frame_inset_child()],
        ..Default::default()
    }
}

fn button_frame_inset_child() -> FrameChildElement {
    FrameChildElement::Frame(FrameXml {
        name: Some("$parentInset".to_string()),
        parent_key: Some("Inset".to_string()),
        inherits: Some("InsetFrameTemplate".to_string()),
        ..Default::default()
    })
}

fn merge_texture_template_chain(texture: &TextureXml, templates: &[TextureXml]) -> TextureXml {
    let Some((base, derived)) = templates.split_first() else {
        return texture.clone();
    };
    let mut merged = base.clone();
    for template in derived {
        merge_texture_fields(&mut merged, template);
    }
    merge_texture_fields(&mut merged, texture);

    merged.name = texture.name.clone();
    merged.parent_key = texture.parent_key.clone();
    merged.is_virtual = texture.is_virtual;
    merged.inherits = texture.inherits.clone();
    merged.animations = texture.animations.clone();
    merged.scripts = texture.scripts.clone();
    merged.masked_textures = texture.masked_textures.clone();
    merged
}

/// Overlay `src` fields onto `dst` where `src` has a value.
fn merge_texture_fields(dst: &mut TextureXml, src: &TextureXml) {
    macro_rules! merge_fields {
        ($($field:ident),+) => {$(
            if src.$field.is_some() {
                dst.$field.clone_from(&src.$field);
            }
        )+};
    }
    merge_fields!(
        file,
        atlas,
        use_atlas_size,
        tex_coords,
        size,
        color,
        horiz_tile,
        vert_tile,
        h_wrap_mode,
        v_wrap_mode,
        thickness,
        hidden,
        alpha,
        scale,
        set_all_points,
        parent_array,
        anchors,
        mixin
    );
    merge_texture_key_values(dst, src);
    merge_texture_blend_mode(dst, src);
}

fn merge_texture_key_values(dst: &mut TextureXml, src: &TextureXml) {
    let Some(values) = &src.key_values else {
        return;
    };
    match &mut dst.key_values {
        Some(inherited) => inherited.values.extend(values.values.iter().cloned()),
        None => dst.key_values = Some(values.clone()),
    }
}

fn merge_texture_blend_mode(dst: &mut TextureXml, src: &TextureXml) {
    let Some(mode) = src.effective_blend_mode() else {
        return;
    };
    let mode = mode.to_string();
    dst.alpha_mode = Some(mode.clone());
    dst.blend_mode = Some(mode);
}

fn collect_texture_key_values_from_inherits(
    registry: &HashMap<String, TextureXml>,
    inherits: Option<&str>,
    visited: &mut HashSet<String>,
    values: &mut Vec<TemplateKeyValueInfo>,
) {
    let Some(inherits) = inherits else { return };
    for name in inherits.split(',').map(|s| s.trim()) {
        if name.is_empty() || !visited.insert(name.to_string()) {
            continue;
        }
        let Some(template) = registry.get(name) else {
            continue;
        };
        collect_texture_key_values_from_inherits(
            registry,
            template.inherits.as_deref(),
            visited,
            values,
        );
        append_texture_key_values(template, values);
    }
}

fn append_texture_key_values(texture: &TextureXml, values: &mut Vec<TemplateKeyValueInfo>) {
    let Some(key_values) = &texture.key_values else {
        return;
    };
    values.extend(
        key_values
            .values
            .iter()
            .map(|key_value| TemplateKeyValueInfo {
                key: key_value.key.clone(),
                value: key_value.value.clone(),
                value_type: key_value.value_type.clone(),
            }),
    );
}

/// Append unique mixin names from a comma-separated string.
/// Resolve mixins from an inherits chain + own mixin attribute.
/// `lookup_parent_mixin` maps a parent template name to its mixin string (owned).
fn collect_inherited_mixins(
    inherits: Option<&str>,
    own_mixin: Option<&str>,
    lookup_parent_mixin: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut mixins = Vec::new();
    let mut seen_mixins = HashSet::new();
    if let Some(inherits) = inherits {
        for parent_name in inherits.split(',').map(|s| s.trim()) {
            if let Some(parent_mixin) = lookup_parent_mixin(parent_name) {
                append_unique_mixins(&mut mixins, &mut seen_mixins, Some(&parent_mixin));
            }
        }
    }
    append_unique_mixins(&mut mixins, &mut seen_mixins, own_mixin);
    mixins
}

fn append_unique_mixins(
    mixins: &mut Vec<String>,
    seen_mixins: &mut HashSet<String>,
    attr: Option<&str>,
) {
    let Some(attr) = attr else { return };
    for name in attr.split(',').map(|s| s.trim()) {
        if !name.is_empty() && seen_mixins.insert(name.to_string()) {
            mixins.push(name.to_string());
        }
    }
}
