use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{encoding::json_to_lua_value, methods::*, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use serde_json::Value;
#[derive(Default)]
pub struct Journal {
    pub available: bool,
    pub offset: usize,
    pub suggestions: Vec<Value>,
    pub reward_by_entry: std::collections::BTreeMap<u32, Value>,
    pub last_activated: Option<u32>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    super::register_namespace(
        s,
        "C_AdventureJournal",
        &[
            ("CanBeShown", |s| {
                let show = sim(s)?.gameplay.adventure.available;
                show.into_stack(s)
            }),
            ("GetNumAvailableSuggestions", |s| {
                let n = sim(s)?.gameplay.adventure.suggestions.len();
                (n as u32).into_stack(s)
            }),
            ("GetPrimaryOffset", |s| {
                let n = sim(s)?.gameplay.adventure.offset;
                (n as u32).into_stack(s)
            }),
            ("SetPrimaryOffset", |s| {
                let n = u32::from_stack(s, 1)? as usize;
                let mut h = sim_mut(s)?;
                let j = &mut h.gameplay.adventure;
                j.offset = n.min(j.suggestions.len().saturating_sub(3));
                Ok(0)
            }),
            ("GetSuggestions", |s| {
                let Val::Table(t) = stack_val(s, 1) else {
                    return Err(lychee_lua_vm::runtime_error(
                        "expected suggestions output table",
                    ));
                };
                let h = sim(s)?;
                let j = &h.gameplay.adventure;
                let rows: Vec<_> = j
                    .suggestions
                    .iter()
                    .skip(j.offset)
                    .take(3)
                    .cloned()
                    .collect();
                drop(h);
                let n = s.gc.tables.get(t).unwrap().len(&s.gc.string_arena);
                for i in 1..=n {
                    table_set_num(s, t, i as f64, Val::Nil);
                }
                for (i, row) in rows.into_iter().enumerate() {
                    let v = json_to_lua_value(s, row);
                    table_set_num(s, t, (i + 1) as f64, v);
                }
                Ok(0)
            }),
            ("GetReward", |s| {
                let id = u32::from_stack(s, 1)?;
                let reward = sim(s)?
                    .gameplay
                    .adventure
                    .reward_by_entry
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                json_to_lua_value(s, reward).into_stack(s)
            }),
            ("ActivateEntry", |s| {
                let id = u32::from_stack(s, 1)?;
                let mut h = sim_mut(s)?;
                let j = &mut h.gameplay.adventure;
                if j.suggestions.iter().any(|row| {
                    row["id"].as_u64() == Some(id.into())
                        || row["entryID"].as_u64() == Some(id.into())
                }) {
                    j.last_activated = Some(id);
                }
                Ok(0)
            }),
        ],
    )
}
