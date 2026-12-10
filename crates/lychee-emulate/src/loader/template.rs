// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/xml_frame.rs, GPL-3.0-only).
use super::{Addon, environment};
mod animations;
mod regions;
use crate::{
    lua_api::{frame, methods::*, sim, sim_mut},
    widget::{AnchorPoint, DrawLayer, FrameStrata},
    xml::*,
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, runtime_error, vm::state::LuaState};
use regions::{region_text, region_texture};

pub(super) fn element(
    state: &mut LuaState,
    el: &XmlElement,
    addon: &Addon,
    path: &str,
    private: Val,
) -> LuaResult<()> {
    let env = environment(state, addon);
    let context = registry_table_or_create(state, "xml.contexts");
    let key = format!("{}:{path}", addon.name);
    let mut ctx = table_get(state, context, &key);
    if ctx.is_nil() {
        ctx = create_table(state);
        table_set(state, context, &key, ctx);
        let source_path = create_string(state, path);
        table_set_static(state, ctx, "path", source_path);
        table_set_static(state, ctx, "env", env);
        table_set_static(state, ctx, "private", private);
        let name = create_string(state, &addon.name);
        table_set_static(state, ctx, "addon", name);
        if addon.origin == crate::SourceOrigin::Addon {
            table_set_static(state, ctx, "taint", name);
        }
    }
    scoped_element(state, el, addon, ctx)
}
fn scoped_element(state: &mut LuaState, el: &XmlElement, addon: &Addon, ctx: Val) -> LuaResult<()> {
    if let Some((xml, kind)) = el.as_frame_data() {
        if xml.is_virtual == Some(true) || xml.intrinsic == Some(true) {
            if let Some(name) = &xml.name {
                if addon.origin == crate::SourceOrigin::Blizzard
                    && let Some(scripts) = xml.scripts()
                {
                    let env = env_of(state, ctx);
                    for handler in &scripts.on_attribute_changed {
                        if let Some(path) = &handler.function
                            && !path.contains('.')
                            && let Val::Table(t) = env
                            && state
                                .gc
                                .tables
                                .get(t)
                                .is_some_and(|t| t.get_slot_taint_str(path.as_bytes()).is_none())
                            && let Val::Function(f) = resolve(state, env, path)
                            && lychee_lua_vm::stdlib::taint::get_closure_taint(state, f).is_none()
                        {
                            // Keep the original callback from the Blizzard template declaration.
                            // Addons can instantiate this template after the global has changed.
                            table_set(
                                state,
                                ctx,
                                &format!("attributeCallback:{path}"),
                                Val::Function(f),
                            );
                        }
                    }
                }
                sim_mut(state)?
                    .templates
                    .register_template_with_local_source(
                        name,
                        kind,
                        xml.clone(),
                        Some(ctx),
                        (addon.origin == crate::SourceOrigin::Addon).then(|| addon.name.clone()),
                    );
            }
        } else {
            let parent = xml
                .parent
                .as_deref()
                .and_then(|p| sim(state).ok()?.widgets.get_id_by_name(p));
            construct(
                state,
                kind,
                xml.name.clone(),
                parent,
                xml.inherits.as_deref(),
                Some((xml, ctx)),
            )?;
        }
    } else {
        match el {
            XmlElement::Texture(t) if t.is_virtual == Some(true) => {
                if let Some(name) = &t.name {
                    sim_mut(state)?
                        .templates
                        .register_texture_template(name, t.clone());
                    let scopes = registry_table_or_create(state, "region.texture");
                    table_set(state, scopes, name, ctx);
                }
            }
            XmlElement::FontString(t) if t.is_virtual == Some(true) => {
                if let Some(name) = &t.name {
                    sim_mut(state)?
                        .templates
                        .register_font_string_template(name, t.clone());
                    let scopes = registry_table_or_create(state, "region.font_string");
                    table_set(state, scopes, name, ctx);
                }
            }
            XmlElement::Font(t) => {
                font(state, t)?;
            }
            XmlElement::FontFamily(t) => {
                if let Some(name) = &t.name {
                    let family = make_font(state, name)?;
                    let mut first = true;
                    for member in &t.members {
                        if let Some(xml) = &member.font {
                            let child = font(state, xml)?;
                            if let Some(alphabet) = &member.alphabet {
                                table_set(state, family, alphabet, child);
                            }
                            if first {
                                call_widget_method(state, family, "SetFontObject", &[child])?;
                                first = false;
                            }
                        }
                    }
                }
            }
            XmlElement::AnimationGroup(t) if t.is_virtual == Some(true) => {
                if let Some(name) = &t.name {
                    sim_mut(state)?
                        .templates
                        .register_anim_group_template(name, t.clone());
                }
            }
            XmlElement::Animation(t)
            | XmlElement::Alpha(t)
            | XmlElement::Translation(t)
            | XmlElement::Scale(t)
            | XmlElement::Rotation(t)
            | XmlElement::Path(t)
            | XmlElement::LineScale(t)
            | XmlElement::LineTranslation(t)
            | XmlElement::FlipBook(t)
            | XmlElement::VertexColor(t)
            | XmlElement::TextureCoordTranslation(t)
                if t.is_virtual == Some(true) =>
            {
                if let Some(name) = &t.name {
                    sim_mut(state)?
                        .templates
                        .register_animation_template(name, t.clone());
                }
            }
            XmlElement::ScopedModifier(scope) => {
                let sub = create_table(state);
                for k in [
                    "env",
                    "private",
                    "path",
                    "addon",
                    "taint",
                    "forbidden",
                    "lockdown",
                    "privateTable",
                    "hide",
                    "secure",
                ] {
                    let val = table_get(state, ctx, k);
                    table_set(state, sub, k, val);
                }
                for (key, value) in [
                    ("forbidden", scope.forbidden),
                    ("lockdown", scope.full_lockdown),
                    ("privateTable", scope.use_forbidden_object_table),
                    ("hide", scope.hide_from_global_env),
                    ("secure", scope.add_to_secure_env),
                ] {
                    if let Some(value) = value {
                        table_set(state, sub, key, Val::Bool(value));
                    }
                }
                if scope.scripts_use_given_env == Some(true)
                    && addon.origin == crate::SourceOrigin::Blizzard
                {
                    let env = environment(state, addon);
                    table_set(state, sub, "env", env);
                }
                // Template entries retain their defining context for the generation.
                let contexts = registry_table_or_create(state, "xml.scopes");
                if let (Val::Table(t), Val::Table(v)) = (contexts, sub) {
                    state.gc.tables.get_mut(t).unwrap().raw_set(
                        Val::Table(v),
                        Val::Bool(true),
                        &state.gc.string_arena,
                    )?;
                    state.gc.barrier_back(t);
                }
                for e in &scope.elements {
                    scoped_element(state, e, addon, sub)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn make_font(state: &mut LuaState, name: &str) -> LuaResult<Val> {
    let ctor = state.get_global_val("CreateFont");
    let n = create_string(state, name);
    call_function_state(state, ctor, &[n])
}
pub(crate) fn call_widget_method(
    state: &mut LuaState,
    obj: Val,
    name: &str,
    args: &[Val],
) -> LuaResult<()> {
    let key = create_string(state, name);
    let f = xml_op(state, "method", obj, &[key])?;
    let mut values = vec![obj];
    values.extend_from_slice(args);
    call_function_state(state, f, &values)?;
    Ok(())
}
fn font(state: &mut LuaState, xml: &FontXml) -> LuaResult<Val> {
    let obj = if let Some(name) = &xml.name {
        make_font(state, name)?
    } else {
        crate::lua_api::fonts::create_font_object(state, None)
    };
    if let Some(inherits) = &xml.inherits {
        let parent = state.get_global_val(inherits);
        if !parent.is_nil() {
            call_widget_method(state, obj, "SetFontObject", &[parent])?;
        }
    }
    if let Some(file) = &xml.font {
        let path = create_string(state, file);
        let flags = create_string(state, xml.outline.as_deref().unwrap_or_default());
        call_widget_method(
            state,
            obj,
            "SetFont",
            &[path, Val::Num(xml.height.unwrap_or(12.).into()), flags],
        )?;
    } else if let Some(height) = xml.height {
        call_widget_method(state, obj, "SetFontHeight", &[Val::Num(height.into())])?;
    }
    Ok(obj)
}
fn env_of(state: &mut LuaState, ctx: Val) -> Val {
    let env = table_get_static(state, ctx, "env");
    if env.is_nil() {
        Val::Table(state.global)
    } else {
        env
    }
}
fn resolve(state: &mut LuaState, root: Val, path: &str) -> Val {
    path.split('.').fold(root, |v, k| table_get(state, v, k))
}
fn xml_op(state: &mut LuaState, op: &str, object: Val, args: &[Val]) -> LuaResult<Val> {
    let f = registry_get(state, "frame.xml");
    let mut values = vec![create_string(state, op), object];
    values.extend_from_slice(args);
    call_function_state(state, f, &values)
}
fn bind_parent(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    key: Option<&str>,
    array: Option<&str>,
) -> LuaResult<()> {
    let p = sim(state)?.widgets.get(id).and_then(|f| f.parent_id);
    if let Some(p) = p {
        let parent = frame::reference(state, p);
        if let Some(key) = key {
            table_set(state, parent, key, obj);
            sim_mut(state)?
                .widgets
                .get_mut(p)
                .unwrap()
                .children_keys
                .insert(key.to_owned(), id);
        }
        if let Some(array) = array {
            let a = create_string(state, array);
            xml_op(state, "array", parent, &[a, obj])?;
        }
    }
    Ok(())
}
pub(crate) fn construct(
    state: &mut LuaState,
    kind: &str,
    name: Option<String>,
    parent: Option<u64>,
    inherits: Option<&str>,
    xml: Option<(&FrameXml, Val)>,
) -> LuaResult<Val> {
    if sim(state)?.construction_depth >= 96 {
        return Err(runtime_error("recursive XML widget construction"));
    }
    sim_mut(state)?.construction_depth += 1;
    let result = instantiate(state, kind, name, parent, inherits, xml);
    sim_mut(state)?.construction_depth -= 1;
    result
}
fn instantiate(
    state: &mut LuaState,
    kind: &str,
    name: Option<String>,
    parent: Option<u64>,
    inherits: Option<&str>,
    xml: Option<(&FrameXml, Val)>,
) -> LuaResult<Val> {
    if let Some(parent) = parent
        && xml.is_none()
    {
        match kind {
            "Texture" | "MaskTexture" | "Line" => {
                let t = TextureXml {
                    name,
                    inherits: inherits.map(str::to_owned),
                    ..Default::default()
                };
                let id = region_texture(state, parent, &t, kind, Val::Nil)?;
                return Ok(frame::reference(state, id));
            }
            "FontString" => {
                let t = FontStringXml {
                    name,
                    inherits: inherits.map(str::to_owned),
                    ..Default::default()
                };
                let id = region_text(state, parent, &t, Val::Nil)?;
                return Ok(frame::reference(state, id));
            }
            _ => {}
        }
    }
    let intrinsic = sim(state)?
        .templates
        .get_template(kind)
        .filter(|e| e.frame.intrinsic == Some(true))
        .cloned();
    let chain = sim_mut(state)?.templates.get_template_chain(
        &[
            intrinsic.as_ref().map(|_| kind).unwrap_or(""),
            inherits.unwrap_or(""),
        ]
        .join(","),
    );
    let kind = intrinsic.as_ref().map_or(kind, |t| t.widget_type.as_str());
    let name = name.map(|n| {
        let s = sim(state).unwrap();
        n.replace("$parent", named_ancestor(&s.widgets, parent))
    });
    let (id, obj) = if let Some(root) = name
        .as_deref()
        .filter(|n| matches!(*n, "WorldFrame" | "UIParent"))
        .and_then(|n| sim(state).ok()?.widgets.get_id_by_name(n))
    {
        (root, frame::reference(state, root))
    } else {
        frame::allocate(state, kind, name, parent)?
    };
    // Child scripts can consult the most-derived parent's XML keys during OnLoad.
    let definitions = chain
        .iter()
        .map(|entry| (&entry.frame, entry.local_source.unwrap_or(Val::Nil)))
        .chain(xml);
    for (definition, ctx) in definitions.clone() {
        apply_properties(state, id, obj, definition, ctx)?;
    }
    for (definition, ctx) in definitions {
        apply_contents(state, id, obj, definition, ctx)?;
    }
    frame::fire(state, id, "OnLoad", &[])?;
    if sim(state)?.widgets.is_ancestor_visible(id) {
        frame::fire(state, id, "OnShow", &[])?;
    }
    Ok(obj)
}
fn apply_properties(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    xml: &FrameXml,
    ctx: Val,
) -> LuaResult<()> {
    if xml.forbidden_aspects().is_some_and(|declaration| {
        declaration
            .aspects
            .iter()
            .any(|aspect| aspect.aspect == "UntrustedLayoutScriptExecution")
    }) {
        sim_mut(state)?.widgets.restrict_layout_scripts(id);
    }
    if !ctx.is_nil() {
        let hidden = table_get(state, ctx, "hide") == Val::Bool(true);
        let secure = table_get(state, ctx, "secure") == Val::Bool(true)
            && table_get(state, ctx, "taint").is_nil();
        let forbidden = table_get(state, ctx, "forbidden") == Val::Bool(true);
        let locked = table_get(state, ctx, "lockdown") == Val::Bool(true);
        let mut s = sim_mut(state)?;
        let f = s.widgets.get_mut(id).unwrap();
        f.forbidden |= forbidden;
        f.full_lockdown |= locked;
        let name = f.name.clone();
        drop(s);
        if let Some(name) = name {
            let private_env = registry_get(state, "addon.secure");
            let given = env_of(state, ctx);
            if secure || given == private_env {
                table_set(state, private_env, &name, obj);
            }
            if hidden {
                state.set_global_val(&name, Val::Nil)?;
            }
        }
    }
    bind_parent(
        state,
        id,
        obj,
        xml.parent_key.as_deref(),
        xml.parent_array.as_deref(),
    )?;
    if let Some(mixins) = xml.combined_mixin() {
        let env = env_of(state, ctx);
        for name in mixins
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
        {
            let mixin = resolve(state, env, name);
            if !mixin.is_nil() {
                xml_op(state, "mixin", obj, &[mixin])?;
            }
        }
    }
    if let Some(block) = xml.mixins() {
        let builtin = !ctx.is_nil() && table_get_static(state, ctx, "taint").is_nil();
        let partitioned =
            builtin && table_get_static(state, ctx, "privateTable") == Val::Bool(true);
        for entry in &block.entries {
            let sourced = entry.source.as_deref() == Some("secure");
            if sourced && !builtin {
                continue;
            }
            let env = if sourced {
                registry_get(state, "addon.secure")
            } else {
                env_of(state, ctx)
            };
            let mixin = resolve(state, env, &entry.key);
            if mixin.is_nil() {
                continue;
            }
            if !builtin {
                xml_op(state, "mixin", obj, &[mixin])?;
                continue;
            }
            let private = entry
                .target_partition
                .as_deref()
                .map_or(partitioned, |n| matches!(n, "secure" | "forbidden"));
            let inbound = matches!(
                entry.inbound_partition.as_deref(),
                Some("secure" | "forbidden")
            );
            let flags = (if private { 1 } else { 0 })
                + (if inbound { 2 } else { 0 })
                + (if sourced && entry.secure_delegates == Some(true) {
                    4
                } else {
                    0
                });
            xml_op(
                state,
                "partitionMixin",
                obj,
                &[mixin, Val::Num(flags as f64)],
            )?;
        }
    }
    let text = xml
        .text
        .as_deref()
        .map(|text| regions::localized_text(state, ctx, text))
        .transpose()?;
    {
        let mut s = sim_mut(state)?;
        if let Some(tags) = &xml.roleset {
            let names = crate::c_api::roleset::split_roleset_list(tags);
            crate::c_api::roleset::update_frame_rolesets(&mut s, id, |existing| *existing = names);
        }
        let f = s.widgets.get_mut(id).unwrap();
        if let Some(mode) = xml
            .on_update_mode
            .as_deref()
            .and_then(crate::c_api::on_update::OnUpdateMode::from_xml_name)
        {
            f.on_update_mode = mode;
        }
        if let Some(v) = xml.hidden {
            f.visible = !v;
        }
        if let Some(v) = xml.alpha {
            f.alpha = v;
        }
        if let Some(v) = xml.scale {
            f.scale = v;
        }
        if let Some(v) = xml.protected {
            f.is_protected |= v;
        }
        if let Some(v) = xml.enable_mouse {
            f.set_mouse_enabled(v);
        }
        if let Some(v) = xml.frame_strata.as_deref().and_then(FrameStrata::from_str) {
            f.frame_strata = v;
        }
        if let Some(id) = xml.xml_id {
            f.user_id = id;
        }
        if let Some(v) = xml.frame_level {
            f.frame_level = v;
        }
        if let Some(v) = text {
            f.text = Some(v);
        }
    }
    geometry(
        state,
        id,
        xml.size(),
        xml.anchors(),
        xml.set_all_points.unwrap_or(false),
    )?;
    for block in xml.all_key_values() {
        keys(state, obj, block, ctx)?;
    }
    if let Some(attrs) = xml.xml_attributes() {
        for a in &attrs.entries {
            let name = create_string(state, &a.name);
            let v = typed(
                state,
                a.value.as_deref().unwrap_or(""),
                a.attr_type.as_deref(),
                ctx,
            );
            let method = create_string(state, "SetAttribute");
            let func = xml_op(state, "method", obj, &[method])?;
            call_function_state(state, func, &[obj, name, v])?;
        }
    }
    Ok(())
}
fn attach_declared_region(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    setter: &str,
    region: Val,
    ctx: Val,
) -> LuaResult<()> {
    if !ctx.is_nil()
        && table_get_static(state, ctx, "taint").is_nil()
        && sim(state)?.widgets.get(id).is_some_and(|f| f.full_lockdown)
    {
        let field = create_string(state, setter.trim_start_matches("Set"));
        xml_op(state, "declaredRegion", obj, &[field, region])?;
    } else {
        call_widget_method(state, obj, setter, &[region])?;
    }
    Ok(())
}
fn apply_contents(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    xml: &FrameXml,
    ctx: Val,
) -> LuaResult<()> {
    for layers in xml.layers() {
        for layer in &layers.layers {
            for el in &layer.elements {
                let child = match el {
                    LayerElement::Texture(t) => region_texture(state, id, t, "Texture", ctx)?,
                    LayerElement::MaskTexture(t) => {
                        region_texture(state, id, t, "MaskTexture", ctx)?
                    }
                    LayerElement::Line(t) => region_texture(state, id, t, "Line", ctx)?,
                    LayerElement::FontString(t) => region_text(state, id, t, ctx)?,
                };
                if let Some(level) = layer.level.as_deref().and_then(DrawLayer::from_str) {
                    sim_mut(state)?.widgets.get_mut(child).unwrap().draw_layer = level;
                }
            }
        }
    }
    for (setter, font) in xml.button_fonts() {
        if let Some(style) = font.and_then(|f| f.style.as_deref().or(f.inherits.as_deref())) {
            let env = env_of(state, ctx);
            let value = resolve(state, env, style);
            if !value.is_nil() {
                call_widget_method(state, obj, setter, &[value])?;
            }
            if setter == "SetNormalFontObject"
                && xml.button_text().is_none()
                && !sim(state)?
                    .widgets
                    .get(id)
                    .is_some_and(|f| f.children_keys.contains_key("Text"))
            {
                let spec = FontStringXml {
                    inherits: Some(style.into()),
                    ..Default::default()
                };
                let child = region_text(state, id, &spec, ctx)?;
                let region = frame::reference(state, child);
                attach_declared_region(state, id, obj, "SetFontString", region, ctx)?;
            }
        }
    }
    if let Some(text) = xml.button_text() {
        let child = region_text(state, id, text, ctx)?;
        let region = frame::reference(state, child);
        attach_declared_region(state, id, obj, "SetFontString", region, ctx)?;
    }
    for (set, texture) in [
        ("SetNormalTexture", xml.normal_texture()),
        ("SetPushedTexture", xml.pushed_texture()),
        ("SetHighlightTexture", xml.highlight_texture()),
        ("SetDisabledTexture", xml.disabled_texture()),
        ("SetCheckedTexture", xml.checked_texture()),
        ("SetDisabledCheckedTexture", xml.disabled_checked_texture()),
        ("SetThumbTexture", xml.thumb_texture()),
        ("SetStatusBarTexture", xml.bar_texture()),
    ] {
        if let Some(texture) = texture {
            let child = region_texture(state, id, texture, "Texture", ctx)?;
            let region = frame::reference(state, child);
            attach_declared_region(state, id, obj, set, region, ctx)?;
        }
    }
    for child_el in &xml.children {
        let (set, texture) = match child_el {
            FrameChildElement::ColorWheelTexture(t) => ("SetColorWheelTexture", t),
            FrameChildElement::ColorWheelThumbTexture(t) => ("SetColorWheelThumbTexture", t),
            FrameChildElement::ColorValueTexture(t) => ("SetColorValueTexture", t),
            FrameChildElement::ColorValueThumbTexture(t) => ("SetColorValueThumbTexture", t),
            FrameChildElement::ColorAlphaTexture(t) => ("SetColorAlphaTexture", t),
            FrameChildElement::ColorAlphaThumbTexture(t) => ("SetColorAlphaThumbTexture", t),
            _ => continue,
        };
        let child = region_texture(state, id, texture, "Texture", ctx)?;
        let region = frame::reference(state, child);
        attach_declared_region(state, id, obj, set, region, ctx)?;
    }
    if xml.text.is_some() {
        let mut host = sim_mut(state)?;
        if let Some((font, text)) = host
            .widgets
            .get(id)
            .and_then(|f| Some((*f.children_keys.get("Text")?, f.text.clone()?)))
        {
            host.widgets.get_mut_visual(font).unwrap().text = Some(text);
        }
    }
    for (child, kind) in xml.all_frame_elements() {
        construct(
            state,
            kind,
            child.name.clone(),
            Some(id),
            child.inherits.as_deref(),
            Some((child, ctx)),
        )?;
    }
    if let Some(block) = xml.scroll_child() {
        for (child, kind) in block
            .children
            .iter()
            .filter_map(|element| element.as_frame_data())
        {
            let region = construct(
                state,
                kind,
                child.name.clone(),
                Some(id),
                child.inherits.as_deref(),
                Some((child, ctx)),
            )?;
            call_widget_method(state, obj, "SetScrollChild", &[region])?;
        }
    }
    if let Some(block) = xml.animations() {
        for g in &block.animations {
            animations::group(state, id, g, ctx)?;
        }
    }
    if let Some(scripts) = xml.scripts() {
        bind_frame_scripts(state, obj, scripts, ctx, xml.intrinsic == Some(true))?;
    }
    Ok(())
}
fn geometry(
    state: &mut LuaState,
    id: u64,
    size: Option<&SizeXml>,
    anchors: Option<&AnchorsXml>,
    all: bool,
) -> LuaResult<()> {
    let mut s = sim_mut(state)?;
    if let Some(d) = size {
        let f = s.widgets.get_mut(id).unwrap();
        if let Some(w) = d.x.or_else(|| d.abs_dimension.as_ref()?.x) {
            f.width = w;
        }
        if let Some(h) = d.y.or_else(|| d.abs_dimension.as_ref()?.y) {
            f.height = h;
        }
    }
    if all {
        let f = s.widgets.get_mut_for_anchor_edit(id).unwrap();
        for p in [AnchorPoint::TopLeft, AnchorPoint::BottomRight] {
            f.set_point(p, None, p, 0., 0.);
        }
    }
    if let Some(block) = anchors {
        for a in &block.anchors {
            let p = a
                .point
                .as_deref()
                .and_then(AnchorPoint::from_str)
                .unwrap_or_default();
            let relative = a
                .relative_point
                .as_deref()
                .and_then(AnchorPoint::from_str)
                .unwrap_or(p);
            let parent = s.widgets.get(id).and_then(|f| f.parent_id);
            let target = a
                .relative_to
                .as_deref()
                .or(a.relative_key.as_deref())
                .and_then(|n| {
                    if let Some(tail) = n.strip_prefix("$parent") {
                        tail.trim_start_matches('.')
                            .split('.')
                            .filter(|k| !k.is_empty())
                            .try_fold(parent?, |p, k| {
                                s.widgets.get(p)?.children_keys.get(k).copied()
                            })
                    } else {
                        s.widgets.get_id_by_name(n)
                    }
                });
            let x =
                a.x.or_else(|| a.offset.as_ref()?.x)
                    .or_else(|| a.offset.as_ref()?.abs_dimension.as_ref()?.x)
                    .unwrap_or(0.);
            let y =
                a.y.or_else(|| a.offset.as_ref()?.y)
                    .or_else(|| a.offset.as_ref()?.abs_dimension.as_ref()?.y)
                    .unwrap_or(0.);
            let f = s.widgets.get_mut_for_anchor_edit(id).unwrap();
            if let Some(n) = a.relative_to.as_ref().filter(|_| target.is_none()) {
                f.set_point_with_name(p, Some(n.clone()), relative, x, y);
            } else {
                f.set_point(p, target.map(|i| i as usize), relative, x, y);
            }
        }
    }
    s.widgets.mark_anchor_rect_dirty(id);
    Ok(())
}
fn typed(state: &mut LuaState, value: &str, ty: Option<&str>, ctx: Val) -> Val {
    match ty.unwrap_or("string") {
        "boolean" => Val::Bool(value == "1" || value.eq_ignore_ascii_case("true")),
        "number" => value.parse().map_or(Val::Nil, Val::Num),
        "global" => {
            let env = env_of(state, ctx);
            resolve(state, env, value)
        }
        _ => create_string(state, value),
    }
}
fn keys(state: &mut LuaState, obj: Val, block: &KeyValuesXml, ctx: Val) -> LuaResult<()> {
    let private = table_get_static(state, ctx, "taint").is_nil()
        && table_get_static(state, ctx, "privateTable") == Val::Bool(true);
    for kv in &block.values {
        let v = typed(state, &kv.value, kv.value_type.as_deref(), ctx);
        if private {
            let key = create_string(state, &kv.key);
            xml_op(state, "privateKey", obj, &[key, v])?;
        } else {
            table_set(state, obj, &kv.key, v);
        }
    }
    Ok(())
}
fn named_ancestor(widgets: &crate::widget::WidgetRegistry, mut parent: Option<u64>) -> &str {
    while let Some(frame) = parent.and_then(|id| widgets.get(id)) {
        if let Some(name) = frame.name.as_deref() {
            return name;
        }
        parent = frame.parent_id;
    }
    ""
}
fn child_name(state: &LuaState, parent: u64, name: Option<&String>) -> Option<String> {
    let s = sim(state).ok()?;
    Some(name?.replace("$parent", named_ancestor(&s.widgets, Some(parent))))
}
fn script(
    state: &mut LuaState,
    obj: Val,
    name: &str,
    s: &ScriptBodyXml,
    ctx: Val,
    intrinsic: bool,
) -> LuaResult<()> {
    let env = env_of(state, ctx);
    let fun = if let Some(method) = &s.method {
        let m = create_string(state, method);
        let private = table_get_static(state, ctx, "taint").is_nil()
            && table_get_static(state, ctx, "privateTable") == Val::Bool(true);
        xml_op(
            state,
            if private { "privateMethod" } else { "method" },
            obj,
            &[m],
        )?
    } else if let Some(path) = &s.function {
        resolve(state, env, path)
    } else if let Some(body) = &s.body {
        let parameters = match name {
            "OnEvent" => "self, event, ...",
            "OnUpdate" => "self, elapsed, ...",
            "OnClick" | "OnMouseDown" | "OnMouseUp" => "self, button, down, ...",
            "OnCursorChanged" => "self, x, y, width, height, ...",
            "OnValueChanged" => "self, value, ...",
            _ => "self, ...",
        };
        let source = format!(
            "local addonName, addonTable = ...; return function({parameters})\n{body}\nend"
        );
        let path = table_get_static(state, ctx, "path");
        let path = val_to_string(state, path).unwrap_or_else(|| "xml".into());
        let widget = extract_frame_id(state, obj)
            .and_then(|id| sim(state).ok()?.widgets.get(id)?.name.clone());
        let label = widget.as_deref().unwrap_or("<anonymous>");
        let chunk_name = format!("{path}:{label}.{name}");
        let handler = super::bytecode::compile(state, &chunk_name, source.as_bytes())?;
        let chunk = Val::Function(handler.gc_ref());
        let set = registry_get(state, "engine.setfenv");
        call_function_state(state, set, &[chunk, env])?;
        let private = table_get_static(state, ctx, "private");
        let taint = table_get_static(state, ctx, "taint");
        let addon = table_get_static(state, ctx, "addon");
        let ret = call_function_state(state, chunk, &[addon, private])?;
        if let Val::Function(f) = ret {
            let tag = val_to_string(state, taint);
            lychee_lua_vm::stdlib::taint::set_closure_taint(state, f, tag.as_deref())?;
        }
        ret
    } else {
        Val::Nil
    };
    if fun.is_nil() {
        return Ok(());
    }
    let n = create_string(state, name);
    if intrinsic {
        let order = create_string(state, s.intrinsic_order.as_deref().unwrap_or("precall"));
        xml_op(state, "intrinsicScript", obj, &[n, fun, order])?;
        return Ok(());
    }
    let order = s
        .inherit
        .as_deref()
        .map_or(Val::Nil, |v| create_string(state, v));
    let id = frame::id(state, obj)?;
    let builtin = !ctx.is_nil() && table_get_static(state, ctx, "taint").is_nil();
    if builtin && sim(state)?.widgets.get(id).is_some_and(|f| f.full_lockdown) {
        // Original XML declares scripts on locked frames during construction.
        // Public frame methods still enforce the normal access checks.
        let callback = xml_op(state, "declaredLockedScript", obj, &[n, fun, order])?;
        frame::store_script(state, id, name, callback)?;
    } else {
        let original_attribute_callback = builtin
            && name == "OnAttributeChanged"
            && order.is_nil()
            && sim(state)?.widgets.get(id).is_some_and(|f| f.is_protected)
            && s.function.as_ref().is_some_and(|path| {
                table_get(state, ctx, &format!("attributeCallback:{path}")) == fun
            });
        let op = if original_attribute_callback {
            "declaredAttributeScript"
        } else {
            "script"
        };
        xml_op(state, op, obj, &[n, fun, order])?;
    }
    Ok(())
}
fn bind_scripts(state: &mut LuaState, obj: Val, s: &ScriptsXml, ctx: Val) -> LuaResult<()> {
    bind_frame_scripts(state, obj, s, ctx, false)
}
fn bind_frame_scripts(
    state: &mut LuaState,
    obj: Val,
    s: &ScriptsXml,
    ctx: Val,
    intrinsic: bool,
) -> LuaResult<()> {
    for (name, handlers) in [
        ("OnLoad", &s.on_load),
        ("PreClick", &s.pre_click),
        ("PostClick", &s.post_click),
        ("OnEvent", &s.on_event),
        ("OnUpdate", &s.on_update),
        ("OnMovieFinished", &s.on_movie_finished),
        ("OnClick", &s.on_click),
        ("OnDoubleClick", &s.on_double_click),
        ("OnShow", &s.on_show),
        ("OnHide", &s.on_hide),
        ("OnEnter", &s.on_enter),
        ("OnLeave", &s.on_leave),
        ("OnMouseDown", &s.on_mouse_down),
        ("OnMouseUp", &s.on_mouse_up),
        ("OnMouseWheel", &s.on_mouse_wheel),
        ("OnUiMapChanged", &s.on_ui_map_changed),
        ("OnDragStart", &s.on_drag_start),
        ("OnDragStop", &s.on_drag_stop),
        ("OnReceiveDrag", &s.on_receive_drag),
        ("OnEnterPressed", &s.on_enter_pressed),
        ("OnEscapePressed", &s.on_escape_pressed),
        ("OnTabPressed", &s.on_tab_pressed),
        ("OnSpacePressed", &s.on_space_pressed),
        ("OnArrowPressed", &s.on_arrow_pressed),
        ("OnCursorChanged", &s.on_cursor_changed),
        ("OnTextChanged", &s.on_text_changed),
        ("OnTextSet", &s.on_text_set),
        ("OnChar", &s.on_char),
        ("OnEditFocusGained", &s.on_edit_focus_gained),
        ("OnEditFocusLost", &s.on_edit_focus_lost),
        ("OnInputLanguageChanged", &s.on_input_language_changed),
        ("OnKeyDown", &s.on_key_down),
        ("OnKeyUp", &s.on_key_up),
        ("OnGamePadStick", &s.on_game_pad_stick),
        ("OnValueChanged", &s.on_value_changed),
        ("OnHorizontalScroll", &s.on_horizontal_scroll),
        ("OnVerticalScroll", &s.on_vertical_scroll),
        ("OnScrollRangeChanged", &s.on_scroll_range_changed),
        ("OnEnable", &s.on_enable),
        ("OnDisable", &s.on_disable),
        ("OnSizeChanged", &s.on_size_changed),
        ("OnAttributeChanged", &s.on_attribute_changed),
        ("OnHyperlinkClick", &s.on_hyperlink_click),
        ("OnHyperlinkEnter", &s.on_hyperlink_enter),
        ("OnHyperlinkLeave", &s.on_hyperlink_leave),
        ("OnPlay", &s.on_play),
        ("OnFinished", &s.on_finished),
        ("OnStop", &s.on_stop),
        ("OnLoop", &s.on_loop),
        ("OnPause", &s.on_pause),
        ("OnTooltipCleared", &s.on_tooltip_cleared),
        ("OnTooltipAddMoney", &s.on_tooltip_add_money),
        (
            "OnTooltipSetDefaultAnchor",
            &s.on_tooltip_set_default_anchor,
        ),
        ("OnTooltipSetFramestack", &s.on_tooltip_set_framestack),
        ("OnTooltipSetQuest", &s.on_tooltip_set_quest),
        ("OnTooltipSetSpell", &s.on_tooltip_set_spell),
        ("OnTooltipSetItem", &s.on_tooltip_set_item),
        ("OnTooltipSetUnit", &s.on_tooltip_set_unit),
    ] {
        for h in handlers {
            script(state, obj, name, h, ctx, intrinsic)?;
        }
    }
    Ok(())
}
