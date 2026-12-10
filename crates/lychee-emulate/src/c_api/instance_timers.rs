use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{frame, sim, sim_mut},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, vm::state::LuaState};
use std::collections::BTreeMap;
#[derive(Default)]
pub struct Timers {
    pub saved_bosses: Vec<(String, u32, f64)>,
    pub saved: Vec<SavedInstance>,
    pub elapsed: BTreeMap<u32, Elapsed>,
    pub mirrors: Vec<Mirror>,
    pub abandon_vote: Option<(f64, f64)>,
    pub release_deadline: Option<f64>,
    pub raid_info_requested: bool,
}
#[derive(Default, Clone)]
pub struct SavedInstance {
    pub name: String,
    pub id: u32,
    pub reset_at: f64,
    pub difficulty: u32,
    pub locked: bool,
    pub extended: bool,
    pub high_id: u32,
    pub raid: bool,
    pub max_players: u32,
    pub difficulty_name: String,
    pub encounters: u32,
    pub cleared: u32,
    pub extend_disabled: bool,
    pub instance_id: u32,
}
#[derive(Default)]
pub struct Elapsed {
    pub name: String,
    pub started_at: f64,
    pub kind: u32,
}
#[derive(Default, Clone)]
pub struct Mirror {
    pub name: String,
    pub value: f64,
    pub maximum: f64,
    pub scale: f64,
    pub paused: bool,
    pub label: String,
    pub spell: u32,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if sim(s)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            s,
            "C_InstanceEncounter",
            &[("IsEncounterInProgress", |s| {
                let active = sim(s)?.encounter_active;
                active.into_stack(s)
            })],
        )?;
        super::register_namespace(
            s,
            "C_SeasonInfo",
            &[
                ("GetCurrentDisplaySeasonExpansion", |s| {
                    let expansion = sim(s)?.gameplay.display_season_expansion;
                    expansion.into_stack(s)
                }),
                ("GetCurrentDisplaySeasonID", |s| {
                    let id = sim(s)?.gameplay.display_season_id;
                    id.into_stack(s)
                }),
            ],
        )?;
    }
    s.register_function("GetNumSavedWorldBosses", |s| {
        let n = sim(s)?.gameplay.instance_timers.saved_bosses.len() as u32;
        n.into_stack(s)
    })?;
    s.register_function("GetSavedWorldBossInfo", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let row = index
            .checked_sub(1)
            .and_then(|i| h.gameplay.instance_timers.saved_bosses.get(i as usize))
            .map(|(name, id, at)| (name.clone(), *id, (at - h.clock.seconds()).max(0.)));
        drop(h);
        match row {
            Some(r) => r.into_stack(s),
            None => Ok(0),
        }
    })?;
    s.register_function("GetNumSavedInstances", |s| {
        let n = sim(s)?.gameplay.instance_timers.saved.len() as u32;
        n.into_stack(s)
    })?;
    s.register_function("GetSavedInstanceInfo", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let Some(r) = index
            .checked_sub(1)
            .and_then(|i| h.gameplay.instance_timers.saved.get(i as usize))
            .cloned()
        else {
            return Ok(0);
        };
        let remaining = (r.reset_at - h.clock.seconds()).max(0.);
        drop(h);
        (r.name, r.id, remaining, r.difficulty).into_stack(s)?;
        (r.locked, r.extended, r.high_id, r.raid).into_stack(s)?;
        (r.max_players, r.difficulty_name, r.encounters, r.cleared).into_stack(s)?;
        (r.extend_disabled, r.instance_id).into_stack(s)?;
        Ok(14)
    })?;
    s.register_function("GetWorldElapsedTimers", |s| {
        let ids = sim(s)?
            .gameplay
            .instance_timers
            .elapsed
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let n = ids.len();
        for id in ids {
            id.into_stack(s)?;
        }
        Ok(n as u32)
    })?;
    s.register_function("GetWorldElapsedTime", |s| {
        let id = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let row = h.gameplay.instance_timers.elapsed.get(&id).map(|r| {
            (
                r.name.clone(),
                (h.clock.seconds() - r.started_at).max(0.),
                r.kind,
            )
        });
        drop(h);
        match row {
            Some(r) => r.into_stack(s),
            None => Ok(0),
        }
    })?;
    s.register_function("GetReleaseTimeRemaining", |s| {
        let h = sim(s)?;
        let remaining = h
            .gameplay
            .instance_timers
            .release_deadline
            .map_or(0., |at| {
                if at < 0. {
                    -1.
                } else {
                    (at - h.clock.seconds()).max(0.)
                }
            });
        drop(h);
        remaining.into_stack(s)
    })?;
    s.register_function("GetMirrorTimerInfo", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let r = index
            .checked_sub(1)
            .and_then(|i| h.gameplay.instance_timers.mirrors.get(i as usize))
            .cloned()
            .unwrap_or_else(|| Mirror {
                name: "UNKNOWN".into(),
                ..Default::default()
            });
        drop(h);
        (r.name, r.value, r.maximum, r.scale).into_stack(s)?;
        (u32::from(r.paused), r.label, r.spell).into_stack(s)?;
        Ok(7)
    })?;
    s.register_function("RequestRaidInfo", |s| {
        sim_mut(s)?.gameplay.instance_timers.raid_info_requested = true;
        frame::event(s, "UPDATE_INSTANCE_INFO", &[])?;
        Ok(0)
    })?;
    super::register_namespace(
        s,
        "C_PartyInfo",
        &[
            ("GetInstanceAbandonVoteTime", |s| {
                let h = sim(s)?;
                let pair = h.gameplay.instance_timers.abandon_vote.map_or(
                    (0., 0.),
                    |(start, duration)| {
                        (
                            duration,
                            (start + duration - h.clock.seconds()).clamp(0., duration.max(0.)),
                        )
                    },
                );
                drop(h);
                pair.into_stack(s)
            }),
            ("IsCrossFactionParty", |s| {
                let v = sim(s)?.gameplay.group.cross_faction;
                v.into_stack(s)
            }),
        ],
    )
}
