// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_lore_text.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::c_api::set_table_array;
use crate::lua_api::frame::event;
use crate::lua_api::methods::{create_string, create_table};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug)]
pub struct LoreTextEntry {
    pub text: String,
    pub is_header: bool,
}

fn request_lore(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let entries = sim(state)?.gameplay.campaign_lore.get(&id).cloned();
    let entries = some_or_return!(entries, Ok(0));
    let rows = build_lore_rows(state, entries);
    event(
        state,
        "LORE_TEXT_UPDATED_CAMPAIGN",
        &[Val::Num(id.into()), rows],
    )?;
    Ok(0)
}

fn build_lore_rows(state: &mut LuaState, entries: Vec<LoreTextEntry>) -> Val {
    let rows = create_table(state);
    for (index, entry) in entries.into_iter().enumerate() {
        let row = lua_obj!(state, {
            "text" => create_string(state, &entry.text),
            "isHeader" => Val::Bool(entry.is_header),
        });
        set_table_array(state, rows, index as i64 + 1, row);
    }
    rows
}
c_ns_fns! { install, "C_LoreText";
    "RequestLoreTextForCampaignID" => request_lore,
}
