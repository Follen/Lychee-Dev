// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_unit_auras, GPL-3.0-only).
use super::*;
use lychee_lua_vm::{
    runtime_error,
    table_security::{TableAccess, check_table_access},
};
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct VisualAlert {
    #[serde(rename = "spellID")]
    pub spell: u32,
    #[serde(rename = "visualValue")]
    pub value: i32,
}
pub(super) fn get(s: &mut LuaState) -> LuaResult<u32> {
    let rows = sim(s)?.gameplay.group_buff_alerts.clone();
    json_to_lua_value(s, serde_json::json!(rows)).into_stack(s)
}
pub(super) fn set(s: &mut LuaState) -> LuaResult<u32> {
    let Val::Table(t) = stack_val(s, 1) else {
        return Err(runtime_error("expected visual alert array"));
    };
    check_table_access(s, t, None, TableAccess::Iterate)?;
    let table =
        s.gc.tables
            .get(t)
            .ok_or_else(|| runtime_error("missing visual alert array"))?;
    let rows = (1..=table.len(&s.gc.string_arena))
        .map(|i| {
            let row = crate::lua_api::encoding::lua_value_to_json(s, table.get_int(i as i64))
                .ok_or_else(|| runtime_error("invalid visual alert"))?;
            serde_json::from_value::<VisualAlert>(row).map_err(|e| runtime_error(e.to_string()))
        })
        .collect::<LuaResult<Vec<_>>>()?;
    let payload = json_to_lua_value(s, serde_json::json!(rows));
    crate::lua_api::sim_mut(s)?.gameplay.group_buff_alerts = rows;
    crate::lua_api::frame::event(s, "GROUP_BUFF_VISUAL_ALERTS_CHANGED", &[payload])?;
    Ok(0)
}
