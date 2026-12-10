// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (map_frames and frame_substates, GPL-3.0-only).
use std::collections::{BTreeMap, BTreeSet, HashMap};
/// A unit pin stored by a UnitPositionFrame.
pub struct UnitPositionUnit {
    pub unit: String,
    pub asset: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub color: Option<(f64, f64, f64, f64)>,
    pub sublevel: Option<i32>,
    pub show_facing: Option<bool>,
}

/// A player-ping texture configured on a UnitPositionFrame.
pub struct UnitPositionPlayerPingTexture {
    pub asset: Option<String>,
    pub width: f64,
    pub height: f64,
}

/// Runtime state for a UnitPositionFrame.
pub struct UnitPositionFrameState {
    pub ui_map_id: Option<i32>,
    pub units: Vec<UnitPositionUnit>,
    pub unit_colors: HashMap<String, (f64, f64, f64, f64)>,
    pub mouse_over_units: Vec<String>,
    pub player_ping_scale: f64,
    pub player_ping_textures: HashMap<i32, UnitPositionPlayerPingTexture>,
    pub player_ping_active: bool,
    pub player_ping_duration: Option<f64>,
    pub player_ping_fade_duration: Option<f64>,
    pub is_finalized: bool,
}

#[derive(Default)]
pub struct QuestBlob {
    pub map_id: u32,
    pub active: BTreeSet<u32>,
    pub fill_texture: Option<String>,
    pub border_texture: Option<String>,
    pub fill_alpha: Option<f64>,
    pub border_alpha: Option<f64>,
    pub border_scalar: Option<f64>,
    pub polygons: BTreeMap<u32, Vec<(f64, f64)>>,
}
