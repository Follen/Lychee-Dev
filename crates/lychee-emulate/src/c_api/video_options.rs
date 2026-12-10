// Adapted from Osso/wow-ui-sim@41075c91 (c_api/video_window.rs and video_texture_capability.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, table_set, table_set_num};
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
    let size = create_table(state);
    table_set(state, size, "x", Val::Num(f64::from(width)));
    table_set(state, size, "y", Val::Num(f64::from(height)));
    size
}

fn current_size(state: &mut LuaState) -> LuaResult<u32> {
    let (width, height) = current_dimensions(state)?;
    let size = make_size(state, width, height);
    state.push(size);
    Ok(1)
}

fn available_sizes(state: &mut LuaState) -> LuaResult<u32> {
    let (width, height) = current_dimensions(state)?;
    let size = make_size(state, width, height);
    let sizes = create_table(state);
    let Val::Table(sizes_ref) = sizes else {
        unreachable!("create_table returns a table")
    };
    table_set_num(state, sizes_ref, 1.0, size);
    state.push(Val::Table(sizes_ref));
    Ok(1)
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
        let entry = create_table(state);
        let name = create_string(state, &adapter.name);
        table_set(state, entry, "name", name);
        table_set(state, entry, "isLowPower", Val::Bool(adapter.is_low_power));
        table_set(state, entry, "isExternal", Val::Bool(adapter.is_external));
        table_set_num(state, results, (index + 1) as f64, entry);
    }
    state.push(Val::Table(results));
    Ok(1)
}

fn set_size(state: &mut LuaState) -> LuaResult<u32> {
    let width = f64::from_stack(state, 1)?;
    let height = f64::from_stack(state, 2)?;
    if !(width as f32).is_finite() || !(height as f32).is_finite() || width <= 0.0 || height <= 0.0
    {
        return Err(runtime_error(
            "window dimensions must be finite and positive",
        ));
    }
    let mut host = sim_mut(state)?;
    host.viewport.width = width as f32;
    host.viewport.height = height as f32;
    host.widgets.set_layout_physical_height(height as f32);
    host.widgets.clear_all_layout_rects();
    host.widgets.invalidate_editbox_presentations();
    Ok(0)
}
fn are_high_res_textures_available(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(false));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_VideoOptions",
        &[
            ("IsSpellVisualDensitySystemSupported", |s| {
                let supported = sim(s)?.gameplay.video_options.spell_density;
                s.push(Val::Bool(supported));
                Ok(1)
            }),
            ("GetCurrentGameWindowSize", current_size),
            ("GetDefaultGameWindowSize", current_size),
            ("GetGameWindowSizes", available_sizes),
            ("SetGameWindowSize", set_size),
            ("GetGxAdapterInfo", adapter_info),
        ],
    )?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        super::register_namespace(
            state,
            "C_VideoOptions",
            &[
                ("IsLinearEnabledOnStart", |s| {
                    let supported = sim(s)?.gameplay.video_options.linear;
                    s.push(Val::Bool(supported));
                    Ok(1)
                }),
                ("IsOutlineModeSupported", |s| {
                    let supported = !sim(s)?.gameplay.video_options.outline_disabled;
                    s.push(Val::Bool(supported));
                    Ok(1)
                }),
                ("IsPBRWaterSupported", |s| {
                    let supported = sim(s)?.gameplay.video_options.pbr_water;
                    s.push(Val::Bool(supported));
                    Ok(1)
                }),
                ("IsSecondaryLightingSupported", |s| {
                    let supported = sim(s)?.gameplay.video_options.secondary_lighting;
                    s.push(Val::Bool(supported));
                    Ok(1)
                }),
                (
                    "AreHighResTexturesAvailable",
                    are_high_res_textures_available,
                ),
            ],
        )?;
    }
    Ok(())
}
