// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/traits/class_talents.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
#[derive(Default, Clone)]
pub struct TalentConfig {
    pub loadout: configs::Loadout,
    pub personal: bool,
    pub uses_shared_action_bars: bool,
    pub id: i32,
    pub spec: u32,
    pub name: String,
    pub hero_subtree: Option<u32>,
    pub next_purchase: Option<(u32, u32)>,
    pub available_points: u32,
    pub hero_points: u32,
}
#[derive(Default)]
pub struct Talents {
    pub active_group: u32,
    pub has_earned_talent_point: bool,
    pub spec_selection_enabled: bool,
    pending_reply: Option<i32>,
    pub working: Option<configs::Loadout>,
    pub active_config_id: Option<i32>,
    pub active_spec: u32,
    pub view_spec: Option<u32>,
    pub configs: BTreeMap<i32, TalentConfig>,
    pub last_selected_config_id_by_spec_id: BTreeMap<u32, i32>,
    pub tree_info: BTreeMap<(i32, u32), serde_json::Value>,
    pub tree_by_spec: BTreeMap<u32, u32>,
    pub has_starter_build: bool,
    pub is_starter_build_active: bool,
    pub edit_restricted: bool,
}
fn active(state: &LuaState) -> LuaResult<Option<TalentConfig>> {
    let host = borrow_state(state)?;
    let t = &host.gameplay.talents;
    Ok(t.active_config_id
        .and_then(|id| t.configs.get(&id))
        .cloned())
}
fn push_array(state: &mut LuaState, ids: impl IntoIterator<Item = i32>) -> Val {
    let array = create_table(state);
    for (i, id) in ids.into_iter().enumerate() {
        super::set_table_array(state, array, i as i64 + 1, Val::Num(id.into()));
    }
    array
}
mod configs;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    configs::install(state)?;
    super::register_namespace(
        state,
        "C_Traits",
        &[
            ("GetTreeInfo", |s| {
                let config = i32::from_stack(s, 1)?;
                let id = u32::from_stack(s, 2)?;
                let row = borrow_state(s)?
                    .gameplay
                    .talents
                    .tree_info
                    .get(&(config, id))
                    .cloned()
                    .unwrap_or_default();
                crate::lua_api::encoding::json_to_lua_value(s, row).into_stack(s)
            }),
            ("GetConfigIDByTreeID", |s| {
                let id = u32::from_stack(s, 1)?;
                let host = borrow_state(s)?;
                let t = &host.gameplay.talents;
                let matches = |cfg: &TalentConfig| {
                    t.tree_by_spec.get(&cfg.spec) == Some(&id)
                        || t.tree_info.contains_key(&(cfg.id, id))
                };
                let config = t
                    .active_config_id
                    .and_then(|active| t.configs.get(&active))
                    .filter(|cfg| matches(cfg))
                    .or_else(|| t.configs.values().find(|cfg| matches(cfg)))
                    .map(|cfg| cfg.id);
                drop(host);
                config.into_stack(s)
            }),
        ],
    )?;
    super::register_namespace(
        state,
        "C_ClassTalents",
        &[
            (
                "GetConfigIDsBySpecID",
                c_class_talents_get_config_ids_by_spec_id,
            ),
            ("GetActiveConfigID", c_class_talents_get_active_config_id),
            (
                "GetLastSelectedSavedConfigID",
                c_class_talents_get_last_selected_saved_config_id,
            ),
            (
                "GetTraitTreeForSpec",
                c_class_talents_get_trait_tree_for_spec,
            ),
            (
                "UpdateLastSelectedSavedConfigID",
                c_class_talents_update_last_selected_saved_config_id,
            ),
            ("SwitchToLoadoutByName", switch_loadout_name),
            ("SwitchToLoadoutByIndex", switch_loadout_index),
            ("SwitchToSpecializationByName", switch_spec_name),
            ("SwitchToSpecializationByIndex", switch_spec_index),
            ("CanEditTalents", c_class_talents_can_edit_talents),
            ("CanChangeTalents", c_class_talents_can_change_talents),
            ("GetHasStarterBuild", c_class_talents_get_has_starter_build),
            (
                "IsStarterBuildActive",
                c_class_talents_is_starter_build_active,
            ),
            (
                "GetStarterBuildActive",
                c_class_talents_is_starter_build_active,
            ),
            (
                "SetStarterBuildActive",
                c_class_talents_set_starter_build_active,
            ),
            (
                "GetNextStarterBuildPurchase",
                c_class_talents_get_next_starter_build_purchase,
            ),
            (
                "HasUnspentTalentPoints",
                c_class_talents_has_unspent_talent_points,
            ),
            (
                "HasUnspentHeroTalentPoints",
                c_class_talents_has_unspent_hero_talent_points,
            ),
            (
                "InitializeViewLoadout",
                c_class_talents_initialize_view_loadout,
            ),
            ("LoadConfig", c_class_talents_load_config),
            (
                "GetHeroTalentSpecsForClassSpec",
                c_class_talents_get_hero_talent_specs_for_class_spec,
            ),
            (
                "GetActiveHeroTalentSpec",
                c_class_talents_get_active_hero_talent_spec,
            ),
        ],
    )
}
fn c_class_talents_update_last_selected_saved_config_id(state: &mut LuaState) -> LuaResult<u32> {
    let spec_id = u32::from_stack(state, 1)?;
    let config_id = match stack_val(state, 2) {
        Val::Nil => None,
        Val::Num(value) => Some(value as i32),
        _ => None,
    };
    let mut sim = borrow_state_mut(state)?;
    match config_id {
        Some(config_id) => {
            sim.gameplay
                .talents
                .last_selected_config_id_by_spec_id
                .insert(spec_id, config_id);
        }
        None => {
            sim.gameplay
                .talents
                .last_selected_config_id_by_spec_id
                .remove(&spec_id);
        }
    }
    Ok(0)
}
fn c_class_talents_can_edit_talents(state: &mut LuaState) -> LuaResult<u32> {
    let can_edit = {
        let host = borrow_state(state)?;
        !host.gameplay.talents.edit_restricted && !host.world.in_combat
    };
    state.push(Val::Bool(can_edit));
    if can_edit {
        state.push(Val::Nil);
    } else {
        let reason = create_string(state, "You can't do that right now.");
        state.push(reason);
    }
    Ok(2)
}
fn c_class_talents_can_change_talents(state: &mut LuaState) -> LuaResult<u32> {
    let can_change = {
        let host = borrow_state(state)?;
        !host.gameplay.talents.edit_restricted && !host.world.in_combat
    };
    state.push(Val::Bool(can_change));
    state.push(Val::Bool(can_change));
    if can_change {
        state.push(Val::Nil);
    } else {
        let reason = create_string(state, "You can't do that right now.");
        state.push(reason);
    }
    Ok(3)
}
fn c_class_talents_get_has_starter_build(state: &mut LuaState) -> LuaResult<u32> {
    let has_starter = borrow_state(state)?.gameplay.talents.has_starter_build;
    state.push(Val::Bool(has_starter));
    Ok(1)
}
fn c_class_talents_is_starter_build_active(state: &mut LuaState) -> LuaResult<u32> {
    let is_active = borrow_state(state)?
        .gameplay
        .talents
        .is_starter_build_active;
    state.push(Val::Bool(is_active));
    Ok(1)
}
fn c_class_talents_set_starter_build_active(state: &mut LuaState) -> LuaResult<u32> {
    let is_active = bool::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .talents
        .is_starter_build_active = is_active;
    state.push(Val::Bool(true));
    Ok(1)
}
fn c_class_talents_get_config_ids_by_spec_id(state: &mut LuaState) -> LuaResult<u32> {
    let spec = u32::from_stack(state, 1)?;
    let pending = borrow_state(state)?.gameplay.talents.pending_reply;
    let list: Vec<_> = borrow_state(state)?
        .gameplay
        .talents
        .configs
        .iter()
        .filter(|(id, c)| c.spec == spec && pending != Some(**id))
        .map(|(id, _)| *id)
        .collect();
    let array = push_array(state, list);
    array.into_stack(state)
}
fn c_class_talents_get_active_config_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.talents.active_config_id;
    id.into_stack(state)
}
fn c_class_talents_get_last_selected_saved_config_id(state: &mut LuaState) -> LuaResult<u32> {
    let spec = u32::from_stack(state, 1)?;
    let id = borrow_state(state)?
        .gameplay
        .talents
        .last_selected_config_id_by_spec_id
        .get(&spec)
        .copied();
    id.into_stack(state)
}
fn c_class_talents_get_trait_tree_for_spec(state: &mut LuaState) -> LuaResult<u32> {
    let spec = u32::from_stack(state, 1)?;
    let id = borrow_state(state)?
        .gameplay
        .talents
        .tree_by_spec
        .get(&spec)
        .copied();
    id.into_stack(state)
}
fn c_class_talents_initialize_view_loadout(state: &mut LuaState) -> LuaResult<u32> {
    let spec = u32::from_stack(state, 1)?;
    let _level = u32::from_stack(state, 2)?;
    borrow_state_mut(state)?.gameplay.talents.view_spec = Some(spec);
    true.into_stack(state)
}
fn c_class_talents_load_config(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let result = activate_config(state, id)?;
    (result, Val::Nil, Val::Nil).into_stack(state)
}
fn activate_config(state: &mut LuaState, id: i32) -> LuaResult<i32> {
    let mut host = borrow_state_mut(state)?;
    let combat = host.world.in_combat;
    let t = &mut host.gameplay.talents;
    let result = match t.configs.get(&id) {
        Some(_) if t.active_config_id == Some(id) => 1,
        Some(config) if !combat && !t.edit_restricted => {
            t.active_spec = config.spec;
            t.working = Some(config.loadout.clone());
            t.active_config_id = Some(id);
            t.last_selected_config_id_by_spec_id.insert(config.spec, id);
            3
        }
        _ => 0,
    };
    drop(host);
    if result == 3 {
        crate::lua_api::frame::event(
            state,
            "ACTIVE_COMBAT_CONFIG_CHANGED",
            &[Val::Num(id.into())],
        )?;
    }
    Ok(result)
}
fn c_class_talents_has_unspent_talent_points(state: &mut LuaState) -> LuaResult<u32> {
    active(state)?
        .is_some_and(|c| c.available_points > 0)
        .into_stack(state)
}
fn c_class_talents_has_unspent_hero_talent_points(state: &mut LuaState) -> LuaResult<u32> {
    let n = active(state)?.map_or(0, |c| c.hero_points);
    (n > 0, n).into_stack(state)
}
fn c_class_talents_get_next_starter_build_purchase(state: &mut LuaState) -> LuaResult<u32> {
    let selected = borrow_state(state)?
        .gameplay
        .talents
        .is_starter_build_active;
    let ids = active(state)?
        .filter(|_| selected)
        .and_then(|c| c.next_purchase);
    (ids.map(|v| v.0), ids.map(|v| v.1)).into_stack(state)
}
fn c_class_talents_get_active_hero_talent_spec(state: &mut LuaState) -> LuaResult<u32> {
    active(state)?
        .and_then(|c| c.hero_subtree)
        .into_stack(state)
}
fn hero_specs_for_spec(spec_id: u32) -> &'static [u32] {
    match spec_id {
        65 => &[49, 50],
        66 => &[48, 49],
        70 => &[48, 50],
        _ => &[],
    }
}
fn c_class_talents_get_hero_talent_specs_for_class_spec(state: &mut LuaState) -> LuaResult<u32> {
    let spec = {
        let host = borrow_state(state)?;
        if host.profile.source_family == crate::SourceFamily::Forever {
            return Ok(0);
        }
        let t = &host.gameplay.talents;
        match (stack_val(state, 1), stack_val(state, 2)) {
            (_, Val::Num(id)) => id as u32,
            (Val::Num(id), Val::Nil) => t
                .configs
                .get(&(id as i32))
                .map_or(t.active_spec, |c| c.spec),
            _ => t.active_spec,
        }
    };
    let array = push_array(state, hero_specs_for_spec(spec).iter().map(|id| *id as i32));
    (array, 71).into_stack(state)
}

enum Selector {
    Name(String),
    Index(usize),
}
fn find_id<'a>(selector: Selector, rows: impl Iterator<Item = (i32, &'a str)>) -> Option<i32> {
    let mut rows = rows;
    match selector {
        Selector::Name(name) => rows.find(|(_, s)| *s == name).map(|v| v.0),
        Selector::Index(i) => rows.nth(i).map(|v| v.0),
    }
}
fn select_name(s: &LuaState) -> LuaResult<Selector> {
    Ok(Selector::Name(String::from_stack(s, 1)?))
}
fn select_index(s: &LuaState) -> LuaResult<Selector> {
    Ok(Selector::Index(i32::from_stack(s, 1)?.max(1) as usize - 1))
}
fn switch_loadout_name(s: &mut LuaState) -> LuaResult<u32> {
    switch_loadout(s, select_name(s)?)
}
fn switch_loadout_index(s: &mut LuaState) -> LuaResult<u32> {
    switch_loadout(s, select_index(s)?)
}
fn switch_spec_name(s: &mut LuaState) -> LuaResult<u32> {
    switch_spec(s, select_name(s)?)
}
fn switch_spec_index(s: &mut LuaState) -> LuaResult<u32> {
    switch_spec(s, select_index(s)?)
}
fn switch_loadout(s: &mut LuaState, selector: Selector) -> LuaResult<u32> {
    let id = {
        let sim = borrow_state(s)?;
        let t = &sim.gameplay.talents;
        find_id(
            selector,
            t.configs
                .iter()
                .filter(|(id, c)| t.pending_reply != Some(**id) && c.spec == t.active_spec)
                .map(|(id, c)| (*id, c.name.as_str())),
        )
    };
    if let Some(id) = id {
        activate_config(s, id)?;
    }
    Ok(0)
}
fn switch_spec(s: &mut LuaState, selector: Selector) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(s)?;
    if sim.world.in_combat || sim.gameplay.talents.edit_restricted {
        return Ok(0);
    }
    let class = super::specialization::player_class_id(&sim);
    let crate::DataLookup::Found { value: rows, .. } = sim.data_provider.specializations() else {
        return Ok(0);
    };
    let Some(id) = find_id(
        selector,
        rows.iter()
            .filter(|r| r.class_id == class)
            .filter_map(|r| Some((i32::try_from(r.id).ok()?, r.name.as_str()))),
    ) else {
        return Ok(0);
    };
    let spec = id as u32;
    let t = &mut sim.gameplay.talents;
    if spec == t.active_spec {
        return Ok(0);
    }
    t.active_spec = spec;
    t.active_config_id = None;
    t.working = None;
    let config = t
        .last_selected_config_id_by_spec_id
        .get(&spec)
        .copied()
        .filter(|id| t.configs.contains_key(id))
        .or_else(|| {
            t.configs
                .values()
                .find(|c| c.spec == spec && t.pending_reply != Some(c.id))
                .map(|c| c.id)
        });
    drop(sim);
    if let Some(config) = config {
        activate_config(s, config)?;
    }
    Ok(0)
}
