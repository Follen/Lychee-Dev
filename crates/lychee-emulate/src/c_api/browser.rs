// Adapted from Osso/wow-ui-sim@41075c91 (c_api/permanent_shims/c_browser.rs, GPL-3.0-only).
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

fn close_fullscreen_browser(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Browser",
        &[("CloseFullscreenBrowser", close_fullscreen_browser)],
    )
}
