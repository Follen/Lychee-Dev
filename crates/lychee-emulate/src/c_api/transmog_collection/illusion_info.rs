// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_collection/illusion_info.rs, GPL-3.0-only).
/// Explicit host-supplied illusion row; no native catalog or category mapping.
#[derive(Debug, Clone, PartialEq)]
pub struct IllusionInfo {
    /// TransmogCollectionType selector input; not a returned record field.
    pub category: u32,
    /// Documented nonnullable TransmogIllusionInfo.visualID (number).
    pub visual_id: u32,
    /// Documented nonnullable TransmogIllusionInfo.sourceID (number).
    pub source_id: u32,
    /// Documented nonnullable TransmogIllusionInfo.icon (fileID).
    pub icon: u32,
    /// Documented nonnullable TransmogIllusionInfo.isCollected (bool).
    pub is_collected: bool,
    /// Documented nonnullable TransmogIllusionInfo.isUsable (bool).
    pub is_usable: bool,
    /// Documented nonnullable TransmogIllusionInfo.isHideVisual (bool).
    pub is_hide_visual: bool,
}

pub(crate) fn write_illusion_fields(
    state: &mut lychee_lua_vm::vm::state::LuaState,
    row: lychee_lua_vm::Val,
    record: &IllusionInfo,
) {
    use crate::lua_api::methods::table_set;
    use lychee_lua_vm::Val;
    for (key, value) in [
        ("visualID", record.visual_id),
        ("sourceID", record.source_id),
        ("icon", record.icon),
    ] {
        table_set(state, row, key, Val::Num(f64::from(value)));
    }
    for (key, value) in [
        ("isCollected", record.is_collected),
        ("isUsable", record.is_usable),
        ("isHideVisual", record.is_hide_visual),
    ] {
        table_set(state, row, key, Val::Bool(value));
    }
}
