// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/wrath_legacy/companions.rs, GPL-3.0-only).
use super::*;
use crate::SimState;
use std::collections::{HashMap, HashSet};
mod recovery;
#[derive(Clone, Debug)]
pub struct CompanionMetadata {
    pub creature_id: u32,
    pub name: Option<String>,
    pub icon_path: Option<String>,
    pub active: bool,
}
#[derive(Clone, Debug, Default)]
pub struct CompanionRecovery {
    pub spell_id: u32,
    pub item_id: u32,
    pub time_ms: u32,
    pub recovery_ms: u32,
    pub on_hold: bool,
    pub category: i32,
    pub category_time_ms: u32,
    pub category_recovery_ms: u32,
    pub start_recovery_category: i32,
    pub start_recovery_ms: u32,
}
pub struct MountData {
    pub mount_id: u32,
    pub spell_id: u32,
    pub is_collected: bool,
}
#[derive(Default)]
pub struct Companions {
    pub mounts: Vec<MountData>,
    pub pending_fanfare: HashSet<u32>,
    pub spell_cooldown_categories: HashMap<u32, i32>,
    pub eligible_mounts: HashSet<i32>,
    pub eligible_critters: HashSet<i32>,
    /// Spell -> supplied creature metadata; empty until the host supplies it.
    /// Native metadata for the default mount catalog is unresolved.
    pub companion_metadata: HashMap<u32, CompanionMetadata>,
    /// Host-supplied species -> companion spell join; no inferred journal identities.
    pub critter_spells: HashMap<i32, u32>,
    /// Explicit host absence; false is simulator initialization, not native evidence.
    pub companion_player_absent: bool,
    /// Host SpellCategory record flags; bit 0x2 permits shared-category recovery.
    pub spell_category_flags: HashMap<i32, u32>,
    /// Ordered host history for companion cooldowns; empty until supplied.
    /// Separate from the generic spell API model, which lacks history-node fields.
    pub companion_recovery_history: Vec<CompanionRecovery>,
    /// Supplied spell effects 78/47; generated spell data lacks effect kinds.
    pub cooldown_excluded_spells: HashSet<u32>,
    /// Supplied start-recovery membership, distinct from ordinary categories.
    pub spell_start_recovery_categories: HashMap<u32, i32>,
}
#[derive(Clone, Copy)]
enum CompanionKind {
    Critter,
    Mount,
}

fn read_companion_kind(state: &LuaState) -> LuaResult<CompanionKind> {
    match String::from_stack(state, 1)?.to_ascii_uppercase().as_str() {
        "MOUNT" => Ok(CompanionKind::Mount),
        "CRITTER" => Ok(CompanionKind::Critter),
        _ => Err(runtime_error("companion type must be CRITTER or MOUNT")),
    }
}

fn selected_mounts(sim: &SimState) -> Vec<&MountData> {
    let mut mounts: Vec<_> = sim
        .gameplay
        .companions
        .mounts
        .iter()
        .filter(|mount| mount.is_collected)
        .filter(|mount| {
            sim.gameplay
                .companions
                .eligible_mounts
                .contains(&(mount.mount_id as i32))
        })
        .collect();
    // Only resolved names have an evidenced ordering. Missing-name order is unspecified.
    mounts.sort_by_cached_key(|mount| {
        sim.gameplay
            .companions
            .companion_metadata
            .get(&mount.spell_id)
            .and_then(|row| row.name.as_ref())
            .map(|name| name.to_lowercase())
    });
    mounts
}

fn selected_critters(sim: &SimState) -> Vec<i32> {
    let owned_species: std::collections::BTreeSet<i32> = sim
        .gameplay
        .pets
        .entries
        .iter()
        .filter(|pet| pet.is_collected)
        .map(|pet| pet.species_id as i32)
        .filter(|species| sim.gameplay.companions.eligible_critters.contains(species))
        .collect();
    let mut species: Vec<_> = owned_species.into_iter().collect();
    // Resolved creature-name ordering; species order breaks unresolved/equal names
    // deterministically as simulator policy, not a native tie rule.
    species.sort_by_cached_key(|id| {
        sim.gameplay
            .companions
            .critter_spells
            .get(id)
            .and_then(|spell| sim.gameplay.companions.companion_metadata.get(spell))
            .and_then(|row| row.name.as_ref())
            .map(|name| name.to_lowercase())
    });
    species
}

fn selected_companion_spell(sim: &SimState, kind: CompanionKind, index: usize) -> Option<u32> {
    match kind {
        CompanionKind::Mount => selected_mounts(sim).get(index).map(|mount| mount.spell_id),
        CompanionKind::Critter => selected_critters(sim)
            .get(index)
            .and_then(|species| sim.gameplay.companions.critter_spells.get(species))
            .copied(),
    }
}

fn get_num_companions(state: &mut LuaState) -> LuaResult<u32> {
    let kind = read_companion_kind(state)?;
    let count = {
        let sim = borrow_state(state)?;
        match kind {
            CompanionKind::Mount => selected_mounts(&sim).len(),
            CompanionKind::Critter => selected_critters(&sim).len(),
        }
    };
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn read_companion_info(
    sim: &SimState,
    kind: CompanionKind,
    index: usize,
) -> Option<(u32, CompanionMetadata)> {
    let spell_id = selected_companion_spell(sim, kind, index)?;
    let metadata = sim.gameplay.companions.companion_metadata.get(&spell_id)?;
    Some((spell_id, metadata.clone()))
}

fn get_companion_info(state: &mut LuaState) -> LuaResult<u32> {
    let kind = read_companion_kind(state)?;
    let index = f64::from_stack(state, 2)?;
    if index == 0.0 {
        return Err(runtime_error("Usage: GetCompanionInfo(type, index)"));
    }
    let row = {
        let sim = borrow_state(state)?;
        if index >= 1.0 {
            read_companion_info(&sim, kind, index as usize - 1)
        } else {
            None
        }
    };
    let Some((spell_id, metadata)) = row else {
        return Ok(0);
    };
    push_companion_info(state, spell_id, &metadata);
    Ok(5)
}

fn push_companion_info(state: &mut LuaState, spell_id: u32, row: &CompanionMetadata) {
    let name = row
        .name
        .as_ref()
        .map_or(Val::Nil, |name| create_string(state, name));
    let icon = row
        .icon_path
        .as_ref()
        .map_or(Val::Nil, |path| create_string(state, path));
    state.push(Val::Num(f64::from(row.creature_id)));
    state.push(name);
    state.push(Val::Num(f64::from(spell_id)));
    state.push(icon);
    state.push(if row.active { Val::Num(1.0) } else { Val::Nil });
}

// Request-11 Q5: this wrapper queries the companion spell, not creature metadata.
fn read_cooldown_index(state: &LuaState) -> LuaResult<f64> {
    let value = stack_val(state, 2);
    let index = match value {
        Val::Num(index) => Some(index),
        Val::Str(_) => val_to_string(state, value).and_then(|s| s.trim().parse::<f64>().ok()),
        _ => None,
    };
    match index {
        Some(index) if index != 0.0 => Ok(index),
        _ => Err(runtime_error("Usage: GetCompanionCooldown(type, index)")),
    }
}

fn get_companion_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let kind = read_companion_kind(state)
        .map_err(|_| runtime_error("Usage: GetCompanionCooldown(type, index)"))?;
    let index = read_cooldown_index(state)?;
    let (start, duration, enable) = {
        let sim = borrow_state(state)?;
        if sim.gameplay.companions.companion_player_absent || index < 1.0 {
            return Ok(0);
        }
        let Some(spell_id) = selected_companion_spell(&sim, kind, index as usize - 1) else {
            return Ok(0);
        };
        recovery::companion_cooldown_times(&sim, spell_id, (sim.clock.now_us / 1000) as u32)
    };
    state.push(Val::Num(start));
    state.push(Val::Num(duration));
    state.push(Val::Num(enable));
    Ok(3)
}

pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    if borrow_state(lua.state_mut())?.profile.source_family == crate::SourceFamily::WrathTitan {
        for (n, f) in [
            ("GetNumCompanions", get_num_companions as RustFn),
            ("GetCompanionInfo", get_companion_info),
            ("GetCompanionCooldown", get_companion_cooldown),
        ] {
            lua.register_function(n, f)?;
        }
    }
    Ok(())
}
