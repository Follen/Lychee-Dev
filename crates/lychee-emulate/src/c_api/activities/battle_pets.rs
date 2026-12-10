// The active battle roster is indexed by owner and the one-based pet slot.
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum QueueState {
    #[default]
    Idle,
    Queued,
    Suspended,
    Proposal,
    Entry,
}
#[derive(Default, Clone, Copy)]
pub struct Matchmaking {
    pub status: QueueState,
    pub can_accept: bool,
    pub estimated_time: u32,
    pub queued_at: f64,
}
impl QueueState {
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Idle => return None,
            Self::Queued => "queued",
            Self::Suspended => "suspended",
            Self::Proposal => "proposal",
            Self::Entry => "entry",
        })
    }
}
#[derive(Default, Clone)]
pub struct Pet {
    pub name: String,
    pub species_name: String,
    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub speed: u32,
    pub level: u32,
    pub pet_type: u32,
    pub species: u32,
    pub icon: u32,
    pub quality: u32,
    pub xp: u32,
    pub max_xp: u32,
}
fn entry(s: &LuaState) -> LuaResult<Option<Pet>> {
    let owner = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
    let slot = Option::<u32>::from_stack(s, 2)?.unwrap_or_default();
    Ok(sim(s)?.gameplay.battle_roster.get(&(owner, slot)).cloned())
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_PetBattles",
        &[
            ("GetPVPMatchmakingInfo", |s| {
                let q = sim(s)?.gameplay.pet_matchmaking;
                (
                    q.status.label().map(str::to_owned),
                    q.estimated_time,
                    q.queued_at,
                )
                    .into_stack(s)
            }),
            ("CanAcceptQueuedPVPMatch", |s| {
                let q = sim(s)?.gameplay.pet_matchmaking;
                (q.status == QueueState::Proposal && q.can_accept).into_stack(s)
            }),
            ("StartPVPMatchmaking", |s| {
                let started = {
                    let mut h = sim_mut(s)?;
                    let now = h.clock.seconds();
                    let q = &mut h.gameplay.pet_matchmaking;
                    if q.status != QueueState::Idle {
                        false
                    } else {
                        q.queued_at = now;
                        q.status = QueueState::Queued;
                        true
                    }
                };
                if started {
                    crate::lua_api::frame::event(s, "PET_BATTLE_QUEUE_STATUS", &[])?;
                }
                Ok(0)
            }),
            ("StopPVPMatchmaking", |s| leave_queue(s, false)),
            ("DeclineQueuedPVPMatch", |s| leave_queue(s, true)),
            ("AcceptQueuedPVPMatch", |s| {
                let accepted = {
                    let mut h = sim_mut(s)?;
                    let q = &mut h.gameplay.pet_matchmaking;
                    if q.status != QueueState::Proposal || !q.can_accept {
                        false
                    } else {
                        q.status = QueueState::Entry;
                        q.can_accept = false;
                        true
                    }
                };
                if accepted {
                    crate::lua_api::frame::event(s, "PET_BATTLE_QUEUE_PROPOSAL_ACCEPTED", &[])?;
                }
                Ok(0)
            }),
            ("GetHealth", |s| {
                entry(s)?.map_or(0, |p| p.health).into_stack(s)
            }),
            ("GetMaxHealth", |s| {
                entry(s)?.map_or(0, |p| p.max_health).into_stack(s)
            }),
            ("GetPower", |s| {
                entry(s)?.map_or(0, |p| p.power).into_stack(s)
            }),
            ("GetSpeed", |s| {
                entry(s)?.map_or(0, |p| p.speed).into_stack(s)
            }),
            ("GetLevel", |s| {
                entry(s)?.map_or(0, |p| p.level).into_stack(s)
            }),
            ("GetPetType", |s| {
                entry(s)?.map_or(0, |p| p.pet_type).into_stack(s)
            }),
            ("GetPetSpeciesID", |s| {
                entry(s)?.map_or(0, |p| p.species).into_stack(s)
            }),
            ("GetIcon", |s| entry(s)?.map_or(0, |p| p.icon).into_stack(s)),
            ("GetBreedQuality", |s| {
                entry(s)?.map_or(0, |p| p.quality).into_stack(s)
            }),
            ("GetXP", |s| {
                let p = entry(s)?.unwrap_or_default();
                (p.xp, p.max_xp).into_stack(s)
            }),
            ("GetName", |s| {
                let p = entry(s)?;
                match p {
                    Some(p) => (p.name, p.species_name).into_stack(s),
                    None => Ok(0),
                }
            }),
            ("GetActivePet", |s| {
                let owner = u32::from_stack(s, 1)?;
                let slot = sim(s)?.gameplay.active_battle_pets.get(&owner).copied();
                slot.into_stack(s)
            }),
        ],
    )
}

fn leave_queue(s: &mut LuaState, proposal: bool) -> LuaResult<u32> {
    let left = {
        let mut h = sim_mut(s)?;
        let q = &mut h.gameplay.pet_matchmaking;
        if q.status == QueueState::Idle || (proposal && q.status != QueueState::Proposal) {
            false
        } else {
            *q = Default::default();
            true
        }
    };
    if left {
        if proposal {
            crate::lua_api::frame::event(s, "PET_BATTLE_QUEUE_PROPOSAL_DECLINED", &[])?;
        }
        crate::lua_api::frame::event(s, "PET_BATTLE_QUEUE_STATUS", &[])?;
    }
    Ok(0)
}
