// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/class_talent_configs/retail.rs, c_api/class_talent_commit.rs, GPL-3.0-only).
use super::*;
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Loadout {
    pub node_ranks: BTreeMap<u32, u32>,
    pub node_selections: BTreeMap<u32, u32>,
}
const CAPACITY: usize = 40;
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_ClassTalents",
        &[
            ("CanCreateNewConfig", |s| {
                let can = borrow_state(s)?.gameplay.talents.configs.len() < CAPACITY;
                can.into_stack(s)
            }),
            ("RequestNewConfig", request),
            ("ImportLoadout", import),
            ("IsConfigPopulated", populated),
            ("DeleteConfig", delete),
            ("RenameConfig", rename_config),
            ("SetUsesSharedActionBars", set_shared_action_bars),
            ("CommitConfig", commit),
        ],
    )
}
fn stage(state: &mut LuaState, source: i32, name: String, loadout: Loadout) -> LuaResult<bool> {
    let id = {
        let host = borrow_state(state)?;
        let t = &host.gameplay.talents;
        if t.pending_reply.is_some()
            || name.trim().is_empty()
            || t.active_config_id != Some(source)
            || !t.configs.contains_key(&source)
            || t.configs.len() >= CAPACITY
        {
            return Ok(false);
        }
        let Some(id) = t
            .configs
            .keys()
            .next_back()
            .and_then(|&id| id.checked_add(1))
        else {
            return Ok(false);
        };
        id
    };
    crate::c_api::timer::next_frame(state, publish, "talent config created")?;
    let mut host = borrow_state_mut(state)?;
    let t = &mut host.gameplay.talents;
    t.configs.insert(
        id,
        TalentConfig {
            id,
            spec: t.active_spec,
            name,
            loadout,
            personal: true,
            uses_shared_action_bars: true,
            ..Default::default()
        },
    );
    t.pending_reply = Some(id);
    Ok(true)
}
fn request(s: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(s, 1)?;
    let Some(active) = active(s)? else {
        return false.into_stack(s);
    };
    let loadout = borrow_state(s)?
        .gameplay
        .talents
        .working
        .clone()
        .unwrap_or(active.loadout);
    stage(s, active.id, name, loadout)?.into_stack(s)
}
fn import(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let entries = decode_entries(s)?;
    let name = String::from_stack(s, 3)?;
    let ok = stage(s, id, name, entries)?;
    (ok, if ok { "" } else { "Unable to import loadout" }).into_stack(s)
}
fn populated(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let yes = borrow_state(s)?.gameplay.talents.configs.contains_key(&id);
    yes.into_stack(s)
}
fn publish(s: &mut LuaState) -> LuaResult<u32> {
    let data = {
        let mut host = borrow_state_mut(s)?;
        let t = &mut host.gameplay.talents;
        t.pending_reply
            .take()
            .and_then(|id| t.configs.get(&id))
            .map(|c| {
                (
                    c.id,
                    c.name.clone(),
                    c.uses_shared_action_bars,
                    t.tree_by_spec.get(&c.spec).copied(),
                )
            })
    };
    if let Some((id, name, shared, tree)) = data {
        let info = create_table(s);
        let label = create_string(s, &name);
        let trees = create_table(s);
        if let Some(id) = tree {
            crate::c_api::set_table_array(s, trees, 1, Val::Num(id.into()))
        }
        for (k, v) in [
            ("ID", Val::Num(id.into())),
            ("id", Val::Num(id.into())),
            ("name", label),
            ("usesSharedActionBars", Val::Bool(shared)),
            ("treeIDs", trees),
            ("type", Val::Num(1.)),
        ] {
            table_set(s, info, k, v);
        }
        crate::lua_api::frame::event(s, "TRAIT_CONFIG_CREATED", &[info])?;
    }
    Ok(0)
}
fn edit_saved_loadout(
    s: &mut LuaState,
    id: i32,
    edit: impl FnOnce(&mut TalentConfig),
) -> LuaResult<bool> {
    {
        let mut host = borrow_state_mut(s)?;
        let t = &mut host.gameplay.talents;
        if t.pending_reply == Some(id) {
            return Ok(false);
        }
        let Some(row) = t.configs.get_mut(&id).filter(|c| c.personal) else {
            return Ok(false);
        };
        edit(row);
    }
    crate::lua_api::frame::event(s, "TRAIT_CONFIG_LIST_UPDATED", &[])?;
    Ok(true)
}
fn delete(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let mut host = borrow_state_mut(s)?;
    let t = &mut host.gameplay.talents;
    if t.pending_reply == Some(id) || !t.configs.get(&id).is_some_and(|c| c.personal) {
        drop(host);
        return false.into_stack(s);
    }
    t.configs.remove(&id);
    t.last_selected_config_id_by_spec_id.retain(|_, v| *v != id);
    if t.active_config_id == Some(id) {
        t.active_config_id = t
            .configs
            .iter()
            .find(|(_, c)| c.spec == t.active_spec && !c.personal)
            .map(|(&id, _)| id);
        t.working = None;
    }
    drop(host);
    crate::lua_api::frame::event(s, "TRAIT_CONFIG_DELETED", &[Val::Num(id.into())])?;
    true.into_stack(s)
}
fn commit(s: &mut LuaState) -> LuaResult<u32> {
    let saved = Option::<i32>::from_stack(s, 1)?;
    let mut host = borrow_state_mut(s)?;
    let combat = host.world.in_combat;
    let t = &mut host.gameplay.talents;
    let id = t.active_config_id;
    let accepted = if !combat
        && !t.edit_restricted
        && saved.is_none_or(|id| t.configs.contains_key(&id))
        && let Some((id, loadout)) = id.zip(t.working.as_ref())
        && t.configs.get(&id).is_some_and(|c| &c.loadout != loadout)
    {
        let loadout = loadout.clone();
        if let Some(other) = saved.and_then(|id| t.configs.get_mut(&id)) {
            other.loadout = loadout.clone();
        }
        t.configs.get_mut(&id).unwrap().loadout = loadout;
        t.working = None;
        true
    } else {
        false
    };
    drop(host);
    if let Some(id) = id.filter(|_| accepted) {
        crate::lua_api::frame::event(s, "TRAIT_CONFIG_UPDATED", &[Val::Num(id.into())])?;
    }
    accepted.into_stack(s)
}
fn rename_config(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let name = String::from_stack(state, 2)?;
    let changed = !name.trim().is_empty() && edit_saved_loadout(state, id, |row| row.name = name)?;
    state.push(Val::Bool(changed));
    Ok(1)
}

fn set_shared_action_bars(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let shared = bool::from_stack(state, 2)?;
    edit_saved_loadout(state, id, |row| row.uses_shared_action_bars = shared)?;
    Ok(0)
}

fn decode_entries(state: &mut LuaState) -> LuaResult<Loadout> {
    let Val::Table(list) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "import entries require a table",
        ));
    };
    let table = state
        .gc
        .tables
        .get(list)
        .ok_or_else(|| lychee_lua_vm::runtime_error("invalid import entries"))?;
    let rows: Vec<_> = (1..=table.len(&state.gc.string_arena))
        .map(|index| table.get_int(index as i64))
        .collect();
    let mut loadout = Loadout::default();
    for row in rows {
        add_import_entry(state, row, &mut loadout)?;
    }
    Ok(loadout)
}

fn entry_number(state: &mut LuaState, row: Val, key: &str) -> LuaResult<u32> {
    match table_get(state, row, key) {
        Val::Num(n) if n >= 0.0 && n <= u32::MAX as f64 && n.fract() == 0.0 => Ok(n as u32),
        _ => Err(lychee_lua_vm::runtime_error(format!(
            "invalid import entry {key}"
        ))),
    }
}

fn add_import_entry(state: &mut LuaState, row: Val, loadout: &mut Loadout) -> LuaResult<()> {
    let id = entry_number(state, row, "nodeID")?;
    let ranks = entry_number(state, row, "ranksPurchased")?;
    let granted = entry_number(state, row, "ranksGranted")?;
    let entry = entry_number(state, row, "selectionEntryID")?;
    // Granted ranks are part of the trait catalog, not spent currency.
    if ranks > 0 {
        let total = loadout.node_ranks.entry(id).or_default();
        *total = total
            .checked_add(ranks)
            .ok_or_else(|| lychee_lua_vm::runtime_error("import rank overflow"))?;
    }
    if ranks > 0 || granted > 0 {
        loadout.node_selections.insert(id, entry);
    }
    Ok(())
}
