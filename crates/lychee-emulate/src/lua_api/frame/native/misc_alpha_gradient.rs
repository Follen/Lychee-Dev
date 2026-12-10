// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/alpha_gradient.rs, GPL-3.0-only).
use super::*;

pub(super) fn has_alpha_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.alpha_gradient.is_some())
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn get_alpha_gradient(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let gradient = borrow_state(state)?
        .widgets
        .get(id)
        .and_then(|frame| frame.alpha_gradient.as_deref().copied());
    let (start, length) = gradient
        .map(|gradient| (gradient.start, gradient.length))
        .unwrap_or((0.0, 0.0));
    state.push(Val::Num(start as f64));
    state.push(Val::Num(length as f64));
    Ok(2)
}

pub(super) fn clear(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if let Some(f) = borrow_state_mut(state)?.widgets.get_mut_visual(id) {
        f.alpha_gradient = None
    }
    Ok(0)
}
pub(super) fn set(state: &mut LuaState) -> LuaResult<u32> {
    use crate::c_api::string_encoding::hyperlinks::{StripHyperlinksOptions, strip_hyperlinks};
    let id = frame_id_from_stack(state, 1)?;
    let start = match stack_val(state, 2) {
        Val::Num(v) => v as f32,
        _ => 0.,
    };
    let length = match stack_val(state, 3) {
        Val::Num(v) => v as f32,
        point @ Val::Table(_) => match table_get(state, point, "y") {
            Val::Num(v) => v as f32,
            _ => 1.,
        },
        _ => 1.,
    };
    let mut host = borrow_state_mut(state)?;
    let mut continuing = true;
    if let Some(f) = host.widgets.get_mut_visual(id) {
        if f.widget_type == crate::widget::WidgetType::FontString {
            let text = strip_hyperlinks(
                f.text.as_deref().unwrap_or_default(),
                &StripHyperlinksOptions {
                    maintain_brackets: true,
                    ..Default::default()
                },
            );
            continuing = start < text.chars().count() as f32;
        }
        f.alpha_gradient = Some(Box::new(crate::widget::AlphaGradient {
            start,
            length: length.max(0.),
        }));
    }
    drop(host);
    continuing.into_stack(state)
}
