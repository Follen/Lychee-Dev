// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/missing_surface/small_probes, GPL-3.0-only).
use crate::{
    bridge::IntoStack,
    lua_api::{
        methods::{create_table, frame_ref, table_set_num},
        sim,
    },
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_System", &[("GetFrameStack", get_frame_stack)])
}

fn get_frame_stack(state: &mut LuaState) -> LuaResult<u32> {
    let hovered = sim(state)?.hovered_frame();
    let array = create_table(state);
    if let (Some(id), Val::Table(t)) = (hovered, array) {
        let frame = frame_ref(state, id)?;
        table_set_num(state, t, 1., frame);
    }
    array.into_stack(state)
}
