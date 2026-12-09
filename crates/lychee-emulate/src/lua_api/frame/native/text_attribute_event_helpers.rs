// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/helpers.rs, GPL-3.0-only).
use super::*;

pub(super) fn val_to_f32(val: Val, default: f32) -> f32 {
    match val {
        Val::Num(n) => n as f32,
        _ => default,
    }
}
