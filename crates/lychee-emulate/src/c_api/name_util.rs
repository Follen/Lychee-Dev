// Adapted from Osso/wow-ui-sim@41075c91 (c_api/forever_tutorial_and_names.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::create_string;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

pub(super) const SURNAME_SEPARATOR: &str = " ";

pub(super) const LINK_SEPARATOR: &str = "-";

fn link_name(state: &mut LuaState) -> LuaResult<u32> {
    let full_name = String::from_stack(state, 1)?;
    let link_name = full_name.replacen(SURNAME_SEPARATOR, LINK_SEPARATOR, 1);
    let value = create_string(state, &link_name);
    state.push(value);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_NameUtil",
        &[("ReplaceSurnameSeparatorWithLinkSeparator", link_name)],
    )
}
