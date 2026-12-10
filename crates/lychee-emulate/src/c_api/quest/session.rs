// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_quest_session, GPL-3.0-only).
use crate::{
    bridge::{FromStack, TableBuilder},
    lua_api::{sim as borrow_state, sim_mut as borrow_state_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
// Retail 70783 and Forever 70707 QuestSessionConstantsDocumentation.lua:13–16.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Command {
    #[default]
    None = 0,
    Start = 1,
    Stop = 2,
    Active = 3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    None,
    Eligible,
    Waiting,
    Member,
    Owner,
}

#[derive(Clone, Debug, Default)]
pub struct QuestSession {
    pub phase: Phase,
    pub pending: Command,
    pub enabled: bool,
    pub begin_details: Option<BeginDetails>,
    pub begin_response: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct BeginDetails {
    pub name: String,
    pub guid: String,
}

impl QuestSession {
    fn exists(&self) -> bool {
        matches!(self.phase, Phase::Waiting | Phase::Member | Phase::Owner)
    }

    fn joined(&self) -> bool {
        matches!(self.phase, Phase::Member | Phase::Owner)
    }

    fn can_start(&self) -> bool {
        self.enabled && self.phase == Phase::Eligible && self.pending == Command::None
    }

    fn can_stop(&self) -> bool {
        self.enabled && self.phase == Phase::Owner && self.pending == Command::None
    }

    // INFERRED (R88h144): the native offer tests Start, then Stop, then joined.
    fn available(&self) -> Command {
        if !self.enabled {
            return Command::None;
        }
        if self.can_start() {
            Command::Start
        } else if self.can_stop() {
            Command::Stop
        } else if self.joined() {
            Command::Active
        } else {
            Command::None
        }
    }
}

// QuestSessionDocumentation.lua:10–100, Retail 70783 and Forever 70707.
const QUERIES: [(&str, lychee_lua_vm::RustFn); 7] = [
    ("CanStart", |s| push_read(s, |q| Val::Bool(q.can_start()))),
    ("CanStop", |s| push_read(s, |q| Val::Bool(q.can_stop()))),
    ("Exists", |s| push_read(s, |q| Val::Bool(q.exists()))),
    ("HasJoined", |s| push_read(s, |q| Val::Bool(q.joined()))),
    ("HasPendingCommand", |s| {
        push_read(s, |q| Val::Bool(q.pending != Command::None))
    }),
    ("GetPendingCommand", |s| {
        push_read(s, |q| Val::Num(q.pending as u8 as f64))
    }),
    ("GetAvailableSessionCommand", |s| {
        push_read(s, |q| Val::Num(q.available() as u8 as f64))
    }),
];

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(state, "C_QuestSession", &QUERIES)?;
    crate::c_api::register_namespace(
        state,
        "C_QuestSession",
        &[
            ("GetProposedMaxLevelForSession", proposed_level),
            ("GetSessionBeginDetails", begin_details),
            ("RequestSessionStart", request_start),
            ("RequestSessionStop", request_stop),
            ("SendSessionBeginResponse", send_begin_response),
        ],
    )
}
fn proposed_level(state: &mut LuaState) -> LuaResult<u32> {
    let s = borrow_state(state)?;
    let level = s
        .world
        .units
        .iter()
        .filter(|(k, _)| k.as_str() == "player" || k.starts_with("party"))
        .map(|(_, unit)| unit.level)
        .min()
        .unwrap_or_default();
    drop(s);
    state.push(Val::Num(f64::from(level)));
    Ok(1)
}
fn request_start(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let session = &mut sim.gameplay.quest_session;
    if session.can_start() {
        session.pending = Command::Start;
    }
    Ok(0)
}

// INFERRED: stopping, like starting, waits for a host lifecycle response.
fn request_stop(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let session = &mut sim.gameplay.quest_session;
    if session.can_stop() {
        session.pending = Command::Stop;
    }
    Ok(0)
}

fn push_read(state: &mut LuaState, read: fn(&QuestSession) -> Val) -> LuaResult<u32> {
    let value = read(&borrow_state(state)?.gameplay.quest_session);
    state.push(value);
    Ok(1)
}

fn begin_details(state: &mut LuaState) -> LuaResult<u32> {
    let details = borrow_state(state)?
        .gameplay
        .quest_session
        .begin_details
        .clone();
    let value = match details {
        Some(details) => TableBuilder::new(state)
            .set("name", details.name)?
            .set("guid", details.guid)?
            .build(),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}

fn send_begin_response(state: &mut LuaState) -> LuaResult<u32> {
    let response = bool::from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if sim.gameplay.quest_session.begin_details.is_some() {
        sim.gameplay.quest_session.begin_response = Some(response);
    }
    Ok(0)
}
