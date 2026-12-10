// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_weather.rs, GPL-3.0-only).
use crate::lua_api::methods::create_table_with_fields;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Copy, Default)]
pub struct WeatherState {
    pub weather_type: u8,
    pub intensity: f64,
}

fn get_current_weather(state: &mut LuaState) -> LuaResult<u32> {
    let weather = sim(state)?.gameplay.weather;
    let info = create_table_with_fields(
        state,
        &[
            ("type", Val::Num(f64::from(weather.weather_type))),
            ("intensity", Val::Num(weather.intensity)),
        ],
    );
    state.push(info);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Weather",
        &[("GetCurrentWeather", get_current_weather)],
    )
}
