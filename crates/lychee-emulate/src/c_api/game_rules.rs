// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::c_api::source_family;
pub(crate) mod console;
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaApiMut, LuaResult, Val};
#[derive(Default, Debug)]
pub struct GamepadDevice {
    pub name: String,
    pub vendor_id: u32,
    pub product_id: u32,
    pub buttons: Vec<bool>,
    pub axes: Vec<f64>,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    console::install(state)?;
    state.register_function("IsUsingGamepad", sim_get!(gameplay.using_gamepad))?;
    let kiosk = crate::lua_api::ensure_namespace(state, "Kiosk")?;
    crate::bridge::table_set_rust_fn_static(
        state,
        kiosk,
        "IsEnabled",
        sim_get!(gameplay.kiosk_enabled),
    )?;
    crate::bridge::table_set_rust_fn_static(
        state,
        kiosk,
        "IsCompetitiveModeEnabled",
        sim_get!(gameplay.kiosk_competitive),
    )?;
    c_ns!(state, "C_GameRules", {
        "IsAccountKeyBindingsEnabled" => sim_get!(gameplay.account.key_bindings_enabled),
        "IsSelfFoundAllowed" => sim_get!(|h| h
        .gameplay
        .game_rules
        .get("22")
        .is_some_and(|v| v.integer != 0 || (v.number != 0. && !v.number.is_nan()))),
        "IsHardcoreActive" => sim_get!(|s| s.hardcore_realm),
        "GetActiveGameMode" => |state| mode_id(state)?.into_stack(state),
        "IsStandard" => lua_get!(|s| mode_id(s)? == 1),
        "IsWoWHack" => lua_get!(|s| mode_id(s)? == 3),
        "IsPlunderstorm" => lua_get!(|s| mode_id(s)? == 2),
        "IsGameRuleActive" => rule_active,
        "GetGameRuleAsInt" => |s| {
            let value = rule(s)?.unwrap_or_default();
            (value.integer as f64).into_stack(s)
        },
        "GetGameRuleAsFloat" => |s| {
            let value = rule(s)?.unwrap_or_default();
            let shift = Option::<i32>::from_stack(s, 2)?.unwrap_or(0).max(0);
            (value.number / 10f64.powi(shift)).into_stack(s)
        },
        "GetGameRuleAsString" => |s| {
            let value = rule(s)?.unwrap_or_default();
            value.text.into_stack(s)
        },
        "GetGameRuleAsFrameStrata" => lua_get!(|s| {
            rule(s)?
                .map(|v| v.text)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "UNKNOWN".to_owned())
        }),
        "IsRewardsShopEnabled" => |s| false.into_stack(s),
        "GetGameModeGlueScreenName" => sim_get!(|sim| sim.gameplay.glue_screen.clone().or_else(|| {
            (!sim.profile.source_family.is_mainline_family())
                .then(|| "CharacterSelect".to_owned())
        })),
    })?;
    let channel = sim(state)?.profile.channel;
    if matches!(
        channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Forever
            | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_GameRules", {
            "GetForeverExperiencePreset" => sim_get!(gameplay.forever_experience_preset),
        })?;
    }
    if matches!(
        channel,
        lychee_core::ChannelId::Ptr2 | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_GameRules", {
            "IsHonorSystemEnabled" => sim_get!(|h| h.gameplay.honor_system_enabled || !h.hardcore_realm),
        })?;
    }
    c_ns!(state, "C_Glue", { "IsOnGlueScreen" => |s| false.into_stack(s) })?;
    {
        let mut host = sim_mut(state)?;
        for (name, value) in [
            ("Sound_EnableAllSound", "1"),
            ("Sound_MasterVolume", "1.0"),
            ("Sound_SFXVolume", "1.0"),
            ("Sound_MusicVolume", "0.4"),
            ("Sound_AmbienceVolume", "0.6"),
            ("Sound_DialogVolume", "1.0"),
        ] {
            host.cvars.register(name, value);
        }
    }
    c_ns!(state, "C_Sound", { "PlaySound" => play_sound })?;
    state.register_function("PlaySound", play_sound)?;
    state.register_function("PlaySoundFile", |s| {
        let file = if matches!(crate::bridge::stack_val(s, 1), Val::Num(_)) {
            u32::from_stack(s, 1)?.to_string()
        } else {
            String::from_stack(s, 1)?
        };
        enqueue_sound(s, None, Some(file))
    })?;
    state.register_function("StopSound", |s| {
        let handle = u32::from_stack(s, 1)?;
        let mut host = sim_mut(s)?;
        host.pending_sounds.retain(|sound| sound.handle != handle);
        if host.stopped_sounds.len() == 64 {
            host.stopped_sounds.remove(0);
        }
        host.stopped_sounds.push(handle);
        Ok(0)
    })?;
    state.register_function("CombatLogGetCurrentEventInfo", |s| {
        let values = sim(s)?.combat_log_event.clone();
        let count = values.len();
        for value in values {
            json_to_lua_value(s, value).into_stack(s)?;
        }
        Ok(count as u32)
    })?;
    c_ns!(state, "C_InputInterfaceStyle", {
        "GetCurrentStyle" => sim_get!(|s| {
            let value = s.cvars.get( &s.world, s.data_provider.as_ref(), "InputDeviceInterfaceStyle", );
            match value.as_deref() {
                Some("gamepad") => 1,
                Some(v) => v.parse::<i32>().unwrap_or(0),
                None => 0,
            }
        }),
    })?;
    c_ns!(state, "C_RestrictedActions", {
        "GetAddOnRestrictionState" => restriction_state,
        "IsAddOnRestrictionActive" => lua_get!(|state| restriction(state)?),
        "InCombatLockdown" => sim_get!(world.in_combat),
    })?;
    if sim(state)?.modules_enabled() {
        c_ns!(state, "C_RestrictedActions", { "CheckAllowProtectedFunctions" => check_protected })?;
    }
    c_ns!(state, "C_GamePad", {
        "GetAllowHoverEventsWithFreeLook" => sim_get!(|s| s.gamepad_free_look_hover),
        "SetAllowHoverEventsWithFreeLook" => set_allow_hover_events_with_free_look,
        "IsEnabled" => sim_get!(|s| {
            let data = &*s.data_provider;
            Val::Bool(
                s.cvars
                    .get(&s.world, data, "GamePadEnable")
                    .as_deref()
                    .is_some_and(crate::cvars::CVarStorage::bool_value),
            )
        }),
        "GetAllDeviceIDs" => device_ids,
        "GetDeviceRawState" => device_raw_state,
        "GetDeviceMappedState" => get_device_mapped_state,
        "StickIndexToConfigName" => stick_index_to_config_name,
    })?;
    Ok(())
}
fn play_sound(s: &mut LuaState) -> LuaResult<u32> {
    let kit = u32::from_stack(s, 1)?;
    enqueue_sound(s, Some(kit), None)
}

fn enqueue_sound(
    s: &mut LuaState,
    sound_kit_id: Option<u32>,
    file: Option<String>,
) -> LuaResult<u32> {
    let channel = Option::<String>::from_stack(s, 2)?.unwrap_or_else(|| "SFX".to_owned());
    let mut host = sim_mut(s)?;
    if host
        .cvars
        .get(
            &host.world,
            host.data_provider.as_ref(),
            "Sound_EnableAllSound",
        )
        .as_deref()
        == Some("0")
    {
        drop(host);
        return (false, Val::Nil).into_stack(s);
    }
    let handle = host.next_sound_handle;
    host.next_sound_handle = handle.wrapping_add(1);
    let clock_sec = host.clock.seconds();
    if host.pending_sounds.len() >= 64 {
        host.pending_sounds.remove(0);
    }
    host.pending_sounds.push(crate::SoundRequest {
        handle,
        sound_kit_id,
        file: file.clone(),
        channel: channel.clone(),
    });
    host.push_sound_log(crate::RecordedSound {
        source: crate::SoundSource::Lua,
        handle,
        sound_kit_id,
        sound_file_id: None,
        file,
        channel,
        clock_sec,
        aura_sound_id: None,
        trigger: None,
        unit_token: None,
        spell_id: None,
    });
    drop(host);
    (true, handle).into_stack(s)
}

fn set_allow_hover_events_with_free_look(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let enabled = bool::from_stack(state, 1)?;
    let notify = s.profile.source_family == crate::SourceFamily::Forever
        && s.gamepad_free_look_hover != enabled;
    drop(s);
    sim_mut(state)?.gamepad_free_look_hover = enabled;
    if notify {
        crate::lua_api::frame::event(
            state,
            "GAME_PAD_ALLOW_HOVER_EVENTS_WITH_FREE_LOOK_CHANGED",
            &[Val::Bool(enabled)],
        )?;
    }
    Ok(0)
}

fn device_ids(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = sim(state)?
        .gameplay
        .gamepad_devices
        .keys()
        .copied()
        .collect();
    json_to_lua_value(state, serde_json::json!(ids)).into_stack(state)
}
fn device_raw_state(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let host = sim(state)?;
    let Some(device) = host.gameplay.gamepad_devices.get(&id) else {
        drop(host);
        return Val::Nil.into_stack(state);
    };
    let data = serde_json::json!({
        "name": device.name, "vendorID": device.vendor_id, "productID": device.product_id,
        "rawButtonCount": device.buttons.len(), "rawButtons": device.buttons,
        "rawAxisCount": device.axes.len(), "rawAxes": device.axes,
    });
    drop(host);
    json_to_lua_value(state, data).into_stack(state)
}
fn get_device_mapped_state(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let sticks = some_or_return!(s.gamepad_sticks.as_ref(), Ok(0));
    let values: Vec<_> = sticks
        .iter()
        .map(|(_, x, y)| serde_json::json!({"x":x, "y":y, "len":x.hypot(*y)}))
        .collect();
    let mapped = serde_json::json!({"stickCount":values.len(), "sticks":values});
    drop(s);
    json_to_lua_value(state, mapped).into_stack(state)
}

fn stick_index_to_config_name(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let i = u32::from_stack(state, 1)?;
    let name = s
        .gamepad_sticks
        .as_ref()
        .and_then(|v| v.get(i as usize))
        .map(|v| v.0.clone());
    drop(s);
    name.into_stack(state)
}

fn check_protected(state: &mut LuaState) -> LuaResult<u32> {
    let id = crate::lua_api::frame::id(state, crate::bridge::stack_val(state, 1))?;
    let silent = Option::<bool>::from_stack(state, 2)?.unwrap_or(false);
    let allowed = crate::lua_api::frame::can_change_protected_state_for(state, id);
    if !allowed && !silent {
        crate::lua_api::frame::emit_addon_action_blocked(state, id, "CheckAllowProtectedFunctions");
    }
    allowed.into_stack(state)
}

fn mode_id(state: &LuaState) -> LuaResult<i32> {
    Ok(sim(state)?.gameplay.game_mode.unwrap_or(1))
}
fn rule(state: &mut LuaState) -> LuaResult<Option<crate::c_api::gameplay::GameRuleValue>> {
    let arg = crate::bridge::stack_val(state, 1);
    let arg = lychee_lua_vm::table_security::unwrap_secret(state, arg)?;
    let key = match arg {
        Val::Str(_) => {
            let name = crate::lua_api::methods::val_to_string(state, arg).unwrap_or_default();
            let globals = state.get_global_val("Enum");
            let rules = crate::lua_api::methods::table_get(state, globals, "GameRule");
            crate::lua_api::methods::table_get(state, rules, &name)
                .as_number()
                .map(|n| (n as i64).to_string())
                .unwrap_or(name)
        }
        Val::Num(n) => (n as i64).to_string(),
        _ => return Ok(None),
    };
    Ok(sim(state)?.gameplay.game_rules.get(&key).cloned())
}
fn rule_active(state: &mut LuaState) -> LuaResult<u32> {
    let value = rule(state)?;
    let forever = source_family(state)? == crate::SourceFamily::Forever;
    value
        .is_some_and(|v| !forever || v.integer != 0 || (v.number != 0. && !v.number.is_nan()))
        .into_stack(state)
}
fn restriction(state: &mut LuaState) -> LuaResult<bool> {
    const FORCED: &[&str] = &[
        "addonCombatRestrictionsForced",
        "addonEncounterRestrictionsForced",
        "addonChallengeModeRestrictionsForced",
        "addonPvPMatchRestrictionsForced",
        "addonMapRestrictionsForced",
        "addonChatRestrictionsForced",
    ];
    let kind = u32::from_stack(state, 1)?;
    let key = FORCED
        .get(kind as usize)
        .ok_or_else(|| lychee_lua_vm::runtime_error("unknown addon restriction"))?;
    let s = sim(state)?;
    let forced = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), key)
        .as_deref()
        .is_some_and(crate::cvars::CVarStorage::bool_value);
    Ok(forced
        || match kind {
            0 => s.world.in_combat,
            1 => s.encounter_active,
            2 => s.challenge_active,
            _ => false,
        })
}
fn restriction_state(state: &mut LuaState) -> LuaResult<u32> {
    (if restriction(state)? { 2 } else { 0 }).into_stack(state)
}
