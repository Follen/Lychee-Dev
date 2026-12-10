// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_console and real/console_presentation, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, frame, methods::*, sim, sim_mut},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
pub struct Console {
    pub colors: BTreeMap<u32, [f64; 3]>,
    pub font_height: f64,
}
impl Default for Console {
    fn default() -> Self {
        Self {
            colors: BTreeMap::new(),
            font_height: 14.0,
        }
    }
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_Console",
        &[("GetAllCommands", commands), ("GetColorFromType", color)],
    )?;
    s.register_function("ConsoleGetAllCommands", commands)?;
    s.register_function("ConsoleGetColorFromType", color)?;
    s.register_function("ConsoleGetFontHeight", |s| {
        let v = sim(s)?.gameplay.console.font_height;
        v.into_stack(s)
    })?;
    s.register_function("ConsoleSetFontHeight", |s| {
        let h = f64::from_stack(s, 1)?;
        if !h.is_finite() || h <= 2.0 {
            return Err(lychee_lua_vm::runtime_error(
                "ConsoleSetFontHeight: expected height greater than 2",
            ));
        }
        if sim(s)?.gameplay.console.font_height != h {
            sim_mut(s)?.gameplay.console.font_height = h;
            frame::event(s, "CONSOLE_FONT_SIZE_CHANGED", &[])?
        }
        Ok(0)
    })?;
    if sim(s)?.profile.source_family.is_mainline_family() {
        s.register_function("ConsoleExec", execute)?;
        s.register_function("ConsolePrintAllMatchingCommands", print_matching)?;
    }
    Ok(())
}
fn commands(s: &mut LuaState) -> LuaResult<u32> {
    let sim = sim(s)?;
    let mut rows: Vec<_> = sim
        .cvars
        .names(&sim.world)
        .into_iter()
        .map(|name| (name, 0))
        .collect();
    rows.extend(
        native_command_names(sim.profile.source_family, sim.profile.interface_version)
            .map(|name| (name.to_owned(), 1)),
    );
    rows.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    drop(sim);
    let rows:Vec<_>=rows.into_iter().map(|(name,kind)|serde_json::json!({"command":name,"category":10,"commandType":kind,"help":"","scriptContents":"","scriptParameters":""})).collect();
    json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
}
fn color(s: &mut LuaState) -> LuaResult<u32> {
    let kind = u32::from_stack(s, 1)?;
    let channels = sim(s)?
        .gameplay
        .console
        .colors
        .get(&kind)
        .copied()
        .unwrap_or([1.0; 3]);
    let factory = s.get_global_val("CreateColor");
    let result = call_function_state(s, factory, &channels.map(Val::Num))?;
    result.into_stack(s)
}
fn line(s: &mut LuaState, text: &str) -> LuaResult<()> {
    let msg = create_string(s, text);
    frame::event(s, "CONSOLE_MESSAGE", &[msg, Val::Num(0.)])
}
fn execute(s: &mut LuaState) -> LuaResult<u32> {
    let command = String::from_stack(s, 1)?;
    let command = command.trim();
    let (key, value) = command
        .split_once(char::is_whitespace)
        .map_or((command, None), |(key, rest)| {
            (key, Some(rest.trim_start()))
        });
    let mut state = sim_mut(s)?;
    let Some(current) = state
        .cvars
        .get(&state.world, state.data_provider.as_ref(), key)
    else {
        drop(state);
        return false.into_stack(s);
    };
    if let Some(value) = value {
        let SimState { cvars, world, .. } = &mut *state;
        cvars.set(world, key, value.to_owned());
    }
    drop(state);
    if value.is_none() {
        line(s, &format!("{key} {current}"))?
    }
    true.into_stack(s)
}
fn print_matching(s: &mut LuaState) -> LuaResult<u32> {
    let query = String::from_stack(s, 1)?;
    let folded = query.to_ascii_lowercase();
    let names = {
        let state = sim(s)?;
        state.cvars.names(&state.world)
    };
    let mut count = 0;
    for name in names
        .into_iter()
        .filter(|n| n.to_ascii_lowercase().contains(&folded))
    {
        line(s, &format!("'{name}'"))?;
        count += 1;
    }
    line(s, &format!("{count} matches for '{query}'"))?;
    Ok(0)
}
fn native_command_names(
    profile: crate::SourceFamily,
    version: u32,
) -> impl Iterator<Item = &'static str> {
    // 11.1.7/11.2.7 additions precede all supported retail epochs. These are
    // catalog records only: graphics/neighborhood command execution is unmodeled.
    const BASELINE: &[&str] = &[
        "GxMemReport",
        "GxSimulateEvent",
        "NeighborhoodAddManager",
        "NeighborhoodCancelInvitation",
        "NeighborhoodGetInvites",
        "NeighborhoodInviteResident",
        "NeighborhoodRemoveManager",
        "NeighborhoodSetName",
        "NeighborhoodSetPublic",
        "OfferNeighborhoodOwnership",
        "PlayerDeclineHousingInvitation",
        "PlayerGetHousingInvitation",
    ];
    let retail = profile == crate::SourceFamily::Mainline;
    let baseline = if retail && version >= 120000 {
        BASELINE
    } else {
        &[]
    };
    // INFERRED: later additions remain published, not on unmeasured profiles.
    let later: &[&str] = if retail && version >= 120007 {
        &["fetchBleepProxies", "MemUsageStackTrace"]
    } else {
        &[]
    };
    baseline.iter().chain(later).copied()
}
