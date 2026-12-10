// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/event_types.rs, GPL-3.0-only).
//! INFERRED (R88de): return supplied event-type display records in supplied order.
use crate::c_api::set_table_array;

use crate::lua_api::methods::{
    borrow_state, create_string, create_table, create_table_with_fields,
};

use crate::c_api::calendar::native as table_set_rust_fn_static;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CalendarEventTypeDisplayInfo {
    pub display_string: String,
    pub event_type: i32,
}

/// INFERRED Forever defaults from the five original CalendarEventTypeNames.
/// CalendarConstantsDocumentation.lua:128–140 declares the enum values.
pub(crate) fn default_event_types(
    family: crate::SourceFamily,
) -> Vec<CalendarEventTypeDisplayInfo> {
    if family != crate::SourceFamily::Forever {
        return Vec::new();
    }
    ["RAID", "DUNGEON", "PVP", "MEETING", "OTHER"]
        .into_iter()
        .enumerate()
        .map(|(index, label)| CalendarEventTypeDisplayInfo {
            display_string: format!("CALENDAR_TYPE_{label}"),
            event_type: index as i32,
        })
        .collect()
}

pub(crate) fn register(
    state: &mut LuaState,
    namespace: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>,
) -> LuaResult<()> {
    // Retail and Forever CalendarDocumentation.lua:329.
    table_set_rust_fn_static(state, namespace, "EventGetTypes", event_types)?;
    table_set_rust_fn_static(
        state,
        namespace,
        "EventGetTypesDisplayOrdered",
        event_types_display_ordered,
    )
}

fn event_types_display_ordered(state: &mut LuaState) -> LuaResult<u32> {
    let records = borrow_state(state)?.gameplay.calendar.event_types.clone();
    let result = create_table(state);
    for (index, record) in records.iter().enumerate() {
        let display_string = create_string(state, &record.display_string);
        let info = create_table_with_fields(
            state,
            &[
                ("displayString", display_string),
                ("eventType", Val::Num(f64::from(record.event_type))),
            ],
        );
        set_table_array(state, result, index as i64 + 1, info);
    }
    state.push(result);
    Ok(1)
}

fn event_types(state: &mut LuaState) -> LuaResult<u32> {
    let records = borrow_state(state)?.gameplay.calendar.event_types.clone();
    let result = create_table(state);
    for (index, record) in records.iter().enumerate() {
        let name = create_string(state, &record.display_string);
        set_table_array(state, result, index as i64 + 1, name);
    }
    state.push(result);
    Ok(1)
}
