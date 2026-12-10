// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_weather.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Clone, Copy, Default)]
pub struct WeatherState {
    pub weather_type: u8,
    pub intensity: f64,
}

fn get_current_weather(state: &mut LuaState) -> LuaResult<u32> {
    let weather = sim(state)?.gameplay.weather;
    lua_values!(
        state,
        lua_record!(state, {
            "type" => weather.weather_type,
            "intensity" => weather.intensity,
        }),
    )
}
c_ns_fns! { install, "C_Weather";
    "GetCurrentWeather" => get_current_weather,
}
