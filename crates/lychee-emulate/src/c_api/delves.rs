// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/delves_ui.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
#[derive(Default)]
pub struct Delves {
    pub active_tier: Option<i32>,
    pub world_tier: Option<u32>,
    pub active: bool,
    pub lair: bool,
    pub lfg: bool,
    pub background_widget: u32,
    pub title: Option<String>,
    pub affix_tree: Option<u32>,
    pub entrance_type: i32,
    pub entrance_pde: i32,
    pub eligibility_map: Option<i32>,
    pub curio_links: std::collections::BTreeMap<(u32, u32), String>,
}
const DEFAULT_ACTIVE_TIER: i32 = 4;
const WORLD_TIER_NORMAL: f64 = 1.0;
const DELVE_HEADER: &str = "Fungal Folly";
const DELVE_DESCRIPTION: &str = "The Fungal Folly winds deeper with every tier.";
const DELVE_ENTRANCE_MAP_ID: i32 = 2339;
const LOCKED_TIER_REASON: &str = "Complete Tier 4 to unlock this delve tier.";
const UNKNOWN_TIER_REASON: &str = "Unknown tier";
const DELVE_ITEM_REWARD_ID: i32 = 228361;
const DELVE_CURRENCY_REWARD_ID: i32 = 2815;
const TIER_REWARD_ITEM: i32 = 0;
const TIER_REWARD_CURRENCY: i32 = 1;
const DEFAULT_ITEM_CREATION_CONTEXT: i32 = 0;

const COMPANION_ID: f64 = 4401.0;
const COMPANION_PDE_ID: f64 = 9101.0;
const COMPANION_TRAIT_TREE_ID: f64 = 9201.0;
const COMPANION_FACTION_ID: f64 = 2507.0;
const COMPANION_DISPLAY_ID: f64 = 111999.0;
const ROLE_NODE_ID: f64 = 9301.0;
const UTILITY_CURIO_NODE_ID: f64 = 9302.0;
const COMBAT_CURIO_NODE_ID: f64 = 9303.0;
const FLAVOR_NODE_ID: f64 = 9304.0;
const FLAVOR_NODE_NAME: &str = "Brann's Favorite";

c_ns_fns! { install, "C_DelvesUI";
    "GetActiveDelveTier" => get_active_delve_tier,
    "GetCompanionInfoForActivePlayer" => lua_get!(|state| Val::Num(COMPANION_ID)),
    "GetFactionForCompanion" => get_faction_for_companion,
    "GetCreatureDisplayInfoForCompanion" => get_creature_display_info_for_companion,
    "GetCurioLink" => get_curio_link,
    "GetCurioNodeForCompanion" => get_curio_node_for_companion,
    "GetCurioRarityByTraitCondAccountElementID" => get_curio_rarity_by_trait_cond_account_element_id,
    "GetCurrentDelvesSeasonNumber" => sim_const!(Val::Num(1.0)),
    "GetDelveEntranceBackgroundWidgetSetID" => sim_get!(|h| {
        f64::from(h.gameplay.delves.background_widget)
    }),
    "GetDelveEntranceDescriptionString" => lua_get!(|state| create_string(state, DELVE_DESCRIPTION)),
    "GetDelveEntranceHeaderString" => lua_get!(|state| create_string(state, DELVE_HEADER)),
    "GetDelveEntranceTitleString" => |state| get_title(state),
    "GetDelveEntranceMapID" => lua_get!(|state| Val::Num(DELVE_ENTRANCE_MAP_ID as f64)),
    "GetDelveEntranceTiers" => lua_get!(|state| {
        lua_array!(state, tier in tier_rows().iter() => build_tier_info(state, *tier))
    }),
    "GetDelvesMinRequiredLevel" => sim_const!(Val::Num(80.0)),
    "GetFlavorNodeForCompanion" => get_flavor_node_for_companion,
    "GetFlavorNodeNameForCompanion" => get_flavor_node_name_for_companion,
    "GetPlayerCompanionPDEID" => lua_get!(|state| Val::Num(COMPANION_PDE_ID)),
    "GetRoleNodeForCompanion" => get_role_node_for_companion,
    "GetRoleSubtreeForCompanion" => get_role_subtree_for_companion,
    "GetTieredEntrancePDEID" => sim_get!(|h| f64::from(h.gameplay.delves.entrance_pde)),
    "GetTraitTreeForCompanion" => get_trait_tree_for_companion,
    "GetUnseenCuriosBySlotType" => sim_empty_table!(),
    "GetWorldTierDifficultyForActivePlayer" => get_world_tier_difficulty_for_active_player,
    "HasActiveDelve" => sim_get!(|h| h.gameplay.delves.active),
    "IsDelveEntranceTierEnabled" => is_delve_entrance_tier_enabled,
    "RequestPartyEligibilityForDelveTiers" => request_party_eligibility_for_delve_tiers,
    "SaveSeenCuriosBySlotType" => sim_noop!(),
    "SelectDelveEntranceTier" => select_delve_entrance_tier,
    "HasActiveLair" => sim_get!(|h| h.gameplay.delves.lair),
    "HasActiveLFGLair" => sim_get!(|sim| sim.gameplay.delves.lair && sim.gameplay.delves.lfg),
    "IsInLair" => sim_get!(|sim| sim.gameplay.delves.lair && sim.gameplay.delves.active),
    "GetTieredEntranceType" => get_tiered_entrance_type,
    "GetTieredEntranceOptionalAffixTraitTreeID" => get_affix_tree,
}
fn get_active_delve_tier(state: &mut LuaState) -> LuaResult<u32> {
    let active_tier = borrow_state(state)?
        .gameplay
        .delves
        .active_tier
        .unwrap_or(DEFAULT_ACTIVE_TIER);
    push_tier_info(state, active_tier);
    Ok(1)
}

fn get_creature_display_info_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, Val::Num(COMPANION_DISPLAY_ID))
}

fn get_curio_link(state: &mut LuaState) -> LuaResult<u32> {
    let rarity = crate::bridge::stack_val(state, 2);
    if lychee_lua_vm::table_security::is_secret_value(state, rarity) {
        return Err(lychee_lua_vm::runtime_error(
            "C_DelvesUI.GetCurioLink: argument 2 is NeverSecret",
        ));
    }
    // INFERRED strict u32 rarity representation; no native enum membership claim.
    let rarity = match rarity {
        Val::Num(number)
            if number.is_finite()
                && number.fract() == 0.0
                && number >= 0.0
                && number <= u32::MAX as f64 =>
        {
            number as u32
        }
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "C_DelvesUI.GetCurioLink: rarity must be a finite integral u32 number",
            ));
        }
    };
    // INFERRED public-only identifier permissions inherited from the shared reader.
    let spell_id = {
        let value = crate::bridge::stack_val(state, 1);
        if lychee_lua_vm::table_security::is_secret_value(state, value) {
            return Err(lychee_lua_vm::runtime_error(
                "spell identifier must be public",
            ));
        }
        match value {
            Val::Num(n)
                if n.is_finite() && n.fract() == 0. && (0.0..=u32::MAX as f64).contains(&n) =>
            {
                Some(n as u32)
            }
            _ => val_to_string(state, value).and_then(|s| s.parse().ok()),
        }
    };
    let link = {
        let sim = crate::lua_api::methods::borrow_state(state)?;
        spell_id.and_then(|id| sim.gameplay.delves.curio_links.get(&(id, rarity)).cloned())
    };
    // INFERRED miss error: the cached declaration requires a nonnil link.
    let link = link.ok_or_else(|| {
        lychee_lua_vm::runtime_error("C_DelvesUI.GetCurioLink: no host-declared curio link")
    })?;
    lua_values!(state, create_string(state, &link))
}

fn get_curio_node_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let curio_type = i32::from_stack(state, 1).unwrap_or_default();
    let node_id = match curio_type {
        1 => UTILITY_CURIO_NODE_ID,
        2 => COMBAT_CURIO_NODE_ID,
        _ => UTILITY_CURIO_NODE_ID,
    };
    lua_values!(state, Val::Num(node_id))
}

fn get_curio_rarity_by_trait_cond_account_element_id(state: &mut LuaState) -> LuaResult<u32> {
    let _id = i32::from_stack(state, 1).unwrap_or_default();
    lua_values!(state, Val::Num(1.0))
}

fn get_faction_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, Val::Num(COMPANION_FACTION_ID))
}

fn get_flavor_node_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, Val::Num(FLAVOR_NODE_ID))
}

fn get_flavor_node_name_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, create_string(state, FLAVOR_NODE_NAME))
}

fn get_role_node_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, Val::Num(ROLE_NODE_ID))
}

fn get_role_subtree_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let role_type = i32::from_stack(state, 1).unwrap_or_default();
    let _companion_id = f64::from_stack(state, 2).ok();
    let subtree_id = match role_type {
        0 => 9401.0,
        1 => 9402.0,
        2 => 9403.0,
        _ => 9401.0,
    };
    lua_values!(state, Val::Num(subtree_id))
}

fn get_trait_tree_for_companion(state: &mut LuaState) -> LuaResult<u32> {
    let _companion_id = f64::from_stack(state, 1).ok();
    lua_values!(state, Val::Num(COMPANION_TRAIT_TREE_ID))
}

fn get_world_tier_difficulty_for_active_player(state: &mut LuaState) -> LuaResult<u32> {
    let selected = crate::lua_api::methods::borrow_state(state)?
        .gameplay
        .delves
        .world_tier;
    lua_values!(
        state,
        Val::Num(selected.map_or(WORLD_TIER_NORMAL, f64::from))
    )
}

fn is_delve_entrance_tier_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let tier = i32::from_stack(state, 1).unwrap_or_default();
    if let Some(info) = tier_rows().iter().find(|info| info.tier == tier) {
        state.push(Val::Bool(info.unlocked));
        if info.unlocked {
            state.push(Val::Nil);
        } else {
            let reason = create_string(state, info.locked_reason.unwrap_or(LOCKED_TIER_REASON));
            state.push(reason);
        }
        return Ok(2);
    }
    state.push(Val::Bool(false));
    let reason = create_string(state, UNKNOWN_TIER_REASON);
    state.push(reason);
    Ok(2)
}

fn request_party_eligibility_for_delve_tiers(state: &mut LuaState) -> LuaResult<u32> {
    let map_id =
        lychee_lua_vm::table_security::unwrap_secret(state, crate::bridge::stack_val(state, 1))?;
    // INFERRED i32 storage range; authenticate before validating or mutating.
    let map_id = match map_id {
        Val::Num(number)
            if number.is_finite()
                && number.fract() == 0.0
                && number >= i32::MIN as f64
                && number <= i32::MAX as f64 =>
        {
            number as i32
        }
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "C_DelvesUI.RequestPartyEligibilityForDelveTiers: mapID must be a finite integral i32 number",
            ));
        }
    };
    crate::lua_api::methods::borrow_state_mut(state)?
        .gameplay
        .delves
        .eligibility_map = Some(map_id);
    Ok(0)
}

fn select_delve_entrance_tier(state: &mut LuaState) -> LuaResult<u32> {
    let tier = i32::from_stack(state, 1).unwrap_or(DEFAULT_ACTIVE_TIER);
    if tier_rows().iter().any(|info| info.tier == tier) {
        borrow_state_mut(state)?.gameplay.delves.active_tier = Some(tier);
    }
    Ok(0)
}

fn tier_rows() -> [TierInfoRow; 5] {
    TIER_ROWS
}

fn push_tier_info(state: &mut LuaState, tier: i32) {
    let row = tier_rows()
        .into_iter()
        .find(|info| info.tier == tier)
        .unwrap_or(TierInfoRow {
            tier: DEFAULT_ACTIVE_TIER,
            unlocked: true,
            suggested_ilvl: 610,
            modifier_widget_set_id: 4404,
            tier_description: "Tier 4",
            locked_reason: None,
        });
    let tier_info = build_tier_info(state, row);
    state.push(tier_info);
}

fn build_tier_info(state: &mut LuaState, row: TierInfoRow) -> Val {
    let entry = lua_obj!(state, {
        "tier" => Val::Num(row.tier as f64),
        "unlocked" => Val::Bool(row.unlocked),
        "suggestedILvl" => Val::Num(row.suggested_ilvl as f64),
        "modifierUIWidgetSetID" => Val::Num(row.modifier_widget_set_id as f64),
        "tierDescription" => create_string(state, row.tier_description),
    });
    match row.locked_reason {
        Some(reason) => {
            let locked_reason = create_string(state, reason);
            table_set(state, entry, "lockedReason", locked_reason);
        }
        None => table_set(state, entry, "lockedReason", Val::Nil),
    }
    set_patch_12_1_tier_info_fields(state, entry);
    entry
}

fn set_patch_12_1_tier_info_fields(state: &mut LuaState, entry: Val) {
    let rewards = build_tier_rewards(state);
    table_set(state, entry, "rewards", rewards);
    // 0 = no tooltip override; the field is Nilable=false in cached docs.
    table_set(state, entry, "overrideTooltipSpellID", Val::Num(0.0));
    // Cached DelvesUIDocumentation.lua names this queueAsLFG (page: isLFG).
    table_set(state, entry, "queueAsLFG", Val::Bool(false));
}

fn build_tier_rewards(state: &mut LuaState) -> Val {
    lua_array!(state, reward in TIER_REWARDS.iter() => build_tier_reward(state, *reward))
}

fn build_tier_reward(state: &mut LuaState, reward: TierRewardRow) -> Val {
    lua_obj!(state, {
        "id" => Val::Num(f64::from(reward.id)),
        "quantity" => Val::Num(f64::from(reward.quantity)),
        "rewardType" => Val::Num(f64::from(reward.reward_type)),
        "context" => Val::Num(f64::from(reward.context)),
    })
}
#[derive(Clone, Copy)]
struct TierRewardRow {
    id: i32,
    quantity: i32,
    reward_type: i32,
    context: i32,
}

const TIER_REWARDS: [TierRewardRow; 2] = [
    TierRewardRow {
        id: DELVE_ITEM_REWARD_ID,
        quantity: 1,
        reward_type: TIER_REWARD_ITEM,
        context: DEFAULT_ITEM_CREATION_CONTEXT,
    },
    TierRewardRow {
        id: DELVE_CURRENCY_REWARD_ID,
        quantity: 25,
        reward_type: TIER_REWARD_CURRENCY,
        context: DEFAULT_ITEM_CREATION_CONTEXT,
    },
];

#[derive(Clone, Copy)]
struct TierInfoRow {
    tier: i32,
    unlocked: bool,
    suggested_ilvl: i32,
    modifier_widget_set_id: i32,
    tier_description: &'static str,
    locked_reason: Option<&'static str>,
}

const TIER_ROWS: [TierInfoRow; 5] = [
    TierInfoRow {
        tier: 1,
        unlocked: true,
        suggested_ilvl: 571,
        modifier_widget_set_id: 4401,
        tier_description: "Tier 1",
        locked_reason: None,
    },
    TierInfoRow {
        tier: 2,
        unlocked: true,
        suggested_ilvl: 584,
        modifier_widget_set_id: 4402,
        tier_description: "Tier 2",
        locked_reason: None,
    },
    TierInfoRow {
        tier: 3,
        unlocked: true,
        suggested_ilvl: 597,
        modifier_widget_set_id: 4403,
        tier_description: "Tier 3",
        locked_reason: None,
    },
    TierInfoRow {
        tier: 4,
        unlocked: true,
        suggested_ilvl: 610,
        modifier_widget_set_id: 4404,
        tier_description: "Tier 4",
        locked_reason: None,
    },
    TierInfoRow {
        tier: 5,
        unlocked: false,
        suggested_ilvl: 623,
        modifier_widget_set_id: 4405,
        tier_description: "Tier 5",
        locked_reason: Some(LOCKED_TIER_REASON),
    },
];

pub(crate) fn get_title(state: &mut LuaState) -> LuaResult<u32> {
    let title = borrow_state(state)?.gameplay.delves.title.clone();
    match title {
        Some(title) => {
            let title = create_string(state, &title);
            state.push(title);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(crate) fn get_tiered_entrance_type(state: &mut LuaState) -> LuaResult<u32> {
    let entrance_type = borrow_state(state)?.gameplay.delves.entrance_type;
    lua_values!(state, Val::Num(f64::from(entrance_type)))
}

pub(crate) fn get_affix_tree(state: &mut LuaState) -> LuaResult<u32> {
    let tree = borrow_state(state)?.gameplay.delves.affix_tree;
    lua_values!(state, tree.map_or(Val::Nil, |id| Val::Num(f64::from(id))))
}
