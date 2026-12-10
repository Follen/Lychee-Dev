// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_encounter_warnings.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use lychee_lua_vm::{Val, runtime_error};
#[derive(Debug, Default)]
pub struct WarningSettings {
    pub available: bool,
    pub warnings_shown: bool,
    pub play_custom_sounds_when_hidden: bool,
    pub sound_kits: [u32; 3],
}
fn read_severity(state: &LuaState) -> LuaResult<u8> {
    match stack_val(state, 1) {
        Val::Num(0.0) => Ok(0),
        Val::Num(1.0) => Ok(1),
        Val::Num(2.0) => Ok(2),
        _ => Err(runtime_error(
            "warning severity must be Low (0), Medium (1), or High (2)",
        )),
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_EncounterWarnings",
        &[
            ("IsFeatureAvailable", |s| {
                let value = sim(s)?.gameplay.encounter_warning_settings.available;
                value.into_stack(s)
            }),
            ("IsFeatureEnabled", |s| {
                let host = sim(s)?;
                let value = host.gameplay.encounter_warning_settings.available
                    && host
                        .cvars
                        .get(
                            &host.world,
                            &*host.data_provider,
                            "encounterWarningsEnabled",
                        )
                        .is_some_and(|v| v != "0");
                drop(host);
                value.into_stack(s)
            }),
            ("GetSoundKitForSeverity", |s| {
                let i = read_severity(s)?;
                let value = sim(s)?.gameplay.encounter_warning_settings.sound_kits[i as usize];
                value.into_stack(s)
            }),
            ("GetWarningsShown", |s| {
                let value = sim(s)?.gameplay.encounter_warning_settings.warnings_shown;
                value.into_stack(s)
            }),
            ("GetPlayCustomSoundsWhenHidden", |s| {
                let value = sim(s)?
                    .gameplay
                    .encounter_warning_settings
                    .play_custom_sounds_when_hidden;
                value.into_stack(s)
            }),
            ("SetWarningsShown", |s| {
                let value = bool::from_stack(s, 1)?;
                sim_mut(s)?
                    .gameplay
                    .encounter_warning_settings
                    .warnings_shown = value;
                Ok(0)
            }),
            ("SetPlayCustomSoundsWhenHidden", |s| {
                let value = bool::from_stack(s, 1)?;
                sim_mut(s)?
                    .gameplay
                    .encounter_warning_settings
                    .play_custom_sounds_when_hidden = value;
                Ok(0)
            }),
        ],
    )
}
