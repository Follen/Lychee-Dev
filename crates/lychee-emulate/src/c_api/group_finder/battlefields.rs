// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (battlefield_lfg_probes, GPL-3.0-only).
use super::*;
#[derive(Clone, Default)]
pub struct Battlefield {
    pub status: String,
    pub name: String,
    pub team_size: u32,
    pub registered: bool,
    pub suspended: bool,
    pub queue_type: u32,
    pub eligible: bool,
    pub waiting: bool,
    pub solo: bool,
    pub expiration: Option<f64>,
}
#[derive(Default, Clone)]
pub struct WorldQueue {
    pub status: String,
    pub map_name: String,
    pub id: u32,
    pub expires: f64,
    pub average_wait: f64,
    pub queued_time: f64,
    pub suspended: bool,
}
#[derive(Default, Clone)]
pub struct Battleground {
    pub name: String,
    pub can_enter: bool,
    pub holiday: bool,
    pub random: bool,
    pub id: u32,
    pub description: String,
    pub map: u32,
    pub players: u32,
    pub game_type: u32,
    pub texture: String,
    pub short: String,
    pub long: String,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    s.register_function("GetWorldPVPQueueStatus", |s| {
        let i = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let q = h
            .gameplay
            .group_finder
            .world_queues
            .get(&i)
            .cloned()
            .unwrap_or_else(|| WorldQueue {
                status: "none".into(),
                ..Default::default()
            });
        drop(h);
        (q.status, q.map_name, q.id, q.expires).into_stack(s)?;
        (q.average_wait, q.queued_time, q.suspended).into_stack(s)?;
        Ok(7)
    })?;
    s.register_function("GetNumBattlegroundTypes", |s| {
        let n = sim(s)?.gameplay.group_finder.battleground_types.len() as u32;
        n.into_stack(s)
    })?;
    s.register_function("GetBattlegroundInfo", |s| {
        let i = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let r = i
            .checked_sub(1)
            .and_then(|i| h.gameplay.group_finder.battleground_types.get(i as usize))
            .cloned();
        drop(h);
        let Some(r) = r else { return Ok(0) };
        (r.name, r.can_enter, r.holiday, r.random).into_stack(s)?;
        (r.id, r.description, r.map, r.players).into_stack(s)?;
        (r.game_type, r.texture, r.short, r.long).into_stack(s)?;
        Ok(12)
    })?;
    s.register_function("GetBattlefieldPortExpiration", |s| {
        let i = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let v = h
            .gameplay
            .group_finder
            .battlefields
            .get(&i)
            .and_then(|b| b.expiration)
            .map_or(0., |at| (at - h.clock.seconds()).max(0.));
        drop(h);
        v.into_stack(s)
    })?;
    s.register_function("GetNumBattlefieldFlagPositions", |s| {
        let n = sim(s)?.gameplay.group_finder.battlefield_flags.len() as u32;
        n.into_stack(s)
    })?;
    s.register_function("GetBattlefieldFlagPosition", |s| {
        let i = u32::from_stack(s, 1)?;
        let row = i.checked_sub(1).and_then(|i| {
            sim(s)
                .ok()?
                .gameplay
                .group_finder
                .battlefield_flags
                .get(i as usize)
                .cloned()
        });
        match row {
            Some(t) => t.into_stack(s),
            None => Ok(0),
        }
    })?;
    s.register_function("GetMaxBattlefieldID", |s| {
        let h = sim(s)?;
        let g = &h.gameplay.group_finder;
        let max = g
            .battlefield_slots
            .unwrap_or(3)
            .max(g.battlefields.keys().next_back().copied().unwrap_or(0));
        drop(h);
        max.into_stack(s)
    })?;
    s.register_function("GetBattlefieldStatus", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let row = h.gameplay.group_finder.battlefields.get(&index).cloned();
        drop(h);
        let r = row.unwrap_or_else(|| Battlefield {
            status: "none".into(),
            eligible: true,
            ..Default::default()
        });
        (r.status, r.name, r.team_size, r.registered).into_stack(s)?;
        (r.suspended, r.queue_type, r.registered, r.eligible).into_stack(s)?;
        (
            r.waiting,
            lychee_lua_vm::Val::Nil,
            lychee_lua_vm::Val::Nil,
            r.solo,
        )
            .into_stack(s)?;
        Ok(12)
    })?;
    s.register_function("GetBattlefieldInstanceExpiration", |s| {
        let h = sim(s)?;
        let at = h
            .gameplay
            .group_finder
            .battlefields
            .values()
            .find(|b| b.status == "active")
            .and_then(|b| b.expiration);
        let v = at.map_or(0., |end| (end - h.clock.seconds()).max(0.) * 1000.);
        drop(h);
        v.into_stack(s)
    })?;
    s.register_function("GetNumBattlegroundEntries", |s| {
        let n = sim(s)?.gameplay.group_finder.battlefields.len() as u32;
        n.into_stack(s)
    })?;
    s.register_function("GetLFGRoles", |s| {
        let h = sim(s)?;
        let roles = h.gameplay.group_finder.roles;
        drop(h);
        (roles[0], roles[1], roles[2], roles[3]).into_stack(s)
    })?;
    for (name, kind) in [
        ("GetLFDChoiceCollapseState", 0),
        ("GetLFDChoiceEnabledState", 1),
        ("GetLFGLockList", 2),
    ] {
        let fun = match kind {
            0 => choice_table::<0>,
            1 => choice_table::<1>,
            _ => choice_table::<2>,
        };
        s.register_function(name, fun)?;
    }
    s.register_function("GetLFGQueuedList", |s| {
        use crate::lua_api::methods::{create_table, table_set_num};
        let cat = u32::from_stack(s, 1)?;
        let val = crate::bridge::stack_val(s, 2);
        let t = match val {
            lychee_lua_vm::Val::Table(t) => {
                lychee_lua_vm::table_security::check_table_access(
                    s,
                    t,
                    None,
                    lychee_lua_vm::table_security::TableAccess::IndexedAssignment,
                )?;
                t
            }
            _ => {
                let lychee_lua_vm::Val::Table(t) = create_table(s) else {
                    unreachable!()
                };
                t
            }
        };
        let table = s.gc.tables.get(t).unwrap();
        let keys = table
            .hash_entries()
            .into_iter()
            .map(|(k, _)| k)
            .chain((1..=table.array_len()).map(|i| lychee_lua_vm::Val::Num(i as f64)))
            .collect::<Vec<_>>();
        for key in keys {
            let _ = s.gc.tables.get_mut(t).unwrap().raw_set(
                key,
                lychee_lua_vm::Val::Nil,
                &s.gc.string_arena,
            );
        }
        let ids: Vec<u32> = sim(s)?
            .gameplay
            .group_finder
            .queues
            .iter()
            .filter_map(|(&(c, id), q)| (c == cat && q.queued).then_some(id).flatten())
            .collect();
        for id in ids {
            table_set_num(s, t, id.into(), lychee_lua_vm::Val::Bool(true));
        }
        lychee_lua_vm::Val::Table(t).into_stack(s)
    })?;
    super::super::register_namespace(
        s,
        "C_LFGList",
        &[
            ("IsCensoredActiveEntryUnresolved", |s| {
                let v = {
                    let h = sim(s)?;
                    let g = &h.gameplay.group_finder;
                    g.active_listing.is_some() && g.censored_active_entry
                };
                v.into_stack(s)
            }),
            ("GetApplications", |s| {
                let ids: Vec<_> = sim(s)?
                    .gameplay
                    .group_finder
                    .applications
                    .keys()
                    .copied()
                    .collect();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("GetAvailableCategories", |s| {
                let filters = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
                let h = sim(s)?;
                let ids: Vec<_> = h
                    .gameplay
                    .group_finder
                    .available_categories
                    .iter()
                    .filter(|(_, flags)| filters == 0 || **flags & filters != 0)
                    .map(|(id, _)| *id)
                    .collect();
                drop(h);
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            }),
            ("IsPlayerAuthenticatedForLFG", |s| {
                let cat = Option::<u32>::from_stack(s, 1)?.unwrap_or_default();
                let allowed = sim(s)?
                    .gameplay
                    .group_finder
                    .authenticated_categories
                    .contains(&cat);
                allowed.into_stack(s)
            }),
            ("HasActiveEntryInfo", |s| {
                let v = sim(s)?.gameplay.group_finder.active_listing.is_some();
                v.into_stack(s)
            }),
            ("GetActiveEntryInfo", |s| {
                let v = sim(s)?
                    .gameplay
                    .group_finder
                    .active_listing
                    .clone()
                    .unwrap_or_default();
                json_to_lua_value(s, v).into_stack(s)
            }),
        ],
    )
}
fn choice_table<const KIND: u8>(s: &mut LuaState) -> LuaResult<u32> {
    use crate::lua_api::methods::{create_table, table_set_num};
    use lychee_lua_vm::Val;
    let h = sim(s)?;
    let g = &h.gameplay.group_finder;
    let rows: Vec<_> = match KIND {
        0 => g
            .collapsed_dungeons
            .iter()
            .map(|(&i, &v)| (i, Val::Bool(v)))
            .collect(),
        1 => g
            .enabled_dungeons
            .iter()
            .map(|(&i, &v)| (i, Val::Bool(v)))
            .collect(),
        _ => g
            .locked_dungeons
            .iter()
            .map(|(&i, &v)| (i, Val::Num(v.into())))
            .collect(),
    };
    drop(h);
    let Val::Table(t) = create_table(s) else {
        unreachable!()
    };
    for (i, v) in rows {
        table_set_num(s, t, i.into(), v);
    }
    Val::Table(t).into_stack(s)
}
