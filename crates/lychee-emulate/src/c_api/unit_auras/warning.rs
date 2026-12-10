// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (private_aura_anchors/warning, GPL-3.0-only).
use crate::{
    bridge::stack_val,
    loader::template::call_widget_method,
    lua_api::{frame, methods::*, sim, sim_mut},
    widget::{Anchor, AnchorPoint, WidgetType},
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, table_security, vm::state::LuaState};

fn frame_id(state: &LuaState, value: Val) -> LuaResult<u64> {
    let id = extract_frame_id(state, value)
        .ok_or_else(|| runtime_error("expected a warning anchor frame"))?;
    if sim(state)?.widgets.get(id).is_none() {
        return Err(runtime_error("invalid warning anchor frame"));
    }
    Ok(id)
}
fn binding(state: &mut LuaState, value: Val) -> LuaResult<Anchor> {
    let read_point = |s: &mut LuaState, key| {
        let field = table_get_static(s, value, key);
        val_to_string(s, field)
            .and_then(|p| AnchorPoint::from_str(&p))
            .ok_or_else(|| runtime_error("expected anchor point"))
    };
    let read_number = |s: &mut LuaState, key| {
        let v = table_get_static(s, value, key);
        let v = table_security::unwrap_secret(s, v)?;
        v.as_number()
            .filter(|n| n.is_finite())
            .map(|n| n as f32)
            .ok_or_else(|| runtime_error("expected anchor offset"))
    };
    let point = read_point(state, "point")?;
    let relative_point = read_point(state, "relativePoint")?;
    let relative = table_get_static(state, value, "relativeTo");
    let id = frame_id(state, relative)?;
    Ok(Anchor {
        x_offset: read_number(state, "offsetX")?,
        y_offset: read_number(state, "offsetY")?,
        ..Anchor::from_relative_id(point, Some(id as usize), relative_point)
    })
}
pub(super) fn set_anchor(state: &mut LuaState) -> LuaResult<u32> {
    let parent = frame_id(state, stack_val(state, 1))?;
    let valid = sim(state)?.widgets.get(parent).is_some_and(|f| {
        !matches!(
            f.widget_type,
            WidgetType::Texture | WidgetType::FontString | WidgetType::Line
        )
    });
    if !valid {
        return Err(runtime_error("warning parent must be a frame"));
    }
    let arg = table_security::unwrap_secret(state, stack_val(state, 2))?;
    let anchor = if arg.is_nil() {
        None
    } else {
        Some(binding(state, arg)?)
    };
    let warning = sim(state)?.gameplay.private_warning_frame;
    if let Some(id) = warning {
        let s = sim(state)?;
        let mut ancestor = Some(parent);
        while let Some(p) = ancestor {
            if p == id {
                return Err(runtime_error("warning parent cycle"));
            }
            ancestor = s.widgets.get(p).and_then(|f| f.parent_id);
        }
        if anchor
            .as_ref()
            .and_then(|a| a.relative_to_id)
            .is_some_and(|r| s.widgets.would_create_anchor_cycle(id, r as u64))
        {
            return Err(runtime_error("warning anchor cycle"));
        }
    }
    sim_mut(state)?.gameplay.private_warning_anchor = Some((parent, anchor.clone()));
    if let Some(id) = warning {
        apply(state, id, parent, anchor)?;
    }
    Ok(0)
}

pub(super) fn set_frame(state: &mut LuaState) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state) {
        return Ok(0);
    }
    let id = frame_id(state, stack_val(state, 1))?;
    let placement = sim(state)?.gameplay.private_warning_anchor.clone();
    if let Some((parent, anchor)) = placement {
        apply(state, id, parent, anchor)?;
    }
    sim_mut(state)?.gameplay.private_warning_frame = Some(id);
    Ok(0)
}
fn apply(state: &mut LuaState, id: u64, parent: u64, anchor: Option<Anchor>) -> LuaResult<()> {
    let obj = frame::reference(state, id);
    let parent = frame::reference(state, parent);
    call_widget_method(state, obj, "SetParent", &[parent])?;
    call_widget_method(state, obj, "ClearAllPoints", &[])?;
    if let Some(a) = anchor {
        let point = create_string(state, a.point.as_str());
        let rp = create_string(state, a.relative_point.as_str());
        let relative = frame::reference(state, a.relative_to_id.unwrap() as u64);
        call_widget_method(
            state,
            obj,
            "SetPoint",
            &[
                point,
                relative,
                rp,
                Val::Num(a.x_offset.into()),
                Val::Num(a.y_offset.into()),
            ],
        )?;
    }
    Ok(())
}
