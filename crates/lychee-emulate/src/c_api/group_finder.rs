mod battlefields;
mod list_roles;
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{encoding::json_to_lua_value, sim},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct GroupFinder {
    pub backfill: Option<(String, u32, u32)>,
    pub ready_check: Option<bool>,
    pub draft_fields: BTreeMap<String, String>,
    pub activities_requested: bool,
    pub lfg_categories: BTreeMap<u32, serde_json::Value>,
    pub activity_groups: BTreeMap<u32, (u32, String)>,
    pub activities: BTreeMap<u32, (u32, u32, serde_json::Value)>,
    pub search_results: Vec<u32>,
    pub ordered_dungeons: Vec<i32>,
    pub battleground_types: Vec<battlefields::Battleground>,
    pub world_queues: BTreeMap<u32, battlefields::WorldQueue>,
    pub vehicles: BTreeMap<u32, Vec<serde_json::Value>>,
    pub battlefield_flags: Vec<(f64, f64, String)>,
    pub hidden_locked_dungeons: BTreeSet<i32>,
    pub collapsed_dungeons: BTreeMap<i32, bool>,
    pub enabled_dungeons: BTreeMap<i32, bool>,
    pub locked_dungeons: BTreeMap<i32, u32>,
    pub censored_active_entry: bool,
    pub battlefield_slots: Option<u32>,
    pub battlefields: BTreeMap<u32, battlefields::Battlefield>,
    pub roles: [bool; 4],
    pub list_roles: [bool; 3],
    pub saved_list_roles: [bool; 3],
    pub active_listing: Option<serde_json::Value>,
    pub available_categories: BTreeMap<u32, u32>,
    pub authenticated_categories: BTreeSet<u32>,
    pub premade_disabled: bool,
    pub scenario_denial: Option<String>,
    pub party_slot: u32,
    pub party_category: u32,
    pub party_lfg: bool,
    pub complete: bool,
    pub teleport_allowed: bool,
    pub queues: BTreeMap<(u32, Option<u32>), Queue>,
    pub role_check: Option<RoleCheck>,
    pub dungeon_denial: Option<String>,
    pub group_denial: Option<String>,
    pub raid_denial: Option<String>,
    pub premade_denial: Option<String>,
    pub dungeon_disabled: bool,
    pub category_names: BTreeMap<u32, (String, u32)>,
    pub active_categories: BTreeSet<u32>,
    pub lfr_enabled: bool,
    pub deserter_expires: Option<f64>,
    pub applications: BTreeMap<u32, bool>,
    pub proposal: Option<Proposal>,
    pub scenarios: Vec<u32>,
}

#[derive(Default, Clone)]
pub struct Queue {
    pub in_party: bool,
    pub suspended: bool,
    pub queued: bool,
    pub no_partial_clear: bool,
    pub comment: String,
    pub slots: u32,
    pub leader: bool,
    pub tank: bool,
    pub healer: bool,
    pub damage: bool,
}
#[derive(Default, Copy, Clone)]
pub struct RoleCheck {
    pub slots: u32,
    pub members: u32,
    pub category: u32,
    pub dungeon: u32,
    pub battleground: bool,
}
#[derive(Default, Clone)]
pub struct Proposal {
    pub id: u32,
    pub kind: u32,
    pub subtype: u32,
    pub name: String,
    pub texture: String,
    pub role: String,
    pub responded: bool,
    pub total: u32,
    pub completed: u32,
    pub members: u32,
    pub leader: bool,
    pub holiday: bool,
    pub category: Option<u32>,
    pub silent: bool,
}
fn access(s: &mut LuaState, denial: fn(&GroupFinder) -> &Option<String>) -> LuaResult<u32> {
    let host = sim(s)?;
    let reason = denial(&host.gameplay.group_finder).clone();
    let allowed = reason.is_none();
    let reason = reason.or_else(|| {
        host.profile
            .source_family
            .is_mainline_family()
            .then(String::new)
    });
    drop(host);
    (allowed, reason).into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    battlefields::install(s)?;
    list_roles::install(s)?;
    let family = sim(s)?.profile.source_family;
    let categories = if family == crate::SourceFamily::Forever {
        8.0
    } else {
        7.0
    };
    s.set_global_val("NUM_LE_LFG_CATEGORYS", lychee_lua_vm::Val::Num(categories))?;
    s.register_function("GetLFGCategoryForID", |s| {
        let slot = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let g = &h.gameplay.group_finder;
        let category = if g.party_lfg && g.party_slot == slot {
            g.party_category
        } else {
            let mut matches = g
                .queues
                .keys()
                .filter_map(|(cat, id)| (*id == Some(slot)).then_some(*cat));
            let first = matches.next().unwrap_or_default();
            if matches.next().is_some() { 0 } else { first }
        };
        drop(h);
        category.into_stack(s)
    })?;
    s.register_function("IsPartyLFG", |s| {
        let v = sim(s)?.gameplay.group_finder.party_lfg;
        v.into_stack(s)
    })?;
    s.register_function("IsLFGComplete", |s| {
        let v = sim(s)?.gameplay.group_finder.complete;
        v.into_stack(s)
    })?;
    s.register_function("IsAllowedToUserTeleport", |s| {
        let v = sim(s)?.gameplay.group_finder.teleport_allowed;
        v.into_stack(s)
    })?;
    s.register_function("CanPartyLFGBackfill", |s| {
        let v = sim(s)?.gameplay.group_finder.backfill.is_some();
        v.into_stack(s)
    })?;
    s.register_function("GetPartyLFGBackfillInfo", |s| {
        let v = sim(s)?.gameplay.group_finder.backfill.clone();
        match v {
            Some(t) => t.into_stack(s),
            None => Ok(0),
        }
    })?;
    s.register_function("GetLFGReadyCheckUpdate", |s| {
        let v = sim(s)?.gameplay.group_finder.ready_check;
        (v.is_some(), v.unwrap_or(false)).into_stack(s)
    })?;
    s.register_function("GetPartyLFGID", |s| {
        let id = sim(s)?.gameplay.group_finder.party_slot;
        id.into_stack(s)
    })?;
    s.register_function("GetLFGRoleUpdate", |s| {
        let role = sim(s)?.gameplay.group_finder.role_check;
        let active = role.is_some();
        let r = role.unwrap_or_default();
        (active, r.slots, r.members).into_stack(s)?;
        (r.category, r.dungeon, r.battleground).into_stack(s)?;
        Ok(6)
    })?;
    s.register_function("GetLFGInfoServer", |s| {
        let category = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
        let id = Option::<u32>::from_stack(s, 2)?;
        let h = sim(s)?;
        let queues = &h.gameplay.group_finder.queues;
        let q = queues
            .get(&(category, id))
            .or_else(|| queues.get(&(category, None)))
            .cloned()
            .unwrap_or_default();
        drop(h);
        (
            q.in_party,
            q.suspended,
            q.queued && !q.suspended,
            q.no_partial_clear,
        )
            .into_stack(s)?;
        (
            lychee_lua_vm::Val::Nil,
            q.comment,
            q.slots,
            lychee_lua_vm::Val::Nil,
        )
            .into_stack(s)?;
        (q.leader, q.tank, q.healer, q.damage).into_stack(s)?;
        Ok(12)
    })?;
    s.register_function("GetLFGProposal", |s| {
        let row = sim(s)?.gameplay.group_finder.proposal.clone();
        let present = row.is_some();
        let row = row.unwrap_or_default();
        (present, row.id, row.kind, row.subtype).into_stack(s)?;
        (row.name, row.texture, row.role, row.responded).into_stack(s)?;
        (row.total, row.completed, row.members, row.leader).into_stack(s)?;
        (row.holiday, row.category, row.silent).into_stack(s)?;
        Ok(15)
    })?;
    s.register_function("GetLFGDeserterExpiration", |s| {
        let h = sim(s)?;
        let value = h
            .gameplay
            .group_finder
            .deserter_expires
            .filter(|at| *at > h.clock.seconds());
        drop(h);
        value.into_stack(s)
    })?;
    super::register_namespace(
        s,
        "C_LFGList",
        &[
            ("ClearCreationTextFields", |s| {
                crate::lua_api::sim_mut(s)?
                    .gameplay
                    .group_finder
                    .draft_fields
                    .clear();
                Ok(0)
            }),
            ("CopyActiveEntryInfoToCreationFields", |s| {
                let mut h = crate::lua_api::sim_mut(s)?;
                let g = &mut h.gameplay.group_finder;
                g.draft_fields = g
                    .active_listing
                    .as_ref()
                    .and_then(|v| v.as_object())
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                    .collect();
                Ok(0)
            }),
            ("GetLfgCategoryInfo", |s| {
                let id = u32::from_stack(s, 1)?;
                let v = sim(s)?
                    .gameplay
                    .group_finder
                    .lfg_categories
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                json_to_lua_value(s, v).into_stack(s)
            }),
            ("GetAvailableActivityGroups", |s| {
                let category = u32::from_stack(s, 1)?;
                let ids = sim(s)?
                    .gameplay
                    .group_finder
                    .activity_groups
                    .iter()
                    .filter(|(_, r)| r.0 == category)
                    .map(|(&id, _)| id)
                    .collect::<Vec<_>>();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("GetAvailableActivities", |s| {
                let cat = u32::from_stack(s, 1)?;
                let group = Option::<u32>::from_stack(s, 2)?.unwrap_or_default();
                let ids = sim(s)?
                    .gameplay
                    .group_finder
                    .activities
                    .iter()
                    .filter(|(_, r)| r.0 == cat && (group == 0 || r.1 == group))
                    .map(|(&id, _)| id)
                    .collect::<Vec<_>>();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("GetActivityInfoTable", |s| {
                let id = u32::from_stack(s, 1)?;
                let v = sim(s)?
                    .gameplay
                    .group_finder
                    .activities
                    .get(&id)
                    .map(|r| r.2.clone())
                    .unwrap_or_default();
                json_to_lua_value(s, v).into_stack(s)
            }),
            ("RequestAvailableActivities", |s| {
                crate::lua_api::sim_mut(s)?
                    .gameplay
                    .group_finder
                    .activities_requested = true;
                crate::lua_api::frame::event(s, "LFG_LIST_AVAILABILITY_UPDATE", &[])?;
                Ok(0)
            }),
            ("GetFilteredSearchResults", |s| {
                let rows = sim(s)?.gameplay.group_finder.search_results.clone();
                let n = rows.len() as u32;
                let v = json_to_lua_value(s, serde_json::json!(rows));
                (n, v).into_stack(s)
            }),
            ("IsPremadeGroupFinderEnabled", |s| {
                let enabled = !sim(s)?.gameplay.group_finder.premade_disabled;
                enabled.into_stack(s)
            }),
            ("GetNumApplications", |s| {
                let h = sim(s)?;
                let apps = &h.gameplay.group_finder.applications;
                let counts = (
                    apps.len() as u32,
                    apps.values().filter(|&&v| v).count() as u32,
                );
                drop(h);
                counts.into_stack(s)
            }),
        ],
    )?;
    s.register_function("GetLFDChoiceOrder", |s| {
        let a = serde_json::json!(sim(s)?.gameplay.group_finder.ordered_dungeons);
        json_to_lua_value(s, a).into_stack(s)
    })?;
    s.register_function("GetScenariosChoiceOrder", |s| {
        let rows = serde_json::json!(sim(s)?.gameplay.group_finder.scenarios);
        json_to_lua_value(s, rows).into_stack(s)
    })?;
    super::register_namespace(
        s,
        "C_LFGInfo",
        &[
            ("GetLFDLockStates", |s| {
                let h = sim(s)?;
                let g = &h.gameplay.group_finder;
                let rows:Vec<_>=g.locked_dungeons.iter().map(|(id,r)|serde_json::json!({"lfgID":id,"reason":r,"hideEntry":g.hidden_locked_dungeons.contains(id)})).collect();
                drop(h);
                json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
            }),
            ("IsGroupFinderEnabled", |s| {
                let v = sim(s)?.gameplay.premade_group_finder_style.unwrap_or(1) != 0;
                v.into_stack(s)
            }),
            ("CanPlayerUseScenarioFinder", |s| {
                access(s, |g| &g.scenario_denial)
            }),
            ("CanPlayerUseLFD", |s| access(s, |g| &g.dungeon_denial)),
            ("CanPlayerUseLFR", |s| access(s, |g| &g.raid_denial)),
            ("CanPlayerUseGroupFinder", |s| {
                access(s, |g| &g.group_denial)
            }),
            ("CanPlayerUsePremadeGroup", |s| {
                access(s, |g| &g.premade_denial)
            }),
            ("IsLFREnabled", |s| {
                let v = sim(s)?.gameplay.group_finder.lfr_enabled;
                v.into_stack(s)
            }),
            ("IsLFDEnabled", |s| {
                let enabled = !sim(s)?.gameplay.group_finder.dungeon_disabled;
                enabled.into_stack(s)
            }),
            ("IsLFGModeActiveForCategory", |s| {
                let category = u32::from_stack(s, 1)?;
                let active = sim(s)?
                    .gameplay
                    .group_finder
                    .active_categories
                    .contains(&category);
                active.into_stack(s)
            }),
            ("GetLFGCategoryInfo", |s| {
                let id = u32::from_stack(s, 1)?;
                let value = sim(s)?
                    .gameplay
                    .group_finder
                    .category_names
                    .get(&id)
                    .map(|(name, order)| serde_json::json!({"name":name,"order":order}))
                    .unwrap_or_default();
                json_to_lua_value(s, value).into_stack(s)
            }),
        ],
    )
}
