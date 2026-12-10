// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_voice_chat_devices.rs, GPL-3.0-only).
use super::*;
#[derive(Debug, Clone)]
pub struct VoiceAudioDevice {
    pub device_id: String,
    pub display_name: String,
    pub is_active: bool,
    pub is_system_default: bool,
    pub is_comms_default: bool,
}
fn input_devices(state: &mut LuaState) -> LuaResult<u32> {
    let devices = borrow_state(state)?.gameplay.voice.input_devices.clone();
    push_devices(state, devices)
}

fn output_devices(state: &mut LuaState) -> LuaResult<u32> {
    let devices = borrow_state(state)?.gameplay.voice.output_devices.clone();
    push_devices(state, devices)
}

fn push_devices(state: &mut LuaState, devices: Option<Vec<VoiceAudioDevice>>) -> LuaResult<u32> {
    let Some(devices) = devices else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let list = create_table(state);
    state.push(list);
    let Val::Table(array) = list else {
        unreachable!()
    };
    for (index, device) in devices.iter().enumerate() {
        let row = create_table(state);
        table_set_num(state, array, (index + 1) as f64, row);
        write_device(state, row, device);
    }
    Ok(1)
}

fn write_device(state: &mut LuaState, row: Val, device: &VoiceAudioDevice) {
    for (field, value) in [
        ("deviceID", &device.device_id),
        ("displayName", &device.display_name),
    ] {
        let value = create_string(state, value);
        table_set(state, row, field, value);
    }
    for (field, value) in [
        ("isActive", device.is_active),
        ("isSystemDefault", device.is_system_default),
        ("isCommsDefault", device.is_comms_default),
    ] {
        table_set(state, row, field, Val::Bool(value));
    }
}

fn select_device(devices: &mut Option<Vec<VoiceAudioDevice>>, id: &str) -> bool {
    let Some(devices) = devices else { return false };
    if !devices
        .iter()
        .any(|device| device.device_id == id && !device.is_active)
    {
        return false;
    }
    for device in devices {
        device.is_active = device.device_id == id;
    }
    true
}

fn set_input_device(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if select_device(&mut sim.gameplay.voice.input_devices, &id) {
        drop(sim);
        super::settings::write_cvar(state, "VoiceInputDevice", id)?;
        crate::lua_api::frame::event(state, "VOICE_CHAT_ACTIVE_INPUT_DEVICE_UPDATED", &[])?;
    }
    Ok(0)
}

fn set_output_device(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if select_device(&mut sim.gameplay.voice.output_devices, &id) {
        drop(sim);
        super::settings::write_cvar(state, "VoiceOutputDevice", id)?;
        crate::lua_api::frame::event(state, "VOICE_CHAT_ACTIVE_OUTPUT_DEVICE_UPDATED", &[])?;
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    crate::c_api::register_namespace(
        state,
        "C_VoiceChat",
        &[
            ("GetAvailableInputDevices", input_devices),
            ("GetAvailableOutputDevices", output_devices),
            ("SetInputDevice", set_input_device),
            ("SetOutputDevice", set_output_device),
        ],
    )
}
