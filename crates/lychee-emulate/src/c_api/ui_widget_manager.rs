use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde::Serialize;
use std::collections::BTreeMap;

pub struct WidgetSets {
    pub top_center: u32,
    pub below_minimap: u32,
    pub power_bar: u32,
    pub objective_tracker: u32,
    pub sets: BTreeMap<u32, WidgetSet>,
}

impl Default for WidgetSets {
    fn default() -> Self {
        Self {
            top_center: 1,
            below_minimap: 2,
            power_bar: 283,
            objective_tracker: 240,
            sets: BTreeMap::new(),
        }
    }
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSet {
    pub layout_direction: u32,
    pub vertical_padding: f64,
    #[serde(skip)]
    pub widgets: Vec<Widget>,
}

#[derive(Default, Serialize)]
pub struct Widget {
    #[serde(rename = "widgetID")]
    pub id: u32,
    #[serde(rename = "widgetType")]
    pub kind: u32,
    #[serde(rename = "unitToken")]
    pub unit: Option<String>,
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_UIWidgetManager",
        &[
            ("GetTopCenterWidgetSetID", |s| {
                let id = sim(s)?.gameplay.widget_sets.top_center;
                id.into_stack(s)
            }),
            ("GetBelowMinimapWidgetSetID", |s| {
                let id = sim(s)?.gameplay.widget_sets.below_minimap;
                id.into_stack(s)
            }),
            ("GetPowerBarWidgetSetID", |s| {
                let id = sim(s)?.gameplay.widget_sets.power_bar;
                id.into_stack(s)
            }),
            ("GetObjectiveTrackerWidgetSetID", |s| {
                let id = sim(s)?.gameplay.widget_sets.objective_tracker;
                id.into_stack(s)
            }),
            ("GetWidgetSetInfo", |s| {
                let id = u32::from_stack(s, 1)?;
                let value = serde_json::json!(sim(s)?.gameplay.widget_sets.sets.get(&id));
                json_to_lua_value(s, value).into_stack(s)
            }),
            ("GetAllWidgetsBySetID", |s| {
                let id = u32::from_stack(s, 1)?;
                let host = sim(s)?;
                let mut rows = Vec::new();
                if let Some(set) = host.gameplay.widget_sets.sets.get(&id) {
                    for widget in &set.widgets {
                        let mut row = serde_json::json!(widget);
                        row["widgetSetID"] = id.into();
                        rows.push(row);
                    }
                }
                drop(host);
                json_to_lua_value(s, rows.into()).into_stack(s)
            }),
        ],
    )
}
