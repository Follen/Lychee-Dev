// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_ping_texture_kits.rs, c_ping_cooldown, GPL-3.0-only).
use super::set_table_array;
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
const INVALID_PING_TYPE: &str =
    "C_Ping.GetTextureKitForType: ping type must be a finite i32 integer";
#[derive(Default)]
pub struct Ping {
    pub enabled: bool,
    pub radial_frame: Option<u64>,
    pub by_type: std::collections::BTreeMap<i32, String>,
    pub rows: Vec<PingDefaultOption>,
    pub interval: PingInterval,
}
#[derive(Default, Clone, Copy)]
pub struct PingInterval {
    pub start_time_ms: u32,
    pub end_time_ms: u32,
}
#[derive(Debug, Clone)]
pub struct PingDefaultOption {
    pub ping_type: i32,
    pub order_index: i32,
    pub ui_texture_kit_id: String,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        super::register_namespace(
            state,
            "C_PingSecure",
            &[
                ("CreateFrame", create_radial),
                ("SetPingRadialWheelCreatedCallback", |s| {
                    set_callback(s, "radial")
                }),
                ("SetPingPinFrameAddedCallback", |s| {
                    set_callback(s, "pinAdded")
                }),
                ("SetPingPinFrameRemovedCallback", |s| {
                    set_callback(s, "pinRemoved")
                }),
                ("SetPingPinFrameScreenClampStateUpdatedCallback", |s| {
                    set_callback(s, "pinClamp")
                }),
                ("SetSendMacroPingCallback", |s| set_callback(s, "macro")),
                ("SetTogglePingListenerCallback", |s| {
                    set_callback(s, "toggle")
                }),
                ("SetPendingPingOffScreenCallback", |s| {
                    set_callback(s, "offscreen")
                }),
                ("SetPingCooldownStartedCallback", |s| {
                    set_callback(s, "cooldown")
                }),
            ],
        )?;
    }
    super::register_namespace(
        state,
        "C_Ping",
        &[
            ("IsPingSystemEnabled", |s| {
                let v = borrow_state(s)?.gameplay.ping.enabled;
                s.push(Val::Bool(v));
                Ok(1)
            }),
            ("GetTextureKitForType", query_texture_kit),
            ("GetDefaultPingOptions", get_default_ping_options),
            ("GetCooldownInfo", get_cooldown_info),
        ],
    )
}
fn query_texture_kit(state: &mut LuaState) -> LuaResult<u32> {
    // AllowedWhenUntainted: authenticate before validation or any map lookup.
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let kind = read_ping_type(value)?;
    let kit = borrow_state(state)?
        .gameplay
        .ping
        .by_type
        .get(&kind)
        .cloned()
        .ok_or_else(|| {
            runtime_error(format!(
                "unmapped ping type {kind}: host-supplied mapping required"
            ))
        })?;
    let result = create_string(state, &kit);
    state.push(result);
    Ok(1)
}

fn read_ping_type(value: Val) -> LuaResult<i32> {
    let Val::Num(number) = value else {
        return Err(runtime_error(INVALID_PING_TYPE));
    };
    let in_range = (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number);
    let represented = number.is_finite() && number.fract() == 0.0 && in_range;
    if !represented {
        return Err(runtime_error(INVALID_PING_TYPE));
    }
    Ok(number as i32)
}

fn get_default_ping_options(state: &mut LuaState) -> LuaResult<u32> {
    let rows = borrow_state(state)?.gameplay.ping.rows.clone();
    let options = create_table_with_capacity(state, rows.len());
    for (index, row) in rows.iter().enumerate() {
        let option = create_table_with_capacity(state, 3);
        table_set_static(state, option, "type", Val::Num(f64::from(row.ping_type)));
        table_set_static(
            state,
            option,
            "orderIndex",
            Val::Num(f64::from(row.order_index)),
        );
        let kit = create_string(state, &row.ui_texture_kit_id);
        table_set_static(state, option, "uiTextureKitID", kit);
        set_table_array(state, options, index as i64 + 1, option);
    }
    state.push(options);
    Ok(1)
}
fn get_cooldown_info(state: &mut LuaState) -> LuaResult<u32> {
    let interval = borrow_state(state)?.gameplay.ping.interval;
    // Release the provider borrow before allocating; root the fresh DTO before keys.
    let info = create_table(state);
    state.push(info);
    let start = Val::Num(f64::from(interval.start_time_ms));
    table_set_static(state, info, "startTimeMs", start);
    table_set_static(
        state,
        info,
        "endTimeMs",
        Val::Num(f64::from(interval.end_time_ms)),
    );
    Ok(1)
}

fn set_callback(state: &mut LuaState, key: &'static str) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state) {
        return Ok(0);
    }
    let callback = stack_val(state, 1);
    if !matches!(callback, Val::Function(_) | Val::Nil) {
        return Err(runtime_error("expected a ping callback"));
    }
    let callbacks = registry_table_or_create(state, "ping.callbacks");
    table_set_static(state, callbacks, key, callback);
    Ok(0)
}

fn create_radial(state: &mut LuaState) -> LuaResult<u32> {
    if !lychee_lua_vm::api::state_is_secure(state)
        || borrow_state(state)?.gameplay.ping.radial_frame.is_some()
    {
        return Ok(0);
    }
    let parent = borrow_state(state)?
        .widgets
        .get_id_by_name("WorldFrame")
        .ok_or_else(|| runtime_error("missing WorldFrame for radial wheel"))?;
    let (id, obj) = crate::lua_api::frame::allocate(state, "Frame", None, Some(parent))?;
    {
        use crate::widget::AnchorPoint;
        let mut host = borrow_state_mut(state)?;
        let f = host.widgets.get_mut(id).unwrap();
        f.set_size(10.0, 10.0);
        f.set_point(
            AnchorPoint::Center,
            Some(parent as usize),
            AnchorPoint::BottomLeft,
            0.,
            0.,
        );
        host.widgets.add_anchor_dependent(parent, id);
        host.gameplay.ping.radial_frame = Some(id);
    }
    let callbacks = registry_table_or_create(state, "ping.callbacks");
    let callback = table_get_static(state, callbacks, "radial");
    if !callback.is_nil() {
        call_function_state(state, callback, &[obj])?;
    }
    Ok(0)
}
