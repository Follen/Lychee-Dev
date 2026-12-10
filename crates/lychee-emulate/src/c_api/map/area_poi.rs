// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_area_poi_info, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
#[derive(Debug, Clone)]
pub struct AreaPoiInfo {
    pub area_poi_id: i32,
    pub name: String,
    /// UI-map id the POI is bound to. `None` when the POI is only
    /// looked up by id (the `uiMapID` arg to `GetAreaPOIInfo` is
    /// nilable too, so both sides can be unbound).
    pub ui_map_id: Option<i32>,
    /// Normalized 0..=1 screen position on the map.
    pub position: (f64, f64),
    pub atlas_name: Option<String>,
    pub description: Option<String>,
    pub faction_id: Option<i32>,
    pub icon_widget_set: Option<i32>,
    pub linked_ui_map_id: Option<i32>,
    pub is_current_event: bool,
    pub should_glow: bool,
    /// Explicit suppression input; existing rows use inferred false initialization.
    pub is_suppressible: bool,
    /// Explicit locking input; the API documents a false default.
    pub is_locked: bool,
    /// Seconds remaining until the POI expires. Drives
    /// `GetAreaPOISecondsLeft`. `None` for permanent POIs.
    pub seconds_left: Option<i32>,
    pub hide_timer: Option<bool>,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_AreaPoiInfo",
        &[
            ("GetAreaPOIInfo", c_area_poi_info_get_area_poi_info),
            (
                "GetAreaPOISecondsLeft",
                c_area_poi_info_get_area_poi_seconds_left,
            ),
            ("GetAreaPOIForMap", c_area_poi_info_get_area_poi_for_map),
        ],
    )?;
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        crate::c_api::register_namespace(
            s,
            "C_AreaPoiInfo",
            &[("IsAreaPOITimed", |s| {
                let id = i32::from_stack(s, 1)?;
                let hidden = borrow_state(s)?
                    .gameplay
                    .area_pois
                    .get(&id)
                    .and_then(|r| r.hide_timer);
                (hidden.is_some(), hidden).into_stack(s)
            })],
        )?;
    }
    Ok(())
}
fn c_area_poi_info_get_area_poi_info(state: &mut LuaState) -> LuaResult<u32> {
    let ui_map_id = match stack_val(state, 1) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    };
    let area_poi_id = i32::from_stack(state, 2)?;

    let poi = {
        let sim = borrow_state(state)?;
        let Some(poi) = sim.gameplay.area_pois.get(&area_poi_id).cloned() else {
            return Ok(0);
        };
        if let (Some(requested), Some(owned)) = (ui_map_id, poi.ui_map_id)
            && requested != owned
        {
            return Ok(0);
        }
        poi
    };

    let table = push_area_poi_info_table(state, &poi)?;
    state.push(table);
    Ok(1)
}

fn c_area_poi_info_get_area_poi_seconds_left(state: &mut LuaState) -> LuaResult<u32> {
    let area_poi_id = i32::from_stack(state, 1)?;
    let seconds = borrow_state(state)?
        .gameplay
        .area_pois
        .get(&area_poi_id)
        .and_then(|p| p.seconds_left);
    let Some(seconds) = seconds else {
        return Ok(0);
    };
    state.push(Val::Num(seconds as f64));
    Ok(1)
}

fn c_area_poi_info_get_area_poi_for_map(state: &mut LuaState) -> LuaResult<u32> {
    let ui_map_id = i32::from_stack(state, 1)?;
    let mut area_poi_ids = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .area_pois
            .values()
            .filter(|poi| poi.ui_map_id == Some(ui_map_id))
            .map(|poi| poi.area_poi_id)
            .collect::<Vec<_>>()
    };
    area_poi_ids.sort_unstable();

    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        unreachable!("create_table must return table");
    };
    for (index, area_poi_id) in area_poi_ids.into_iter().enumerate() {
        table_set_num(
            state,
            table_ref,
            (index + 1) as f64,
            Val::Num(area_poi_id as f64),
        );
    }
    state.push(table);
    Ok(1)
}

fn push_area_poi_info_table(state: &mut LuaState, poi: &AreaPoiInfo) -> LuaResult<Val> {
    let t = create_table(state);
    state.push(t);
    let name = create_string(state, &poi.name);
    table_set_static(state, t, "name", name);
    let position = create_table(state);
    table_set_static(state, t, "position", position);
    table_set_static(state, position, "x", Val::Num(poi.position.0));
    table_set_static(state, position, "y", Val::Num(poi.position.1));
    let Val::Table(position_ref) = position else {
        unreachable!("create_table must return table");
    };
    table_set_rust_fn_static(state, position_ref, "GetXY", area_poi_position_get_xy)?;

    table_set_static(state, t, "areaPoiID", Val::Num(poi.area_poi_id as f64));
    push_optional_number(state, t, "uiMapID", poi.ui_map_id);
    table_set_static(state, t, "isCurrentEvent", Val::Bool(poi.is_current_event));
    table_set_static(state, t, "shouldGlow", Val::Bool(poi.should_glow));
    if borrow_state(state)?.profile.source_family == crate::SourceFamily::Mainline
        && borrow_state(state)?.profile.interface_version >= 120005
    {
        table_set_static(state, t, "isSuppressible", Val::Bool(poi.is_suppressible));
        table_set_static(state, t, "isLocked", Val::Bool(poi.is_locked));
    }
    table_set_static(state, t, "highlightVignettesOnHover", Val::Bool(false));
    table_set_static(state, t, "highlightWorldQuestsOnHover", Val::Bool(false));
    table_set_static(state, t, "isAlwaysOnFlightmap", Val::Bool(false));
    table_set_static(state, t, "isPrimaryMapForPOI", Val::Bool(true));

    push_optional_string(state, t, "atlasName", poi.atlas_name.as_deref());
    push_optional_string(state, t, "description", poi.description.as_deref());
    push_optional_string(state, t, "uiTextureKit", None);
    push_optional_number(state, t, "factionID", poi.faction_id);
    push_optional_number(state, t, "iconWidgetSet", poi.icon_widget_set);
    push_optional_number(state, t, "linkedUiMapID", poi.linked_ui_map_id);
    state.pop();
    Ok(t)
}

fn push_optional_string(state: &mut LuaState, t: Val, key: &str, value: Option<&str>) {
    match value {
        Some(s) => {
            let v = create_string(state, s);
            table_set(state, t, key, v);
        }
        None => table_set(state, t, key, Val::Nil),
    }
}

fn push_optional_number(state: &mut LuaState, t: Val, key: &str, value: Option<i32>) {
    match value {
        Some(n) => table_set(state, t, key, Val::Num(n as f64)),
        None => table_set(state, t, key, Val::Nil),
    }
}

fn area_poi_position_get_xy(state: &mut LuaState) -> LuaResult<u32> {
    let position = stack_val(state, 1);
    let x = match table_get(state, position, "x") {
        Val::Num(value) => value,
        _ => 0.0,
    };
    let y = match table_get(state, position, "y") {
        Val::Num(value) => value,
        _ => 0.0,
    };
    state.push(Val::Num(x));
    state.push(Val::Num(y));
    Ok(2)
}
