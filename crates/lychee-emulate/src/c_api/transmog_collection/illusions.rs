// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_collection/illusions.rs, GPL-3.0-only).
use super::illusion_info::write_illusion_fields;
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
fn read_category(state: &LuaState) -> LuaResult<Option<u32>> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    match value {
        Val::Nil => Ok(None),
        Val::Num(number) if is_category_number(number) => Ok(Some(number as u32)),
        _ => Err(lychee_lua_vm::runtime_error(
            "category requires nil or a finite unsigned 32-bit integer",
        )),
    }
}

fn is_category_number(number: f64) -> bool {
    let is_integer = number.is_finite() && number.fract() == 0.0;
    let in_range = (0.0..=u32::MAX as f64).contains(&number);
    is_integer && in_range
}

pub(super) fn get_illusions(state: &mut LuaState) -> LuaResult<u32> {
    let category = read_category(state)?;
    // Snapshot only selected primitive records; release the host borrow before VM allocation.
    let records: Vec<_> = borrow_state(state)?
        .gameplay
        .transmog
        .illusions
        .iter()
        .filter(|record| category.is_none_or(|category| record.category == category))
        .cloned()
        .collect();
    let array = create_table(state);
    state.push(array);
    let Val::Table(array_ref) = array else {
        unreachable!()
    };
    for (index, record) in records.iter().enumerate() {
        let row = create_table(state);
        // The stack-rooted array owns each row before field keys allocate.
        table_set_num(state, array_ref, (index + 1) as f64, row);
        write_illusion_fields(state, row, record);
    }
    Ok(1)
}
