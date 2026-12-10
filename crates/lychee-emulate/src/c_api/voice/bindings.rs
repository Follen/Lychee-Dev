// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
use crate::{
    bridge::stack_val,
    lua_api::{
        methods::{create_string, create_table, table_set_num, val_to_string},
        sim, sim_mut,
    },
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_VoiceChat",
        &[
            ("GetPushToTalkBinding", get_binding),
            ("SetPushToTalkBinding", set_binding),
        ],
    )
}
fn get_binding(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let chord = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), "VoicePushToTalkKeybind");
    drop(s);
    let Some(chord) = chord.filter(|chord| !chord.is_empty()) else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = create_table(state);
    state.push(table);
    for (index, key) in chord.split('-').enumerate() {
        let value = create_string(state, key);
        let Val::Table(t) = table else { unreachable!() };
        table_set_num(state, t, (index + 1) as f64, value);
    }
    Ok(1)
}

fn set_binding(state: &mut LuaState) -> LuaResult<u32> {
    let keys = read_keys(state)?;
    let chord = keys.join("-");
    let mut s = sim_mut(state)?;
    let crate::SimState { world, cvars, .. } = &mut *s;
    cvars.set(world, "VoicePushToTalkKeybind", chord);
    Ok(0)
}

fn read_keys(state: &LuaState) -> LuaResult<Vec<String>> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Table(reference) = value else {
        return Err(runtime_error("SetPushToTalkBinding requires a key array"));
    };
    lychee_lua_vm::table_security::check_table_access(
        state,
        reference,
        None,
        lychee_lua_vm::table_security::TableAccess::Index,
    )?;
    let table = state
        .gc
        .tables
        .get(reference)
        .ok_or_else(|| runtime_error("key array collected"))?;
    let len = table.len(&state.gc.string_arena);
    (1..=len)
        .map(|index| {
            let value = table.get_int(index as i64);
            match value {
                Val::Str(_) => {
                    val_to_string(state, value).ok_or_else(|| runtime_error("invalid binding key"))
                }
                _ => Err(runtime_error("binding keys must be strings")),
            }
        })
        .collect()
}
