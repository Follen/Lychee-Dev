// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/heirloom.rs, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::Val;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone)]
pub struct Filters {
    collected: bool,
    pub(super) search: String,
    uncollected: bool,
    blocked_sources: BTreeSet<i32>,
    pub item_sources: BTreeMap<u32, i32>,
}
impl Default for Filters {
    fn default() -> Self {
        Self {
            collected: true,
            search: String::new(),
            uncollected: true,
            blocked_sources: BTreeSet::new(),
            item_sources: BTreeMap::new(),
        }
    }
}
impl Filters {
    pub fn displays(&self, item: u32, collected: bool) -> bool {
        let status = if collected {
            self.collected
        } else {
            self.uncollected
        };
        status
            && self
                .item_sources
                .get(&item)
                .is_none_or(|source| !self.blocked_sources.contains(source))
    }
    fn all_collections(&self) -> bool {
        self.collected && self.uncollected
    }
    fn all_sources(&self) -> bool {
        self.blocked_sources.is_empty()
    }
    fn set_sources(&mut self, checked: bool) {
        self.blocked_sources = if checked {
            BTreeSet::new()
        } else {
            self.item_sources.values().copied().collect()
        };
    }
}
fn query(state: &mut LuaState, read: impl FnOnce(&Filters) -> bool) -> LuaResult<u32> {
    let result = read(&sim(state)?.gameplay.heirloom_filters);
    state.push(Val::Bool(result));
    Ok(1)
}
fn all_collection(state: &mut LuaState) -> LuaResult<u32> {
    query(state, Filters::all_collections)
}
fn all_source(state: &mut LuaState) -> LuaResult<u32> {
    query(state, Filters::all_sources)
}
fn is_default(state: &mut LuaState) -> LuaResult<u32> {
    query(state, |f| f.all_collections() && f.all_sources())
}
fn set_all_collection(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    let mut host = sim_mut(state)?;
    host.gameplay.heirloom_filters.collected = enabled;
    host.gameplay.heirloom_filters.uncollected = enabled;
    Ok(0)
}
fn set_all_source(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    sim_mut(state)?
        .gameplay
        .heirloom_filters
        .set_sources(enabled);
    Ok(0)
}
fn set_defaults(state: &mut LuaState) -> LuaResult<u32> {
    let mut host = sim_mut(state)?;
    let filters = &mut host.gameplay.heirloom_filters;
    filters.collected = true;
    filters.uncollected = true;
    filters.blocked_sources.clear();
    Ok(0)
}
fn is_source_valid(state: &mut LuaState) -> LuaResult<u32> {
    let source = i32::from_stack(state, 1)?;
    query(state, |f| f.item_sources.values().any(|id| *id == source))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HeirloomInfo",
        &[
            ("AreAllCollectionFiltersChecked", all_collection),
            ("AreAllSourceFiltersChecked", all_source),
            ("IsUsingDefaultFilters", is_default),
            ("SetAllCollectionFilters", set_all_collection),
            ("SetAllSourceFilters", set_all_source),
            ("SetDefaultFilters", set_defaults),
            ("IsHeirloomSourceValid", is_source_valid),
        ],
    )
}

pub(super) fn get_collected(state: &mut LuaState) -> LuaResult<u32> {
    query(state, |f| f.collected)
}
pub(super) fn set_collected(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.heirloom_filters.collected = enabled;
    Ok(0)
}
pub(super) fn get_uncollected(state: &mut LuaState) -> LuaResult<u32> {
    query(state, |f| f.uncollected)
}
pub(super) fn set_uncollected(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = bool::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.heirloom_filters.uncollected = enabled;
    Ok(0)
}
pub(super) fn get_source(state: &mut LuaState) -> LuaResult<u32> {
    let source = i32::from_stack(state, 1)?;
    query(state, |f| !f.blocked_sources.contains(&source))
}
pub(super) fn set_source(state: &mut LuaState) -> LuaResult<u32> {
    let source = i32::from_stack(state, 1)?;
    let enabled = bool::from_stack(state, 2)?;
    let mut host = sim_mut(state)?;
    let filters = &mut host.gameplay.heirloom_filters;
    if !filters.item_sources.values().any(|id| *id == source) {
        return Ok(0);
    }
    if enabled {
        filters.blocked_sources.remove(&source);
    } else {
        filters.blocked_sources.insert(source);
    }
    Ok(0)
}
