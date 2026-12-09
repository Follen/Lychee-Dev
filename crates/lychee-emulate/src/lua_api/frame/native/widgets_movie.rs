// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/movie.rs, GPL-3.0-only).
use super::*;

pub(super) fn enable_subtitles(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let enabled = match stack_val(state, 2) {
        Val::Bool(value) => value,
        value => {
            return Err(runtime_error(format!(
                "EnableSubtitles expected boolean at argument 2, got {}",
                value.type_name()
            )));
        }
    };
    let mut sim = borrow_state_mut(state)?;
    let frame = sim
        .widgets
        .get_mut(id)
        .ok_or_else(|| runtime_error("EnableSubtitles requires a MovieFrame"))?;
    if frame.object_type_name.as_deref() != Some("MovieFrame") {
        return Err(runtime_error("EnableSubtitles requires a MovieFrame"));
    }
    frame.movie_subtitles_enabled = enabled;
    Ok(0)
}
