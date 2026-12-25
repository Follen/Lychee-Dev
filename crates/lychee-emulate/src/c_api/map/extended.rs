use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{
    call_function_state, create_table, table_get, table_get_static, table_set,
};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let family = sim(state)?.profile.source_family;
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;

    c_ns!(state, "C_Map", {
        "GetMapArtHelpTextPosition" => |s| {
            let _id = Option::<u32>::from_stack(s, 1)?;
            0_u32.into_stack(s)
        },
        "GetMapArtLayerTextures" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let _layer = Option::<u32>::from_stack(s, 2)?.unwrap_or(1);
            let rows = sim(s)?
                .gameplay
                .map_textures
                .get(&id)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetMapBannersForMap" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let rows = sim(s)?
                .gameplay
                .map_banners
                .get(&id)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetMapLevels" => |s| {
            let _id = Option::<u32>::from_stack(s, 1)?;
            (0_u32, 0_u32, 0_u32, 0_u32).into_stack(s)
        },
        "GetMapLinksForMap" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let rows = sim(s)?
                .gameplay
                .map_links
                .get(&id)
                .cloned()
                .unwrap_or_default();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetMapPosFromWorldPos" => get_map_pos_from_world_pos,
        "GetWorldPosFromMapPos" => get_world_pos_from_map_pos,
    })?;

    if !is_modern {
        c_ns!(state, "C_Map", {
            "GetBountySetIDForMap" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let set_id = sim(s)?
                    .gameplay
                    .map_bounty_sets
                    .get(&id)
                    .copied()
                    .unwrap_or(0);
                set_id.into_stack(s)
            },
        })?;
    }

    if is_modern {
        c_ns!(state, "C_Map", {
            "SetUserWaypoint" => set_user_waypoint,
            "ClearUserWaypoint" => clear_user_waypoint,
            "GetUserWaypointHyperlink" => get_user_waypoint_hyperlink,
            "GetUserWaypointFromHyperlink" => get_user_waypoint_from_hyperlink,
            "GetUserWaypointPositionForMap" => get_user_waypoint_position_for_map,
            "CloseWorldMapInteraction" => |s| {
                sim_mut(s)?.gameplay.open_world_map_id = None;
                Ok(0)
            },
            "OpenWorldMap" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?;
                if sim(s)?.world.in_combat {
                    return Ok(0);
                }
                sim_mut(s)?.gameplay.open_world_map_id = id;
                crate::lua_api::frame::event(s, "WORLD_MAP_OPEN", &[])?;
                Ok(0)
            },
            "GetBountySetMaps" => |s| {
                let set_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let maps: Vec<u32> = sim(s)?
                    .gameplay
                    .map_bounty_sets
                    .iter()
                    .filter_map(|(&m, &sid)| (sid == set_id).then_some(m))
                    .collect();
                json_to_lua_value(s, serde_json::json!(maps)).into_stack(s)
            },
            "GetMapArtZoneTextPosition" => |s| {
                let _id = Option::<u32>::from_stack(s, 1)?;
                0_u32.into_stack(s)
            },
            "GetMapHighlightPulseInfo" => |_| Ok(0),
            "IsCityMap" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let is_city = match sim(s)?.data_provider.map_info(id) {
                    DataLookup::Found { value, .. } => {
                        let flags = value["flags"].as_u64().unwrap_or(0);
                        flags & 0x4000 != 0
                            || matches!(id, 84 | 85 | 87 | 88 | 89 | 103 | 110 | 111 | 125 | 627 | 1161 | 1165 | 1670 | 2112 | 2339)
                    }
                    _ => matches!(id, 84 | 85 | 87 | 88 | 89 | 103 | 110 | 111 | 125 | 627 | 1161 | 1165 | 1670 | 2112 | 2339),
                };
                is_city.into_stack(s)
            },
        })?;
    }

    Ok(())
}

fn make_vector2d(state: &mut LuaState, x: f64, y: f64) -> LuaResult<Val> {
    let factory = table_get_static(state, Val::Table(state.global), "CreateVector2D");
    if factory.is_nil() {
        Ok(lua_obj!(state, { "x" => x, "y" => y }))
    } else {
        call_function_state(state, factory, &[Val::Num(x), Val::Num(y)])
    }
}

fn read_vector2d(state: &mut LuaState, v: Val) -> Option<(f64, f64)> {
    if !matches!(v, Val::Table(_)) {
        return None;
    }
    let x = table_get(state, v, "x").as_number()?;
    let y = table_get(state, v, "y").as_number()?;
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

fn set_user_waypoint(state: &mut LuaState) -> LuaResult<u32> {
    let point = stack_val(state, 1);
    if !matches!(point, Val::Table(_)) {
        return false.into_stack(state);
    }
    let Some(map_id) = table_get(state, point, "uiMapID")
        .as_number()
        .filter(|n| n.is_finite() && *n > 0.0)
        .map(|n| n as u32)
    else {
        return false.into_stack(state);
    };
    let pos_val = table_get(state, point, "position");
    let Some((x, y)) = read_vector2d(state, pos_val) else {
        return false.into_stack(state);
    };
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return false.into_stack(state);
    }
    sim_mut(state)?.gameplay.user_waypoint = Some((map_id, x, y));
    crate::lua_api::frame::event(state, "USER_WAYPOINT_UPDATED", &[])?;
    true.into_stack(state)
}

fn clear_user_waypoint(state: &mut LuaState) -> LuaResult<u32> {
    let changed = {
        let mut h = sim_mut(state)?;
        let had = h.gameplay.user_waypoint.take().is_some();
        h.super_track.user_waypoint = false;
        had
    };
    if changed {
        crate::lua_api::frame::event(state, "USER_WAYPOINT_UPDATED", &[])?;
    }
    Ok(0)
}

fn get_user_waypoint_hyperlink(state: &mut LuaState) -> LuaResult<u32> {
    let wp = sim(state)?.gameplay.user_waypoint;
    let link = wp.map(|(map_id, x, y)| {
        let xi = (x.clamp(0.0, 1.0) * 10000.0).round() as u32;
        let yi = (y.clamp(0.0, 1.0) * 10000.0).round() as u32;
        format!("|cffffff00|Hworldmap:{map_id}:{xi}:{yi}|h[Map Pin]|h|r")
    });
    link.unwrap_or_default().into_stack(state)
}

fn get_user_waypoint_from_hyperlink(state: &mut LuaState) -> LuaResult<u32> {
    let raw = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    let Some(rest) = raw.split("worldmap:").nth(1) else {
        return Ok(0);
    };
    let body = rest.split('|').next().unwrap_or(rest);
    let mut parts = body.split(':');
    let Ok(map_id) = parts.next().unwrap_or("").parse::<u32>() else {
        return Ok(0);
    };
    let Ok(xi) = parts.next().unwrap_or("").parse::<u32>() else {
        return Ok(0);
    };
    let Ok(yi) = parts.next().unwrap_or("").parse::<u32>() else {
        return Ok(0);
    };
    let pos = make_vector2d(state, f64::from(xi) / 10000.0, f64::from(yi) / 10000.0)?;
    let out = create_table(state);
    table_set(state, out, "uiMapID", Val::Num(f64::from(map_id)));
    table_set(state, out, "position", pos);
    out.into_stack(state)
}

fn get_user_waypoint_position_for_map(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let wp = sim(state)?.gameplay.user_waypoint;
    let Some((wp_map, x, y)) = wp else {
        return Ok(0);
    };
    if wp_map != map_id {
        return Ok(0);
    }
    make_vector2d(state, x, y)?.into_stack(state)
}

fn get_map_pos_from_world_pos(state: &mut LuaState) -> LuaResult<u32> {
    let _continent_id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let world_pos = stack_val(state, 2);
    let override_map = Option::<u32>::from_stack(state, 3)?;
    let Some((wx, wy)) = read_vector2d(state, world_pos) else {
        return Ok(0);
    };
    let map_id = override_map
        .or_else(|| sim(state).ok()?.unit_maps.get("player").copied())
        .unwrap_or(0);
    if map_id == 0 {
        return Ok(0);
    }
    let nx = ((wx / 10000.0) + 0.5).clamp(0.0, 1.0);
    let ny = ((wy / 10000.0) + 0.5).clamp(0.0, 1.0);
    let pos = make_vector2d(state, nx, ny)?;
    (map_id, pos).into_stack(state)
}

fn get_world_pos_from_map_pos(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let map_pos = stack_val(state, 2);
    let Some((mx, my)) = read_vector2d(state, map_pos) else {
        return Ok(0);
    };
    if map_id == 0 {
        return Ok(0);
    }
    let wx = (mx - 0.5) * 10000.0;
    let wy = (my - 0.5) * 10000.0;
    let pos = make_vector2d(state, wx, wy)?;
    (0_u32, pos).into_stack(state)
}
