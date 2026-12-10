// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_taxi_map.rs, globals/real/taxi_map, GPL-3.0-only).
use super::set_table_array;
use crate::{DataLookup, bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    for (name, handler) in [
        ("TakeTaxiNode", take_taxi_node as lychee_lua_vm::RustFn),
        ("CloseTaxiMap", close_taxi_map),
        ("NumTaxiNodes", num_taxi_nodes as lychee_lua_vm::RustFn),
        (
            "TaxiNodeGetType",
            taxi_node_get_type as lychee_lua_vm::RustFn,
        ),
        ("TaxiNodeName", taxi_node_name as lychee_lua_vm::RustFn),
        (
            "TaxiNodePosition",
            taxi_node_position as lychee_lua_vm::RustFn,
        ),
        ("TaxiNodeCost", taxi_node_cost as lychee_lua_vm::RustFn),
        ("GetNumRoutes", get_num_routes as lychee_lua_vm::RustFn),
        (
            "TaxiIsDirectFlight",
            taxi_is_direct_flight as lychee_lua_vm::RustFn,
        ),
        (
            "TaxiGetNodeSlot",
            taxi_get_node_slot as lychee_lua_vm::RustFn,
        ),
        ("TaxiGetSrcX", taxi_get_src_x as lychee_lua_vm::RustFn),
        ("TaxiGetSrcY", taxi_get_src_y as lychee_lua_vm::RustFn),
        ("TaxiGetDestX", taxi_get_dest_x as lychee_lua_vm::RustFn),
        ("TaxiGetDestY", taxi_get_dest_y as lychee_lua_vm::RustFn),
        ("GetTaxiMapID", get_taxi_map_id as lychee_lua_vm::RustFn),
        ("SetTaxiMap", set_taxi_map_texture as lychee_lua_vm::RustFn),
    ] {
        crate::bridge::table_set_rust_fn_static(state, state.global, name, handler)?;
    }
    super::register_namespace(
        state,
        "C_TaxiMap",
        &[
            ("GetAllTaxiNodes", get_all_taxi_nodes),
            ("GetTaxiNodesForMap", get_taxi_nodes_for_map),
            ("ShouldMapShowTaxiNodes", should_map_show_nodes),
        ],
    )
}
const UI_MAP_TYPE_CONTINENT: i32 = 2;
const UI_MAP_TYPE_ZONE: i32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct TaxiMapNode {
    pub map_id: i32,
    pub node_id: u32,
    pub name: String,
    pub atlas_name: String,
    pub texture_kit: String,
    pub faction: u8,
    pub x: f64,
    pub y: f64,
    pub state: u8,
    pub slot_index: u32,
    pub undiscovered: bool,
    pub use_special_icon: bool,
    pub special_icon_cost_string: Option<String>,
    pub map_layer_transition: bool,
    pub world_map: WorldMapProjection,
    /// Rounded copper cost shared by the fare getter and the deferred departure.
    pub cost: u64,
    /// Hops `(sourceSlot, destinationSlot)` from the current node to this node.
    pub routes: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldMapProjection {
    pub node_flag: bool,
    pub condition_met: bool,
    pub result_map_id: i32,
    pub status: u32,
    pub x_offset: f64,
    pub y_offset: f64,
}

impl WorldMapProjection {
    fn is_accepted(&self) -> bool {
        self.node_flag && self.condition_met && self.result_map_id != 0 && self.status != 1
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaxiMapState {
    pub interaction_open: bool,
    pending_fare: Option<u64>,
    pub nodes: Vec<TaxiMapNode>,
    pub ui_map_id: i32,
    pub selected_slot: Option<u32>,
    pub map_textures: std::collections::BTreeMap<i32, u32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorldMapArt {
    Undiscovered,
    Special,
    Horde,
    Alliance,
    Neutral,
}

impl WorldMapArt {
    fn select(node: &TaxiMapNode) -> Self {
        if node.undiscovered {
            return Self::Undiscovered;
        }
        if node.use_special_icon {
            return Self::Special;
        }
        match node.faction {
            1 => Self::Horde,
            2 => Self::Alliance,
            _ => Self::Neutral,
        }
    }

    fn atlas(self) -> &'static str {
        match self {
            Self::Undiscovered => "TaxiNode_Undiscovered",
            Self::Special => "TaxiNode_Special",
            Self::Horde => "TaxiNode_Horde",
            Self::Alliance => "TaxiNode_Alliance",
            Self::Neutral => "TaxiNode_Neutral",
        }
    }
}

fn get_all_taxi_nodes(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = i32::from_stack(state, 1)?;
    let nodes = nodes_for_map(state, map_id)?;
    let result = create_table_with_capacity(state, nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let value = taxi_node_info(state, node)?;
        set_table_array(state, result, index as i64 + 1, value);
    }
    state.push(result);
    Ok(1)
}

fn get_taxi_nodes_for_map(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = i32::from_stack(state, 1)?;
    let mut nodes = nodes_for_map(state, map_id)?;
    nodes.retain(|node| node.world_map.is_accepted());
    let result = create_table_with_capacity(state, nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let value = map_taxi_node_info(state, node)?;
        set_table_array(state, result, index as i64 + 1, value);
    }
    state.push(result);
    Ok(1)
}

fn nodes_for_map(state: &LuaState, map_id: i32) -> LuaResult<Vec<TaxiMapNode>> {
    Ok(borrow_state(state)?
        .gameplay
        .taxi
        .nodes
        .iter()
        .filter(|node| node.map_id == map_id)
        .cloned()
        .collect())
}

fn taxi_node_info(state: &mut LuaState, node: &TaxiMapNode) -> LuaResult<Val> {
    let position = position(state, node.x, node.y)?;
    let info = create_table_with_capacity(state, 10);
    set_node_identity_fields(state, info, node, position);
    table_set_static(state, info, "state", Val::Num(f64::from(node.state)));
    table_set_static(
        state,
        info,
        "slotIndex",
        Val::Num(f64::from(node.slot_index)),
    );
    if borrow_state(state).is_ok_and(|s| s.profile.source_family.is_mainline_family()) {
        set_flight_icon_fields(state, info, node);
    }
    Ok(info)
}

fn set_flight_icon_fields(state: &mut LuaState, info: Val, node: &TaxiMapNode) {
    table_set_static(
        state,
        info,
        "useSpecialIcon",
        Val::Bool(node.use_special_icon),
    );
    table_set_static(
        state,
        info,
        "isMapLayerTransition",
        Val::Bool(node.map_layer_transition),
    );
    if let Some(value) = &node.special_icon_cost_string {
        let value = create_string(state, value);
        table_set_static(state, info, "specialIconCostString", value);
    }
}

fn map_taxi_node_info(state: &mut LuaState, node: &TaxiMapNode) -> LuaResult<Val> {
    let position = position(
        state,
        node.x + node.world_map.x_offset,
        node.y - node.world_map.y_offset,
    )?;
    let info = create_table_with_capacity(state, 7);
    set_node_identity_fields(state, info, node, position);
    let (atlas, undiscovered) =
        if borrow_state(state).is_ok_and(|s| s.profile.source_family.is_mainline_family()) {
            let art = WorldMapArt::select(node);
            (art.atlas(), art == WorldMapArt::Undiscovered)
        } else {
            (&*node.atlas_name, node.undiscovered)
        };
    let atlas_name = create_string(state, atlas);
    table_set_static(state, info, "atlasName", atlas_name);
    table_set_static(state, info, "faction", Val::Num(f64::from(node.faction)));
    table_set_static(state, info, "isUndiscovered", Val::Bool(undiscovered));
    Ok(info)
}

fn set_node_identity_fields(state: &mut LuaState, info: Val, node: &TaxiMapNode, position: Val) {
    let name = create_string(state, &node.name);
    table_set_static(state, info, "nodeID", Val::Num(f64::from(node.node_id)));
    table_set_static(state, info, "position", position);
    table_set_static(state, info, "name", name);
    if borrow_state(state).is_ok_and(|s| s.profile.source_family.is_mainline_family()) {
        let texture_kit = create_string(state, &node.texture_kit);
        table_set_static(state, info, "textureKit", texture_kit);
    } else if !node.texture_kit.is_empty() {
        let prefix = create_string(state, &node.texture_kit);
        table_set_static(state, info, "textureKitPrefix", prefix);
    }
}

fn should_map_show_nodes(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = i32::from_stack(state, 1)?;
    let map_type = {
        let sim_state = borrow_state(state)?;
        match sim_state.data_provider.map_info(map_id as u32) {
            DataLookup::Found { value, .. } => value
                .get("mapType")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32),
            _ => None,
        }
    };
    let should_show = map_type
        .is_some_and(|map_type| matches!(map_type, UI_MAP_TYPE_CONTINENT | UI_MAP_TYPE_ZONE));
    state.push(Val::Bool(should_show));
    Ok(1)
}
fn set_taxi_map_texture(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::stack_val;
    use crate::lua_api::methods::call_function_state;
    let texture = stack_val(state, 1);
    let map_id = borrow_state(state)?.gameplay.taxi.ui_map_id;
    let file = borrow_state(state)?
        .gameplay
        .taxi
        .map_textures
        .get(&map_id)
        .copied()
        .map_or(Val::Nil, |id| Val::Num(f64::from(id)));
    let key = state.gc.intern_string_static(b"SetTexture");
    let method = state.gettable(texture, Val::Str(key))?;
    call_function_state(state, method, &[texture, file])?;
    Ok(0)
}

fn get_taxi_map_id(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = borrow_state(state)?.gameplay.taxi.ui_map_id;
    if map_id == 0 {
        return Ok(0);
    }
    state.push(Val::Num(f64::from(map_id)));
    Ok(1)
}

fn node_at_slot(state: &LuaState, slot: u32) -> LuaResult<Option<TaxiMapNode>> {
    Ok(borrow_state(state)?
        .gameplay
        .taxi
        .nodes
        .iter()
        .find(|node| node.slot_index == slot)
        .cloned())
}

fn slot_node(state: &LuaState) -> LuaResult<Option<TaxiMapNode>> {
    node_at_slot(state, u32::from_stack(state, 1)?)
}

fn num_taxi_nodes(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?
        .gameplay
        .taxi
        .nodes
        .iter()
        .map(|node| node.slot_index)
        .max()
        .unwrap_or(0);
    state.push(Val::Num(f64::from(count)));
    Ok(1)
}

fn taxi_node_get_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = match slot_node(state)?.map(|node| node.state) {
        Some(0) => "CURRENT",
        Some(1) => "REACHABLE",
        Some(_) => "UNREACHABLE",
        None => "NONE",
    };
    let value = create_string(state, kind);
    state.push(value);
    Ok(1)
}

fn taxi_node_name(state: &mut LuaState) -> LuaResult<u32> {
    let Some(node) = slot_node(state)? else {
        return Ok(0);
    };
    let value = create_string(state, &node.name);
    state.push(value);
    Ok(1)
}

fn taxi_node_position(state: &mut LuaState) -> LuaResult<u32> {
    let Some(node) = slot_node(state)? else {
        return Ok(0);
    };
    state.push(Val::Num(node.x));
    state.push(Val::Num(node.y));
    Ok(2)
}

fn taxi_node_cost(state: &mut LuaState) -> LuaResult<u32> {
    let node = slot_node(state)?
        .filter(|node| node.slot_index != 0)
        .ok_or_else(|| lychee_lua_vm::runtime_error("TaxiNodeCost: invalid slot"))?;
    state.push(Val::Num(node.cost as f64));
    Ok(1)
}

fn get_num_routes(state: &mut LuaState) -> LuaResult<u32> {
    let count = slot_node(state)?.map_or(0, |node| node.routes.len());
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn taxi_is_direct_flight(state: &mut LuaState) -> LuaResult<u32> {
    let direct = slot_node(state)?.is_some_and(|node| node.routes.len() == 1);
    state.push(Val::Bool(direct));
    Ok(1)
}

fn route_hop(state: &LuaState) -> LuaResult<Option<(u32, u32)>> {
    let route = usize::try_from(i64::from_stack(state, 2)?).unwrap_or(0);
    let Some(node) = slot_node(state)? else {
        return Ok(None);
    };
    Ok(route
        .checked_sub(1)
        .and_then(|index| node.routes.get(index).copied()))
}

fn taxi_get_node_slot(state: &mut LuaState) -> LuaResult<u32> {
    let is_source = bool::from_stack(state, 3)?;
    let Some((source, destination)) = route_hop(state)? else {
        return Ok(0);
    };
    let slot = if is_source { source } else { destination };
    state.push(Val::Num(f64::from(slot)));
    Ok(1)
}

fn push_hop_coordinate(state: &mut LuaState, source: bool, use_x: bool) -> LuaResult<u32> {
    let Some((from, to)) = route_hop(state)? else {
        return Ok(0);
    };
    let Some(node) = node_at_slot(state, if source { from } else { to })? else {
        return Ok(0);
    };
    state.push(Val::Num(if use_x { node.x } else { node.y }));
    Ok(1)
}

fn taxi_get_src_x(state: &mut LuaState) -> LuaResult<u32> {
    push_hop_coordinate(state, true, true)
}

fn taxi_get_src_y(state: &mut LuaState) -> LuaResult<u32> {
    push_hop_coordinate(state, true, false)
}

fn taxi_get_dest_x(state: &mut LuaState) -> LuaResult<u32> {
    push_hop_coordinate(state, false, true)
}

fn taxi_get_dest_y(state: &mut LuaState) -> LuaResult<u32> {
    push_hop_coordinate(state, false, false)
}
fn position(state: &mut LuaState, x: f64, y: f64) -> LuaResult<Val> {
    let constructor = state.get_global_val("CreateVector2D");
    if matches!(constructor, Val::Function(_)) {
        call_function_state(state, constructor, &[Val::Num(x), Val::Num(y)])
    } else {
        Ok(create_table_with_fields(
            state,
            &[("x", Val::Num(x)), ("y", Val::Num(y))],
        ))
    }
}

fn close_taxi_map(state: &mut LuaState) -> LuaResult<u32> {
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        sim.gameplay.taxi.pending_fare = None;
        std::mem::take(&mut sim.gameplay.taxi.interaction_open)
    };
    if changed {
        crate::lua_api::frame::event(
            state,
            "PLAYER_INTERACTION_MANAGER_FRAME_HIDE",
            &[Val::Num(6.)],
        )?;
    }
    Ok(0)
}
fn take_taxi_node(state: &mut LuaState) -> LuaResult<u32> {
    let slot = u32::from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let taxi = &sim.gameplay.taxi;
    if !taxi.interaction_open || taxi.pending_fare.is_some() || sim.gameplay.vehicle.on_taxi {
        return Ok(0);
    }
    let Some(node) = taxi
        .nodes
        .iter()
        .find(|n| n.slot_index == slot && n.state == 1 && !n.routes.is_empty())
    else {
        return Ok(0);
    };
    let fare = node.cost;
    if fare > sim.gameplay.inventory.money {
        let report = sim.profile.source_family == crate::SourceFamily::Mainline;
        drop(sim);
        if report {
            let code = state.get_global_val("LE_GAME_ERR_TAXINOTENOUGHMONEY");
            let text = state.get_global_val("ERR_TAXINOTENOUGHMONEY");
            crate::lua_api::frame::event(state, "UI_ERROR_MESSAGE", &[code, text])?;
        }
        return Ok(0);
    }
    drop(sim);
    super::timer::next_frame(state, depart, "taxi departure")?;
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.taxi.selected_slot = Some(slot);
    sim.gameplay.taxi.pending_fare = Some(fare);
    Ok(0)
}
fn depart(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        let Some(fare) = sim.gameplay.taxi.pending_fare.take() else {
            return Ok(0);
        };
        if !sim.gameplay.taxi.interaction_open || sim.gameplay.inventory.money < fare {
            return Ok(0);
        }
        sim.gameplay.inventory.money -= fare;
        sim.gameplay.vehicle.on_taxi = true;
    }
    crate::lua_api::frame::event(state, "PLAYER_MONEY", &[])?;
    close_taxi_map(state)?;
    crate::lua_api::frame::event(state, "PLAYER_CONTROL_LOST", &[])?;
    Ok(0)
}
