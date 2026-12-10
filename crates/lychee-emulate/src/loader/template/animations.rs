// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/xml_frame.rs, GPL-3.0-only).
use super::*;
use crate::lua_api::animation::LoopType;

pub(super) fn group(
    state: &mut LuaState,
    owner: u64,
    xml: &AnimationGroupXml,
    ctx: Val,
) -> LuaResult<()> {
    let (id, obj) = frame::allocate(
        state,
        "AnimationGroup",
        child_name(state, owner, xml.name.as_ref()),
        Some(owner),
    )?;
    bind_parent(
        state,
        id,
        obj,
        xml.parent_key.as_deref(),
        xml.parent_array.as_deref(),
    )?;
    let mut active = Vec::new();
    apply_group(state, id, obj, xml, ctx, &mut active)
}
fn apply_group(
    state: &mut LuaState,
    id: u64,
    obj: Val,
    xml: &AnimationGroupXml,
    ctx: Val,
    active: &mut Vec<String>,
) -> LuaResult<()> {
    for name in xml
        .inherits
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if active.len() >= 64 || active.iter().any(|n| n == name) {
            return Err(runtime_error("cyclic animation group template"));
        }
        let parent = sim(state)?
            .templates
            .get_anim_group_template(name)
            .cloned()
            .ok_or_else(|| runtime_error(format!("unknown animation group template {name}")))?;
        active.push(name.to_owned());
        apply_group(state, id, obj, &parent, ctx, active)?;
        active.pop();
    }
    {
        let mut s = sim_mut(state)?;
        let g = s.animation_groups.get_mut(&id).unwrap();
        if let Some(looping) = &xml.looping {
            g.looping = LoopType::parse(looping);
        }
        if let Some(final_alpha) = xml.set_to_final_alpha {
            g.set_to_final_alpha = final_alpha;
        }
    }
    if let Some(mixin) = &xml.mixin {
        let env = env_of(state, ctx);
        let m = resolve(state, env, mixin);
        if !m.is_nil() {
            xml_op(state, "mixin", obj, &[m])?;
        }
    }
    for element in &xml.elements {
        use AnimationElement::*;
        let (kind, a) = match element {
            Animation(a) => ("Animation", a),
            Alpha(a) => ("Alpha", a),
            Translation(a) => ("Translation", a),
            Scale(a) => ("Scale", a),
            Rotation(a) => ("Rotation", a),
            LineTranslation(a) => ("LineTranslation", a),
            LineScale(a) => ("LineScale", a),
            FlipBook(a) => ("FlipBook", a),
            TextureCoordTranslation(a) => ("TextureCoordTranslation", a),
            RadialProgress(a) => ("RadialProgress", a),
            VertexColor(a) => ("VertexColor", a),
            Path(a) => ("Path", a),
            Scripts(s) => {
                bind_scripts(state, obj, s, ctx)?;
                continue;
            }
            KeyValues(k) => {
                keys(state, obj, k, ctx)?;
                continue;
            }
            Unknown => continue,
        };
        let (i, animation) = frame::allocate(
            state,
            kind,
            child_name(state, id, a.name.as_ref()),
            Some(id),
        )?;
        bind_parent(state, i, animation, a.parent_key.as_deref(), None)?;
        let chain = sim(state)?
            .templates
            .resolve_animation_templates(a.inherits.as_deref().unwrap_or(""))
            .map_err(runtime_error)?;
        for xml in chain.iter().chain(std::iter::once(a)) {
            let rgba = |c: &ColorXml| {
                regions::xml_color(state, c)
                    .map(|c| c.map(|v| [v.r.into(), v.g.into(), v.b.into(), v.a.into()]))
            };
            let start = xml.start_color.as_ref().map(rgba).transpose()?.flatten();
            let end = xml.end_color.as_ref().map(rgba).transpose()?.flatten();
            let mut s = sim_mut(state)?;
            let (group, index) = s.anim_frame_to_anim[&i];
            let anim = &mut s.animation_groups.get_mut(&group).unwrap().animations[index];
            if let Some(v) = xml.order {
                anim.order = v;
            }
            if let Some(v) = &xml.child_key {
                anim.child_key = Some(v.clone());
            }
            for (field, val) in [
                (&mut anim.duration, xml.duration),
                (&mut anim.start_delay, xml.start_delay),
                (&mut anim.end_delay, xml.end_delay),
                (&mut anim.from_alpha, xml.from_alpha),
                (&mut anim.to_alpha, xml.to_alpha),
                (&mut anim.from_percent, xml.from_percent),
                (&mut anim.to_percent, xml.to_percent),
            ] {
                if let Some(v) = val {
                    if !v.is_finite() {
                        return Err(runtime_error("invalid animation value"));
                    }
                    *field = f64::from(v.max(0.));
                }
            }
            if let Some(start) = start {
                anim.start_color = start;
            }
            if let Some(end) = end {
                anim.end_color = end;
            }
            if let Some(degrees) = xml.degrees {
                if !degrees.is_finite() {
                    return Err(runtime_error("invalid animation value"));
                }
                anim.rotation_degrees = f64::from(degrees);
            } else if let Some(radians) = xml.radians {
                if !radians.is_finite() {
                    return Err(runtime_error("invalid animation value"));
                }
                anim.rotation_degrees = f64::from(radians).to_degrees();
            }
            for (pair, x, y) in [
                (
                    &mut anim.translation_offset,
                    xml.offset_x.or(xml.offset_u),
                    xml.offset_y.or(xml.offset_v),
                ),
                (&mut anim.scale, xml.scale_x, xml.scale_y),
                (&mut anim.scale_from, xml.from_scale_x, xml.from_scale_y),
                (&mut anim.scale_to, xml.to_scale_x, xml.to_scale_y),
            ] {
                if let Some(x) = x {
                    pair[0] = f64::from(x);
                }
                if let Some(y) = y {
                    pair[1] = f64::from(y);
                }
            }
            if let Some(n) = xml.flip_book_rows {
                anim.flipbook_rows = n;
            }
            if let Some(n) = xml.flip_book_columns {
                anim.flipbook_columns = n;
            }
            if let Some(n) = xml.flip_book_frames {
                anim.flipbook_frames = n;
            }
            if let Some(ref v) = xml.curve {
                anim.curve.clone_from(v);
            }
            if let Some(origin) = &xml.origin {
                if let Some(p) = &origin.point {
                    anim.origin_point.clone_from(p);
                }
                anim.origin_offset = [
                    origin.x.unwrap_or_default().into(),
                    origin.y.unwrap_or_default().into(),
                ];
            }
            if let Some(smooth) = &xml.smoothing {
                anim.smoothing.clone_from(smooth);
            }
            drop(s);
            if let Some(controls) = &xml.control_points {
                for (n, control) in controls.points.iter().enumerate() {
                    let (cid, _) = frame::allocate(
                        state,
                        "ControlPoint",
                        child_name(state, i, control.name.as_ref()),
                        Some(i),
                    )?;
                    let mut s = sim_mut(state)?;
                    if let Some(point) = s
                        .animation_groups
                        .get_mut(&group)
                        .and_then(|g| g.animations.get_mut(index))
                        .and_then(|anim| anim.control_points.iter_mut().find(|p| p.frame_id == cid))
                    {
                        point.order = n as u32 + 1;
                        point.offset = [
                            control.offset_x.unwrap_or_default().into(),
                            control.offset_y.unwrap_or_default().into(),
                        ];
                    }
                }
            }
            if let Some(k) = &xml.key_values {
                keys(state, animation, k, ctx)?;
            }
            if let Some(sc) = &xml.scripts {
                bind_scripts(state, animation, sc, ctx)?;
            }
        }
    }
    Ok(())
}
