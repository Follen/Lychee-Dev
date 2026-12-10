// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_heirloom.rs and lua_api/globals/missing_surface/heirloom.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Default)]
pub struct HeirloomData {
    pub item_id: u32,
    pub name: String,
    /// Equipment location string (e.g. "INVTYPE_HEAD", "INVTYPE_SHOULDER").
    pub equip_loc: String,
    /// Icon fileDataID.
    pub icon: u32,
    /// Current upgrade level (0 = base, max varies by expansion).
    pub upgrade_level: i32,
    /// Source description (e.g. "Vendor", "Achievement").
    pub source: String,
    /// Minimum effective level.
    pub min_level: i32,
    /// Maximum effective level at current upgrade.
    pub max_level: i32,
}
#[derive(Debug, Default)]
pub struct HeirloomUpgradeTargeting {
    pub pending_item_id: Option<u32>,
}

fn get_class_and_spec_filters(state: &mut LuaState) -> LuaResult<u32> {
    let (class_filter, spec_filter) = {
        let sim = sim(state)?;
        (
            sim.gameplay.heirloom_class_filter,
            sim.gameplay.heirloom_spec_filter,
        )
    };
    state.push(Val::Num(class_filter as f64));
    state.push(Val::Num(spec_filter as f64));
    Ok(2)
}

fn set_class_and_spec_filters(state: &mut LuaState) -> LuaResult<u32> {
    let class_filter = i32::from_stack(state, 1)?;
    let spec_filter = i32::from_stack(state, 2)?;
    {
        let mut sim = sim_mut(state)?;
        sim.gameplay.heirloom_class_filter = class_filter;
        sim.gameplay.heirloom_spec_filter = spec_filter;
    }
    Ok(0)
}

fn is_item_heirloom(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let is_heirloom = sim(state)?
        .gameplay
        .heirlooms
        .iter()
        .any(|heirloom| heirloom.item_id == item_id);
    state.push(Val::Bool(is_heirloom));
    Ok(1)
}

fn is_pending_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    let pending = sim(state)?
        .gameplay
        .heirloom_upgrade_targeting
        .pending_item_id
        .is_some();
    state.push(Val::Bool(pending));
    Ok(1)
}

fn upgrade_heirloom(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let upgraded = {
        let mut sim = sim_mut(state)?;
        if sim.gameplay.heirloom_upgrade_targeting.pending_item_id != Some(item_id) {
            false
        } else if let Some(heirloom) = sim
            .gameplay
            .heirlooms
            .iter_mut()
            .find(|heirloom| heirloom.item_id == item_id)
        {
            // INFERRED: one pending targeting request advances one upgrade
            // level. Cost, currency and upgrade caps are not modeled.
            heirloom.upgrade_level = heirloom.upgrade_level.saturating_add(1);
            sim.gameplay.heirloom_upgrade_targeting.pending_item_id = None;
            true
        } else {
            false
        }
    };
    if upgraded {
        crate::lua_api::frame::event(state, "HEIRLOOMS_UPDATED", &[Val::Num(item_id as f64)])?;
    }
    Ok(0)
}

fn c_heirloom_get_heirloom_info(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let entry = {
        let sim = sim(state)?;
        sim.gameplay
            .heirlooms
            .iter()
            .find(|h| h.item_id == item_id)
            .cloned()
    };
    let Some(h) = entry else {
        state.push(Val::Nil);
        return Ok(1);
    };

    let name = create_string(state, &h.name);
    let equip_loc = create_string(state, &h.equip_loc);
    let source = create_string(state, &h.source);
    state.push(name);
    state.push(equip_loc);
    state.push(Val::Bool(false));
    state.push(Val::Num(h.icon as f64));
    state.push(Val::Num(h.upgrade_level as f64));
    state.push(source);
    state.push(Val::Bool(false));
    state.push(Val::Num(h.max_level as f64));
    state.push(Val::Num(h.min_level as f64));
    state.push(Val::Num(h.max_level as f64));
    Ok(10)
}

fn c_heirloom_get_max_upgrade_level(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let level = sim(state)?
        .gameplay
        .heirlooms
        .iter()
        .find(|heirloom| heirloom.item_id == item_id)
        .map(|heirloom| heirloom.upgrade_level)
        .unwrap_or(0);
    state.push(Val::Num(level as f64));
    Ok(1)
}

fn c_heirloom_get_num_heirlooms(state: &mut LuaState) -> LuaResult<u32> {
    let count = sim(state)?.gameplay.heirlooms.len() as i32;
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn c_heirloom_get_num_known_heirlooms(state: &mut LuaState) -> LuaResult<u32> {
    let count = {
        let sim = sim(state)?;
        sim.gameplay
            .heirlooms
            .iter()
            .filter(|heirloom| heirloom_is_collected(&sim, heirloom.item_id))
            .count() as i32
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn c_heirloom_player_has_heirloom(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let has = {
        let sim = sim(state)?;
        heirloom_is_collected(&sim, item_id)
    };
    state.push(Val::Bool(has));
    Ok(1)
}

fn c_heirloom_get_heirloom_link(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let link = sim(state).ok().and_then(|sim| {
        sim.gameplay
            .heirlooms
            .iter()
            .find(|heirloom| heirloom.item_id == item_id)
            .map(|heirloom| {
                format!(
                    "|cff00ccff|Hitem:{}::::::::80:::::|h[{}]|h|r",
                    heirloom.item_id, heirloom.name
                )
            })
    });
    match link {
        Some(link) => {
            let lua_link = create_string(state, &link);
            state.push(lua_link);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

fn heirloom_is_collected(sim: &crate::SimState, item_id: u32) -> bool {
    sim.gameplay.collected_heirlooms.contains(&item_id)
}
fn create(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut host = sim_mut(state)?;
    if !heirloom_is_collected(&host, id) || !host.gameplay.heirlooms.iter().any(|h| h.item_id == id)
    {
        return Ok(0);
    }
    let Some((i, slot)) = host
        .bags
        .get_mut(&0)
        .and_then(|bag| bag.iter_mut().enumerate().find(|(_, s)| s.is_none()))
    else {
        return Ok(0);
    };
    *slot = Some((id, 1));
    host.gameplay.new_bag_items.insert((0, i as i32 + 1), id);
    drop(host);
    crate::lua_api::frame::event(state, "BAG_UPDATE", &[Val::Num(0.)])?;
    crate::lua_api::frame::event(state, "BAG_UPDATE_DELAYED", &[])?;
    Ok(0)
}
fn displayed(host: &crate::SimState) -> impl Iterator<Item = u32> + '_ {
    let filters = &host.gameplay.heirloom_filters;
    host.gameplay
        .heirlooms
        .iter()
        .filter(move |h| {
            !host.profile.source_family.is_mainline_family()
                || (filters.displays(h.item_id, heirloom_is_collected(host, h.item_id))
                    && (filters.search.is_empty()
                        || h.name.to_lowercase().contains(&filters.search)))
        })
        .map(|h| h.item_id)
}
fn displayed_item(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let id = usize::try_from(index.saturating_sub(1))
        .ok()
        .and_then(|i| displayed(&*sim(state).ok()?).nth(i))
        .unwrap_or(0);
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}
fn display_count(state: &mut LuaState) -> LuaResult<u32> {
    let count = displayed(&*sim(state)?).count();
    state.push(Val::Num(count as f64));
    Ok(1)
}
fn pending_target(state: &mut LuaState) -> LuaResult<u32> {
    let item = u32::from_stack(state, 1)?;
    let yes = sim(state)?
        .gameplay
        .heirloom_upgrade_targeting
        .pending_item_id
        == Some(item);
    state.push(Val::Bool(yes));
    Ok(1)
}
fn search(state: &mut LuaState) -> LuaResult<u32> {
    let term = String::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.heirloom_filters.search = term.to_lowercase();
    Ok(0)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Heirloom",
        &[
            ("CreateHeirloom", create),
            ("GetNumDisplayedHeirlooms", display_count),
            ("GetHeirloomItemIDFromDisplayedIndex", displayed_item),
            ("CanHeirloomUpgradeFromPending", pending_target),
            (
                "GetCollectedHeirloomFilter",
                super::heirloom_info::get_collected,
            ),
            (
                "SetCollectedHeirloomFilter",
                super::heirloom_info::set_collected,
            ),
            (
                "GetUncollectedHeirloomFilter",
                super::heirloom_info::get_uncollected,
            ),
            (
                "SetUncollectedHeirloomFilter",
                super::heirloom_info::set_uncollected,
            ),
            ("GetHeirloomSourceFilter", super::heirloom_info::get_source),
            ("SetHeirloomSourceFilter", super::heirloom_info::set_source),
            ("GetClassAndSpecFilters", get_class_and_spec_filters),
            ("SetClassAndSpecFilters", set_class_and_spec_filters),
            ("IsItemHeirloom", is_item_heirloom),
            ("IsPendingHeirloomUpgrade", is_pending_upgrade),
            ("UpgradeHeirloom", upgrade_heirloom),
            ("GetHeirloomInfo", c_heirloom_get_heirloom_info),
            (
                "GetHeirloomMaxUpgradeLevel",
                c_heirloom_get_max_upgrade_level,
            ),
            ("GetNumHeirlooms", c_heirloom_get_num_heirlooms),
            ("GetNumKnownHeirlooms", c_heirloom_get_num_known_heirlooms),
            ("PlayerHasHeirloom", c_heirloom_player_has_heirloom),
            ("GetHeirloomLink", c_heirloom_get_heirloom_link),
        ],
    )?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(state, "C_Heirloom", &[("SetSearch", search)])?
    }
    Ok(())
}
