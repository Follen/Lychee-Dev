use crate::c_api::source_family;
pub(crate) mod area_poi;
mod extended;
pub(super) mod highlights;
mod minimap;
mod navigation;
pub(crate) mod overlays;
pub(crate) mod super_track;
pub(crate) mod vignette;
// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::sim;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_FogOfWar", {
        "GetFogOfWarForMap" => sim_get!(|h, id: u32| match h.data_provider.map_fog_id(id) {
            DataLookup::Found { value, .. } => Some(value),
            _ => None,
        }),
        "GetFogOfWarInfo" => |s| {
            let id = u32::from_stack(s, 1)?;
            let row = match sim(s)?.data_provider.fog_info(id) {
                DataLookup::Found { value, .. } => {
                    serde_json::json!({"backgroundAtlas":value.background_atlas,"maskAtlas":value.mask_atlas,"maskScalar":value.mask_scalar})
                }
                DataLookup::NotFound => serde_json::json!({"maskScalar":1}),
                DataLookup::Unavailable { .. } | DataLookup::EncryptedRow { .. } => {
                    return Ok(0);
                }
            };
            json_to_lua_value(s, row).into_stack(s)
        },
    })?;
    area_poi::install(state)?;
    highlights::install(state)?;
    minimap::register(state)?;
    let family = source_family(state)?;
    if family.is_mainline_family() {
        navigation::register(state)?;
        vignette::install(state)?;
    }
    c_ns!(state, "C_MapExplorationInfo", { "GetExploredMapTextures" => get_explored_map_textures })?;
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        super_track::register(state)?;
    }
    c_ns!(state, "C_Map", {
        "GetFallbackWorldMapID" => sim_get!(unit_maps.get("player").copied()),
        "GetMapGroupID" => sim_get!(|h, map: u32| h
        .gameplay
        .map_groups
        .iter()
        .find_map(|(&id, rows)| rows.iter().any(|r| r.0 == map).then_some(id))),
        "GetMapGroupMembersInfo" => |s| {
            let id = u32::from_stack(s, 1)?;
            let h = sim(s)?;
            let v=h.gameplay.map_groups.get(&id).map(|rows|serde_json::Value::Array(rows.iter().map(|(map,floor,name)|serde_json::json!({"mapID":map,"relativeHeightIndex":floor,"name":name})).collect())).unwrap_or_default();
            drop(h);
            json_to_lua_value(s, v).into_stack(s)
        },
        "GetMapDisplayInfo" => |s| {
            let map = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
            let v = sim(s)?.gameplay.map_hide_icons.get(&map).copied();
            v.into_stack(s)
        },
        "GetMapArtBackgroundAtlas" => |s| {
            let map = u32::from_stack(s, 1)?;
            let has = matches!(sim(s)?.data_provider.map_art_id(map),DataLookup::Found{value,..} if value!=0);
            has.then_some("AdventureMap_TileBg").into_stack(s)
        },
        "MapHasArt" => sim_get!(|h, map: u32| {
            matches!(h.data_provider.map_art_id(map),DataLookup::Found{value,..} if value!=0)
        }),
        "RequestPreloadMap" => sim_set!(|h, map: u32| h.gameplay.preloaded_maps.insert(map)),
        "GetMapInfo" => get_map_info,
        "GetMapChildrenInfo" => get_children,
        "IsMapValidForNavBarDropdown" => |s| {
            let id = u32::from_stack(s, 1)?;
            let h = sim(s)?;
            let valid = match h.data_provider.map_info(id) {
                DataLookup::Found { value, .. } => {
                    let flags = value["flags"].as_u64().unwrap_or_default();
                    flags & 0x80000 == 0
                        && (flags & 0x8000 != 0
                            || matches!(value["mapType"].as_i64(), Some(2 | 3)))
                }
                _ => false,
            };
            drop(h);
            valid.into_stack(s)
        },
        "GetMapArtID" => map_art_id,
        "GetMapInfoAtPosition" => map_at_position,
        "GetMapArtLayers" => map_art_layers,
        "GetBestMapForUnit" => get_best_map_for_unit,
        "GetPlayerMapPosition" => |s| {
            use crate::lua_api::methods::{call_function_state, table_get_static};
            use lychee_lua_vm::Val;
            lua_args!(s; map: u32, token: String);
            let host = sim(s)?;
            let position = host.unit_map_positions.get(&(map, token)).copied();
            drop(host);
            let Some((x, y)) = position else { return Ok(0) };
            let factory = table_get_static(s, Val::Table(s.global), "CreateVector2D");
            call_function_state(s, factory, &[Val::Num(x), Val::Num(y)])?.into_stack(s)
        },
        "GetAreaInfo" => |s| {
            let id = u32::from_stack(s, 1)?;
            let name = match sim(s)?.data_provider.map_info(id) {
                DataLookup::Found { value, .. } => value
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                _ => None,
            };
            name.into_stack(s)
        },
        "GetMapWorldSize" => |s| (0.0_f64, 0.0_f64).into_stack(s),
        "GetMapRectOnMap" => |s| (0.0_f64, 1.0_f64, 0.0_f64, 1.0_f64).into_stack(s),
        "HasUserWaypoint" => sim_get!(gameplay.user_waypoint.is_some()),
        "GetUserWaypoint" => |s| {
            use crate::lua_api::methods::{call_function_state, table_get_static, table_set};
            use lychee_lua_vm::Val;
            let wp = sim(s)?.gameplay.user_waypoint;
            let Some((map_id, x, y)) = wp else {
                return Ok(0);
            };
            let factory = table_get_static(s, Val::Table(s.global), "CreateVector2D");
            let pos = if factory.is_nil() {
                lua_obj!(s, { "x" => x, "y" => y })
            } else {
                call_function_state(s, factory, &[Val::Num(x), Val::Num(y)])?
            };
            let out = lua_obj!(s, { "uiMapID" => map_id });
            table_set(s, out, "position", pos);
            out.into_stack(s)
        },
        "CanSetUserWaypointOnMap" => sim_get!(|h, map: u32| {
            matches!(h.data_provider.map_info(map), DataLookup::Found { .. })
        }),
    })?;
    extended::install(state)?;
    Ok(())
}
fn get_explored_map_textures(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let rows = s
        .gameplay
        .map_textures
        .get(&u32::from_stack(state, 1)?)
        .cloned()
        .unwrap_or_default();
    drop(s);
    json_to_lua_value(state, serde_json::Value::Array(rows)).into_stack(state)
}

fn get_map_info(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let lookup = data.map_info(u32::from_stack(state, 1)?);
    drop(s);
    if let DataLookup::Found { value, .. } = lookup {
        return json_to_lua_value(state, value).into_stack(state);
    }
    Ok(0)
}

fn get_best_map_for_unit(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let id = s.unit_maps.get(&key).copied();
    drop(s);
    id.into_stack(state)
}

fn map_art_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let s = sim(state)?;
    let value = match s.data_provider.map_art_id(id) {
        DataLookup::Found { value, .. } => Some(value),
        DataLookup::NotFound
            if matches!(s.data_provider.map_info(id), DataLookup::Found { .. }) =>
        {
            Some(0)
        }
        _ => None,
    };
    drop(s);
    if let Some(value) = value {
        value.into_stack(state)
    } else {
        Ok(0)
    }
}
fn map_art_layers(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?;
    let s = sim(state)?;
    let id = some_or_return!(id.or_else(|| s.unit_maps.get("player").copied()), Ok(0));
    let DataLookup::Found { value: art, .. } = s.data_provider.map_art_id(id) else {
        return Ok(0);
    };
    let layers = s.data_provider.map_art_layers(art);
    drop(s);
    if let DataLookup::Found { value, .. } = layers {
        json_to_lua_value(state, value).into_stack(state)
    } else {
        Ok(0)
    }
}

fn map_at_position(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; id: u32, x: f64, y: f64);
    let s = sim(state)?;
    let child = some_or_return!(
        s.gameplay.map_children.get(&id).and_then(|rows| {
            rows.iter()
                .find(|r| (r.left..=r.right).contains(&x) && (r.top..=r.bottom).contains(&y))
        }),
        Ok(0)
    );
    let lookup = s.data_provider.map_info(child.id);
    drop(s);
    if let DataLookup::Found { value, .. } = lookup {
        json_to_lua_value(state, value).into_stack(state)
    } else {
        Ok(0)
    }
}

fn get_children(s: &mut LuaState) -> LuaResult<u32> {
    lua_args!(s; parent: u32, kind: Option<i32>);
    let all = Option::<bool>::from_stack(s, 3)?.unwrap_or(false);
    let h = sim(s)?;
    let data = &*h.data_provider;
    if !matches!(data.map_info(parent), DataLookup::Found { .. })
        && !h.gameplay.map_children.contains_key(&parent)
    {
        return Ok(0);
    }
    let mut seen = std::collections::BTreeSet::from([parent]);
    let mut pending = std::collections::VecDeque::from([parent]);
    let mut out = Vec::new();
    while let Some(map) = pending.pop_front() {
        let children = data.map_children(map).into_iter().chain(
            h.gameplay
                .map_children
                .get(&map)
                .into_iter()
                .flatten()
                .map(|rect| rect.id),
        );
        for child in children {
            if !seen.insert(child) {
                continue;
            }
            if all {
                pending.push_back(child);
            }
            if let DataLookup::Found { value, .. } = data.map_info(child)
                && kind.is_none_or(|k| value["mapType"].as_i64() == Some(i64::from(k)))
            {
                out.push(value);
            }
        }
    }
    drop(h);
    json_to_lua_value(s, serde_json::Value::Array(out)).into_stack(s)
}
