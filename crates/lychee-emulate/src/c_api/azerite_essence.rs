// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_azerite_essence.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::methods::{call_function_state, create_string};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::BTreeMap;

gameplay_view!(essences_state, essences_state_mut: AzeriteEssenceState => azerite_essence);

#[derive(Clone, Debug, Default)]
pub struct AzeriteEssenceState {
    pub milestones: Vec<AzeriteEssenceMilestoneInfo>,
    pub essences: BTreeMap<i32, AzeriteEssenceInfo>,
    pub essence_order: Vec<i32>,
    pub source_faction_selector_result: Option<i32>,
    pub tooltip_source_overrides: BTreeMap<(i32, u32), (String, String)>,
    pub pending_activation_essence: Option<i32>,
    pub num_unlocked: i32,
    pub is_at_forge: bool,
    pub has_never_activated: bool,
    pub has_neck_equipped: bool,
    pub neck_power_level: i32,
}

#[derive(Clone, Debug)]
pub struct AzeriteEssenceMilestoneInfo {
    pub id: i32,
    pub required_level: i32,
    pub slot: Option<i32>,
    pub unlocked: bool,
    pub can_unlock: bool,
    pub is_major_slot: bool,
    pub swirl_scale: f32,
    pub requires_only_aura: bool,
    pub spell_id: i32,
    pub rank: Option<i32>,
    pub active_essence_id: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct AzeriteEssenceInfo {
    pub id: i32,
    pub name: String,
    pub rank: i32,
    pub icon: i32,
    pub unlocked: bool,
    pub valid: bool,
    pub access_rank: i32,
    pub has_never_activated: bool,
}

fn ordered_essences(state: &LuaState) -> LuaResult<Vec<AzeriteEssenceInfo>> {
    let azerite_essence = essences_state(state)?;
    let order = &azerite_essence.essence_order;
    let map = &azerite_essence.essences;
    let mut out = Vec::with_capacity(order.len());
    for id in order {
        if let Some(entry) = map.get(id) {
            out.push(entry.clone());
        }
    }
    Ok(out)
}

fn get_essence_info(state: &mut LuaState) -> LuaResult<u32> {
    let essence_id = i32::from_stack(state, 1)?;
    let essence = some_or_return!(
        essences_state(state)?.essences.get(&essence_id).cloned(),
        lua_values!(state, Val::Nil)
    );
    lua_values!(state, build_essence_table(state, &essence))
}

fn get_milestone_essence(state: &mut LuaState) -> LuaResult<u32> {
    let milestone_id = i32::from_stack(state, 1)?;
    let active = {
        essences_state(state)?
            .milestones
            .iter()
            .find(|m| m.id == milestone_id)
            .and_then(|m| m.active_essence_id)
    };
    lua_values!(state, optional_id_val(active))
}

fn get_milestone_info(state: &mut LuaState) -> LuaResult<u32> {
    let milestone_id = i32::from_stack(state, 1)?;
    let milestone = some_or_return!(
        find_milestone(state, milestone_id)?,
        lua_values!(state, Val::Nil)
    );
    lua_values!(state, build_milestone_table(state, &milestone))
}

fn get_milestone_spell(state: &mut LuaState) -> LuaResult<u32> {
    let milestone_id = i32::from_stack(state, 1)?;
    let milestone = some_or_return!(
        find_milestone(state, milestone_id)?,
        lua_values!(state, Val::Nil)
    );
    lua_values!(state, milestone.spell_id)
}

fn set_pending_activation_essence(state: &mut LuaState) -> LuaResult<u32> {
    let new_id = i32::from_stack(state, 1)?;
    let previous = {
        let mut azerite_essence = essences_state_mut(state)?;
        let prev = azerite_essence.pending_activation_essence;
        azerite_essence.pending_activation_essence = Some(new_id);
        prev
    };
    fire_pending_changed(state, previous, Some(new_id))?;
    Ok(0)
}

fn clear_pending_activation_essence(state: &mut LuaState) -> LuaResult<u32> {
    let previous = {
        let mut azerite_essence = essences_state_mut(state)?;
        let prev = azerite_essence.pending_activation_essence;
        azerite_essence.pending_activation_essence = None;
        prev
    };
    if previous.is_none() {
        return Ok(0);
    }
    fire_pending_changed(state, previous, None)?;
    Ok(0)
}

fn fire_pending_changed(
    state: &mut LuaState,
    previous: Option<i32>,
    new: Option<i32>,
) -> LuaResult<()> {
    let prev_val = optional_id_val(previous);
    let new_val = optional_id_val(new);
    event(
        state,
        "PENDING_AZERITE_ESSENCE_CHANGED",
        &[prev_val, new_val],
    )
}

fn activate_essence(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; essence_id: i32, milestone_id: i32);
    let activation = try_activate_essence(state, essence_id, milestone_id)?;
    let Some(rank) = activation else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    event(
        state,
        "AZERITE_ESSENCE_ACTIVATED",
        &[Val::Num(essence_id as f64), Val::Num(milestone_id as f64)],
    )?;
    event(
        state,
        "AZERITE_ESSENCE_CHANGED",
        &[Val::Num(essence_id as f64), Val::Num(rank as f64)],
    )?;
    lua_values!(state, true)
}

fn try_activate_essence(
    state: &mut LuaState,
    essence_id: i32,
    milestone_id: i32,
) -> LuaResult<Option<i32>> {
    let azerite = &mut *essences_state_mut(state)?;
    let Some(essence_rank) = azerite.essences.get(&essence_id).map(|e| e.rank) else {
        return Ok(None);
    };
    let Some(milestone) = azerite.milestones.iter_mut().find(|m| m.id == milestone_id) else {
        return Ok(None);
    };
    if !milestone.unlocked {
        return Ok(None);
    }
    milestone.active_essence_id = Some(essence_id);
    if azerite.pending_activation_essence == Some(essence_id) {
        azerite.pending_activation_essence = None;
    }
    azerite.has_never_activated = false;
    if let Some(entry) = azerite.essences.get_mut(&essence_id) {
        entry.has_never_activated = false;
    }
    Ok(Some(essence_rank))
}

fn essence_activation_allowed(
    state: &LuaState,
    essence_id: i32,
    milestone_id: i32,
) -> LuaResult<bool> {
    let sim = sim(state)?;
    if sim.world.in_combat {
        return Ok(false);
    }
    let Some(essence) = sim.gameplay.azerite_essence.essences.get(&essence_id) else {
        return Ok(false);
    };
    if !essence.unlocked {
        return Ok(false);
    }
    let Some(milestone) = sim
        .gameplay
        .azerite_essence
        .milestones
        .iter()
        .find(|m| m.id == milestone_id)
    else {
        return Ok(false);
    };
    Ok(milestone.unlocked)
}

fn is_at_forge(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, essences_state(state)?.is_at_forge)
}

fn close_forge(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut azerite_essence = essences_state_mut(state)?;
        azerite_essence.is_at_forge = false;
    }
    event(state, "AZERITE_ESSENCE_FORGE_CLOSE", &[])?;
    hide_azerite_essence_panel(state)?;
    Ok(0)
}

fn hide_azerite_essence_panel(state: &mut LuaState) -> LuaResult<()> {
    let hide_panel =
        crate::lua_api::methods::table_get_static(state, Val::Table(state.global), "HideUIPanel");
    let panel = crate::lua_api::methods::table_get_static(
        state,
        Val::Table(state.global),
        "AzeriteEssenceUI",
    );
    if matches!(hide_panel, Val::Function(_)) && !matches!(panel, Val::Nil) {
        call_function_state(state, hide_panel, &[panel])?;
    }
    Ok(())
}

fn unlock_milestone(state: &mut LuaState) -> LuaResult<u32> {
    let milestone_id = i32::from_stack(state, 1)?;
    let unlocked = {
        let mut azerite_essence = essences_state_mut(state)?;
        match azerite_essence
            .milestones
            .iter_mut()
            .find(|m| m.id == milestone_id)
        {
            Some(m) => {
                m.unlocked = true;
                m.can_unlock = false;
                true
            }
            None => false,
        }
    };
    if !unlocked {
        state.push(Val::Bool(false));
        return Ok(1);
    }
    event(
        state,
        "AZERITE_ESSENCE_MILESTONE_UNLOCKED",
        &[Val::Num(milestone_id as f64)],
    )?;
    lua_values!(state, true)
}

fn get_essence_hyperlink(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; essence_id: i32, rank: i32);
    let essence = some_or_return!(
        essences_state(state)?.essences.get(&essence_id).cloned(),
        lua_values!(state, Val::Nil)
    );
    let link = format!(
        "|cffa335ee|Hazessence:{}:{}|h[{}]|h|r",
        essence_id, rank, essence.name
    );
    lua_values!(state, &link)
}

fn find_milestone(
    state: &LuaState,
    milestone_id: i32,
) -> LuaResult<Option<AzeriteEssenceMilestoneInfo>> {
    Ok(essences_state(state)?
        .milestones
        .iter()
        .find(|m| m.id == milestone_id)
        .cloned())
}

fn build_milestone_table(state: &mut LuaState, milestone: &AzeriteEssenceMilestoneInfo) -> Val {
    lua_record!(state, {
        "ID" => milestone.id,
        "requiredLevel" => milestone.required_level,
        "slot" => optional_id_val(milestone.slot),
        "unlocked" => milestone.unlocked,
        "canUnlock" => milestone.can_unlock,
        "isMajorSlot" => milestone.is_major_slot,
        "swirlScale" => milestone.swirl_scale,
        "requiresOnlyAura" => milestone.requires_only_aura,
        "spellID" => milestone.spell_id,
        "rank" => optional_id_val(milestone.rank),
    })
}

fn build_essence_table(state: &mut LuaState, essence: &AzeriteEssenceInfo) -> Val {
    let name_val = create_string(state, &essence.name);
    lua_record!(state, {
        "ID" => essence.id,
        "name" => name_val,
        "rank" => essence.rank,
        "icon" => essence.icon,
        "unlocked" => essence.unlocked,
        "valid" => essence.valid,
        "accessRank" => essence.access_rank,
        "hasNeverActivated" => essence.has_never_activated,
    })
}

fn optional_id_val(value: Option<i32>) -> Val {
    match value {
        Some(n) => Val::Num(n as f64),
        None => Val::Nil,
    }
}
c_ns_fns! { install, "C_AzeriteEssence";
    "GetMilestones" => |state| {
        let milestones = essences_state(state)?.milestones.clone();
        lua_values!(
            state,
            lua_array!(state, milestone in milestones.iter() => build_milestone_table(state, milestone)),
        )
    },
    "GetEssences" => |state| {
        let ordered = ordered_essences(state)?;
        lua_values!(
            state,
            lua_array!(state, essence in ordered.iter() => build_essence_table(state, essence)),
        )
    },
    "GetEssenceInfo" => get_essence_info,
    "GetMilestoneEssence" => get_milestone_essence,
    "GetMilestoneInfo" => get_milestone_info,
    "GetMilestoneSpell" => get_milestone_spell,
    "GetNumUnlockedEssences" => sim_get!(gameplay.azerite_essence.num_unlocked as f64),
    "GetPendingActivationEssence" => sim_get!(|h| {
        optional_id_val(h.gameplay.azerite_essence.pending_activation_essence)
    }),
    "HasPendingActivationEssence" => sim_get!(gameplay.azerite_essence.pending_activation_essence.is_some()),
    "SetPendingActivationEssence" => set_pending_activation_essence,
    "ClearPendingActivationEssence" => clear_pending_activation_essence,
    "ActivateEssence" => activate_essence,
    "CanActivateEssence" => lua_get!(|state, essence_id: i32, milestone_id: i32| {
        essence_activation_allowed(state, essence_id, milestone_id)?
    }),
    "CanOpenUI" => sim_get!(gameplay.azerite_essence.has_neck_equipped),
    "IsAtForge" => is_at_forge,
    "CloseForge" => close_forge,
    "UnlockMilestone" => unlock_milestone,
    "HasNeverActivatedAnyEssences" => sim_get!(gameplay.azerite_essence.has_never_activated),
    "GetEssenceHyperlink" => get_essence_hyperlink,
}
