// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/quest_choice.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
#[derive(Default)]
pub struct QuestChoice {
    pub id: u32,
    pub question: String,
    pub options: Vec<OptionInfo>,
}
#[derive(Clone)]
pub struct OptionInfo {
    pub response_id: u32,
    pub answer: String,
    pub description: String,
    pub icon: u32,
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let value = sim(s)?
        .gameplay
        .quest_choice
        .as_ref()
        .map(|q| (q.id, q.question.clone(), q.options.len() as u32));
    match value {
        Some(v) => v.into_stack(s),
        None => Ok(0),
    }
}
fn option(s: &mut LuaState) -> LuaResult<u32> {
    let i = u32::from_stack(s, 1)?;
    let value = sim(s)?
        .gameplay
        .quest_choice
        .as_ref()
        .and_then(|q| q.options.get(i as usize))
        .cloned();
    match value {
        Some(o) => (o.response_id, o.answer, o.description, o.icon).into_stack(s),
        None => Ok(0),
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_QuestChoice",
        &[
            ("GetQuestChoiceInfo", info),
            ("GetQuestChoiceOptionInfo", option),
            ("CloseQuestChoice", |s| {
                let mut host = sim_mut(s)?;
                host.gameplay.quest_choice = None;
                host.gameplay.quest_choice_response = None;
                Ok(0)
            }),
            ("SendQuestChoiceResponse", |s| {
                let id = u32::from_stack(s, 1)?;
                sim_mut(s)?.gameplay.quest_choice_response = Some(id);
                Ok(0)
            }),
        ],
    )
}
