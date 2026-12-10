// Adapted from Osso/wow-ui-sim@41075c91 (c_api/video_window.rs and video_texture_capability.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, table_set_num};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

#[derive(Clone, Debug)]
pub struct GxAdapterInfoDetails {
    pub name: String,
    pub is_low_power: bool,
    pub is_external: bool,
}

fn current_dimensions(state: &LuaState) -> LuaResult<(f32, f32)> {
    let model = sim(state)?;
    Ok((model.viewport.width, model.viewport.height))
}

fn make_size(state: &mut LuaState, width: f32, height: f32) -> Val {
    lua_obj!(state, {
        "x" => Val::Num(f64::from(width)),
        "y" => Val::Num(f64::from(height)),
    })
}

fn current_size(state: &mut LuaState) -> LuaResult<u32> {
    let (width, height) = current_dimensions(state)?;
    lua_values!(state, make_size(state, width, height))
}

fn available_sizes(state: &mut LuaState) -> LuaResult<u32> {
    let (width, height) = current_dimensions(state)?;
    let size = make_size(state, width, height);
    let sizes = create_table(state);
    let Val::Table(sizes_ref) = sizes else {
        unreachable!("create_table returns a table")
    };
    table_set_num(state, sizes_ref, 1.0, size);
    lua_values!(state, Val::Table(sizes_ref))
}

#[derive(Debug)]
pub struct VideoOptions {
    pub adapters: Vec<GxAdapterInfoDetails>,
    pub spell_density: bool,
    pub linear: bool,
    pub outline_disabled: bool,
    pub pbr_water: bool,
    pub secondary_lighting: bool,
}
impl VideoOptions {
    pub(crate) fn for_family(family: crate::SourceFamily) -> Self {
        let forever = family == crate::SourceFamily::Forever;
        Self {
            adapters: vec![GxAdapterInfoDetails {
                name: "Simulator Graphics Adapter".into(),
                is_low_power: false,
                is_external: false,
            }],
            spell_density: family.is_mainline_family(),
            linear: forever,
            outline_disabled: forever,
            pbr_water: forever,
            secondary_lighting: forever,
        }
    }
}
impl Default for VideoOptions {
    fn default() -> Self {
        Self::for_family(crate::SourceFamily::Mainline)
    }
}
fn adapter_info(state: &mut LuaState) -> LuaResult<u32> {
    let adapters = sim(state)?.gameplay.video_options.adapters.clone();
    let results = create_table(state);
    let Val::Table(results) = results else {
        unreachable!("create_table returns a table")
    };
    for (index, adapter) in adapters.iter().enumerate() {
        let entry = lua_obj!(state, {
            "name" => create_string(state, &adapter.name),
            "isLowPower" => Val::Bool(adapter.is_low_power),
            "isExternal" => Val::Bool(adapter.is_external),
        });
        table_set_num(state, results, (index + 1) as f64, entry);
    }
    lua_values!(state, Val::Table(results))
}

fn set_size(state: &mut LuaState) -> LuaResult<u32> {
    let width = f32::from_stack(state, 1)?;
    let height = f32::from_stack(state, 2)?;
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(runtime_error(
            "window dimensions must be finite and positive",
        ));
    }
    let mut host = sim_mut(state)?;
    host.viewport.width = width;
    host.viewport.height = height;
    host.widgets.set_layout_physical_height(height);
    host.widgets.clear_all_layout_rects();
    host.widgets.invalidate_editbox_presentations();
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_VideoOptions", {
        "IsSpellVisualDensitySystemSupported" => sim_get!(|h| h.gameplay.video_options.spell_density),
        "GetCurrentGameWindowSize" => current_size,
        "GetDefaultGameWindowSize" => current_size,
        "GetGameWindowSizes" => available_sizes,
        "SetGameWindowSize" => set_size,
        "GetGxAdapterInfo" => adapter_info,
    })?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        c_ns!(state, "C_VideoOptions", {
            "IsLinearEnabledOnStart" => sim_get!(|h| h.gameplay.video_options.linear),
            "IsOutlineModeSupported" => sim_get!(|h| !h.gameplay.video_options.outline_disabled),
            "IsPBRWaterSupported" => sim_get!(|h| h.gameplay.video_options.pbr_water),
            "IsSecondaryLightingSupported" => sim_get!(|h| h.gameplay.video_options.secondary_lighting),
            "AreHighResTexturesAvailable" => sim_const!(false),
        })?;
    }
    Ok(())
}
