// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/xml_fontstring.rs, GPL-3.0-only).
use super::*;
use crate::{
    DataLookup,
    scene::TexWrapMode,
    widget::{Color, TextJustify},
};
use std::collections::HashSet;

pub(super) fn localized_text(state: &mut LuaState, ctx: Val, key: &str) -> LuaResult<String> {
    let env = env_of(state, ctx);
    let v = table_get(state, env, key);
    if let Some(text) = val_to_string(state, v) {
        return Ok(text);
    }
    if let DataLookup::Found { value, .. } = sim(state)?.data_provider.global_string(key) {
        return Ok(value.to_string());
    }
    Ok(key.to_owned())
}

pub(super) fn xml_color(state: &LuaState, c: &ColorXml) -> LuaResult<Option<Color>> {
    if let Some(name) = &c.color {
        let DataLookup::Found { value, .. } = sim(state)?.data_provider.global_color(name) else {
            return Ok(None);
        };
        let [a, r, g, b] = value.to_be_bytes().map(|n| f32::from(n) / 255.);
        return Ok(Some(Color::new(r, g, b, c.a.unwrap_or(a))));
    }
    Ok(Some(Color::new(
        c.r.unwrap_or(1.),
        c.g.unwrap_or(1.),
        c.b.unwrap_or(1.),
        c.a.unwrap_or(1.),
    )))
}

// Visit parents before children. A diamond applies its shared ancestor only once.
fn region_chain<T: Clone>(
    names: Option<&str>,
    lookup: impl Fn(&str) -> Option<(T, Option<String>)>,
) -> LuaResult<Vec<(String, T)>> {
    let mut chain = Vec::new();
    let mut done = HashSet::new();
    let mut active = HashSet::new();
    let mut stack = Vec::new();
    let push = |stack: &mut Vec<(String, bool)>, names: &str| {
        stack.extend(
            names
                .split(',')
                .rev()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| (n.to_owned(), false)),
        );
    };
    push(&mut stack, names.unwrap_or_default());
    while let Some((name, exit)) = stack.pop() {
        if done.contains(&name) {
            continue;
        }
        let Some((entry, parents)) = lookup(&name) else {
            continue;
        };
        if exit {
            active.remove(&name);
            done.insert(name.clone());
            chain.push((name, entry));
        } else {
            if !active.insert(name.clone()) {
                return Err(runtime_error(format!("cyclic region template {name}")));
            }
            stack.push((name, true));
            if let Some(parents) = parents {
                push(&mut stack, &parents);
            }
        }
    }
    Ok(chain)
}

fn apply_mixin(state: &mut LuaState, obj: Val, ctx: Val, mixin: Option<&str>) -> LuaResult<()> {
    let env = env_of(state, ctx);
    for key in mixin
        .unwrap_or_default()
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
    {
        let mix = resolve(state, env, key);
        if !mix.is_nil() {
            xml_op(state, "mixin", obj, &[mix])?;
        }
    }
    Ok(())
}

pub(super) fn region_texture(
    state: &mut LuaState,
    parent: u64,
    t: &TextureXml,
    kind: &str,
    ctx: Val,
) -> LuaResult<u64> {
    let chain = {
        let s = sim(state)?;
        region_chain(t.inherits.as_deref(), |n| {
            let r = s.templates.get_texture_template(n)?;
            Some((r.clone(), r.inherits.clone()))
        })?
    };
    let name = child_name(state, parent, t.name.as_ref());
    let (id, obj) = frame::allocate(state, kind, name, Some(parent))?;
    let scopes = registry_table_or_create(state, "region.texture");
    for (key, template) in chain {
        let scope = table_get(state, scopes, &key);
        apply_texture(state, id, obj, &template, scope)?;
    }
    apply_texture(state, id, obj, t, ctx)?;
    Ok(id)
}

fn texture_wrap(mode: Option<&str>, tile: Option<bool>) -> Option<TexWrapMode> {
    mode.map(TexWrapMode::from_wow_str).or_else(|| {
        tile.map(|repeat| {
            if repeat {
                TexWrapMode::Repeat
            } else {
                TexWrapMode::Clamp
            }
        })
    })
}

fn region_color(state: &LuaState, color: Option<&ColorXml>) -> LuaResult<Option<Color>> {
    match color {
        Some(color) => xml_color(state, color),
        None => Ok(None),
    }
}

fn apply_texture(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    t: &TextureXml,
    ctx: Val,
) -> LuaResult<()> {
    bind_parent(
        state,
        id,
        obj,
        t.parent_key.as_deref(),
        t.parent_array.as_deref(),
    )?;
    geometry(
        state,
        id,
        t.size.as_ref(),
        t.anchors.as_ref(),
        t.set_all_points.unwrap_or(false),
    )?;
    if let Some(block) = &t.key_values {
        keys(state, obj, block, ctx)?;
    }
    apply_mixin(state, obj, ctx, t.mixin.as_deref())?;
    let tint = region_color(state, t.color.as_ref())?;
    let gradient = if let Some(g) = &t.gradient {
        let min = region_color(state, g.min_color.as_ref())?.unwrap_or(Color::new(1., 1., 1., 1.));
        let max = region_color(state, g.max_color.as_ref())?.unwrap_or(Color::new(1., 1., 1., 1.));
        let vertical = g
            .orientation
            .as_deref()
            .is_some_and(|o| o.eq_ignore_ascii_case("VERTICAL"));
        Some(crate::widget::Gradient {
            vertical,
            min_color: min,
            max_color: max,
        })
    } else {
        None
    };
    {
        let mut s = sim_mut(state)?;
        if let Some(v) = &t.atlas {
            let applied = crate::lua_api::frame::properties::apply_atlas_to_frame(
                &mut s,
                id,
                v,
                t.use_atlas_size.unwrap_or(false),
            );
            if !applied && let Some(f) = s.widgets.get_mut(id) {
                f.atlas = Some(v.clone());
            }
        }
        let f = s.widgets.get_mut(id).unwrap();
        if let Some(v) = &t.file {
            f.texture = Some(v.clone());
        }
        if let Some(v) = t.hidden {
            f.visible = !v;
        }
        f.alpha = t.alpha.unwrap_or(f.alpha);
        f.line_thickness = t.thickness.unwrap_or(f.line_thickness);
        if let Some(wrap) = texture_wrap(t.h_wrap_mode.as_deref(), t.horiz_tile) {
            f.wrap_h = wrap;
            f.horiz_tile = wrap == TexWrapMode::Repeat;
        }
        if let Some(wrap) = texture_wrap(t.v_wrap_mode.as_deref(), t.vert_tile) {
            f.wrap_v = wrap;
            f.vert_tile = wrap == TexWrapMode::Repeat;
        }
        if let Some(mode) = t.effective_blend_mode() {
            f.blend_mode = crate::widget::BlendMode::from_token(mode);
        }
        if let Some(tc) = &t.tex_coords {
            if let Some(rect) = &tc.rect {
                let l = rect.ul_x.unwrap_or(0.);
                let r = rect.ur_x.unwrap_or(1.);
                let top = rect.ul_y.unwrap_or(0.);
                let b = rect.ll_y.unwrap_or(1.);
                f.tex_coords = Some((l, r, top, b));
            } else {
                f.tex_coords = Some((
                    tc.left.unwrap_or(0.),
                    tc.right.unwrap_or(1.),
                    tc.top.unwrap_or(0.),
                    tc.bottom.unwrap_or(1.),
                ));
            }
        }
        if let Some(v) = tint {
            f.color_texture = Some(v);
        }
        if let Some(g) = gradient {
            f.gradient = Some(g);
        }
        if t.hidden.is_some() || t.alpha.is_some() {
            s.widgets.sync_property_subtree(id);
        }
    }
    if let Some(group) = &t.animations {
        for g in &group.animations {
            animations::group(state, id, g, ctx)?;
        }
    }
    if let Some(scripts) = &t.scripts {
        bind_scripts(state, obj, scripts, ctx)?;
    }
    Ok(())
}

pub(super) fn region_text(
    state: &mut LuaState,
    parent: u64,
    t: &FontStringXml,
    ctx: Val,
) -> LuaResult<u64> {
    let chain = {
        let s = sim(state)?;
        region_chain(t.inherits.as_deref(), |n| {
            let r = s.templates.get_font_string_template(n)?;
            Some((r.clone(), r.inherits.clone()))
        })?
    };
    let name = child_name(state, parent, t.name.as_ref());
    let (id, obj) = frame::allocate(state, "FontString", name, Some(parent))?;
    let scopes = registry_table_or_create(state, "region.font_string");
    for (key, template) in chain {
        let scope = table_get(state, scopes, &key);
        apply_text(state, id, obj, &template, scope)?;
    }
    apply_text(state, id, obj, t, ctx)?;
    Ok(id)
}

fn apply_text(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    t: &FontStringXml,
    ctx: Val,
) -> LuaResult<()> {
    bind_parent(
        state,
        id,
        obj,
        t.parent_key.as_deref(),
        t.parent_array.as_deref(),
    )?;
    geometry(
        state,
        id,
        t.size.first(),
        t.anchors.as_ref(),
        t.set_all_points.unwrap_or(false),
    )?;
    if let Some(block) = &t.key_values {
        keys(state, obj, block, ctx)?;
    }
    apply_mixin(state, obj, ctx, t.mixin.as_deref())?;
    let text = t
        .text
        .as_deref()
        .map(|s| localized_text(state, ctx, s))
        .transpose()?;
    let color = region_color(state, t.color.as_ref())?;
    {
        let mut s = sim_mut(state)?;
        let f = s.widgets.get_mut(id).unwrap();
        if let Some(v) = text {
            f.text = Some(v);
        }
        if let Some(v) = &t.font {
            f.font = Some(v.clone());
        }
        f.font_size = t
            .font_height
            .as_ref()
            .and_then(|h| h.value())
            .unwrap_or(f.font_size);
        f.alpha = t.alpha.unwrap_or(f.alpha);
        if let Some(v) = t.hidden {
            f.visible = !v;
        }
        f.text_color = color.unwrap_or(f.text_color);
        if let Some(v) = &t.justify_h {
            f.justify_h = TextJustify::from_wow_str(v);
        }
        if let Some(v) = &t.justify_v {
            f.justify_v = TextJustify::from_wow_str(v);
        }
        f.max_lines = t.max_lines.unwrap_or(f.max_lines);
        f.word_wrap = t.word_wrap.unwrap_or(f.word_wrap);
        f.text_line_spacing = t.spacing.unwrap_or(f.text_line_spacing);
        f.font_string_smooth_scaling = t.smooth_scaling.unwrap_or(f.font_string_smooth_scaling);
        if t.hidden.is_some() || t.alpha.is_some() {
            s.widgets.sync_property_subtree(id);
        }
    }
    if let Some(group) = &t.animations {
        for g in &group.animations {
            animations::group(state, id, g, ctx)?;
        }
    }
    if let Some(scripts) = &t.scripts {
        bind_scripts(state, obj, scripts, ctx)?;
    }
    Ok(())
}
