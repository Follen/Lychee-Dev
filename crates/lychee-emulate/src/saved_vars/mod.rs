// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/saved_variables.rs, GPL-3.0-only).
mod parse;
mod serialize;
use crate::lua_api::methods::{table_get, table_set};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use std::collections::BTreeMap;

/// Account and character images belong to this emulated session.
#[derive(Default)]
pub struct SavedVariables {
    images: BTreeMap<(String, bool), String>,
}

impl SavedVariables {
    pub fn import(&mut self, addon: &str, character: bool, source: String) {
        self.images
            .insert((addon.to_ascii_lowercase(), character), source);
    }

    pub fn image(&self, addon: &str, character: bool) -> Option<&str> {
        self.images
            .get(&(addon.to_ascii_lowercase(), character))
            .map(String::as_str)
    }

    pub(crate) fn restore(
        state: &mut LuaState,
        source: &str,
        declared: &[String],
    ) -> LuaResult<()> {
        let assignments = parse::parse_saved_variables_file_with_cache(state, source, None)
            .map_err(|e| runtime_error(&e))?;
        let globals = Val::Table(state.global);
        for (name, value) in assignments {
            if declared.contains(&name)
                && !matches!(
                    name.as_str(),
                    "A_Admin" | "secretwrap" | "secretunwrap" | "_G"
                )
            {
                table_set(state, globals, &name, value);
            }
        }
        Ok(())
    }

    pub(crate) fn encode(state: &mut LuaState, names: &[String]) -> LuaResult<String> {
        let mut image = String::new();
        for name in names {
            let value = table_get(state, Val::Table(state.global), name);
            serialize::serialize_assignment(&mut image, state, name, value)
                .map_err(|e| runtime_error(&e))?;
        }
        Ok(image)
    }
}
