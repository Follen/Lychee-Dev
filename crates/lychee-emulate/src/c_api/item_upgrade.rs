// Adapted from Osso/wow-ui-sim@41075c91 (c_api/item_upgrade_eligibility.rs, item_upgrade_preview.rs and item_spell/c_container.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
use serde::Deserialize;
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum ItemSlot {
    Bag(i32, i32),
    Equipment(u32),
}
impl ItemSlot {
    fn read(state: &mut LuaState, value: Val) -> Option<Self> {
        let mut number = |key| match crate::lua_api::methods::table_get(state, value, key) {
            Val::Num(n)
                if n.is_finite()
                    && n.fract() == 0.
                    && (i32::MIN as f64..=i32::MAX as f64).contains(&n) =>
            {
                Some(n as i32)
            }
            _ => None,
        };
        if let Some(id) = number("equipmentSlotIndex") {
            return Some(Self::Equipment(id.try_into().ok()?));
        }
        Some(Self::Bag(number("bagID")?, number("slotIndex")?))
    }
    fn item_id(self, s: &crate::SimState) -> Option<u32> {
        match self {
            Self::Bag(bag, index) => s
                .bags
                .get(&bag)?
                .get(usize::try_from(index.checked_sub(1)?).ok()?)?
                .map(|(id, _)| id),
            Self::Equipment(slot) => s.equipment.get("player")?.get(&slot).copied(),
        }
    }
}
#[derive(Default)]
pub struct Upgrades {
    pub eligible: std::collections::BTreeMap<ItemSlot, u32>,
    pub selected: Option<ItemSlot>,
    pub previews: std::collections::BTreeMap<u32, UpgradePreview>,
}
fn can_upgrade(state: &mut LuaState) -> LuaResult<u32> {
    let slot = ItemSlot::read(state, stack_val(state, 1))
        .ok_or_else(|| runtime_error("expected a bag or equipment ItemLocation"))?;
    let s = sim(state)?;
    let eligible = slot
        .item_id(&s)
        .is_some_and(|id| s.gameplay.upgrades.eligible.get(&slot) == Some(&id));
    drop(s);
    lua_values!(state, Val::Bool(eligible))
}
fn select(state: &mut LuaState) -> LuaResult<u32> {
    let slot = ItemSlot::read(state, stack_val(state, 1));
    set_selected(state, slot)
}
fn set_selected(state: &mut LuaState, slot: Option<ItemSlot>) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.upgrades.selected = slot;
    if sim(state)?.profile.source_family.is_mainline_family() {
        crate::lua_api::frame::event(state, "ITEM_UPGRADE_MASTER_SET_ITEM", &[])?;
    }
    Ok(0)
}
fn close(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.upgrades.selected = None;
    super::player_interaction_manager::close(state, 53)?;
    Ok(0)
}
fn selected_preview(state: &LuaState) -> LuaResult<Option<UpgradePreview>> {
    let s = sim(state)?;
    let u = &s.gameplay.upgrades;
    Ok(u.selected
        .and_then(|slot| slot.item_id(&s))
        .and_then(|id| u.previews.get(&id))
        .cloned())
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpgradePreview {
    info: serde_json::Value,
    current_item_level: u32,
    is_pvp_item_level: bool,
    #[serde(default)]
    is_bound: bool,
    #[serde(default)]
    effects: Vec<(String, Option<String>)>,
    #[serde(default)]
    pvp_levels: Option<(u32, u32)>,
}

fn item_info(state: &mut LuaState) -> LuaResult<u32> {
    let preview = some_or_return!(selected_preview(state)?, Ok(0));
    lua_values!(
        state,
        crate::lua_api::encoding::json_to_lua_value(state, preview.info)
    )
}
fn current_level(state: &mut LuaState) -> LuaResult<u32> {
    let preview = some_or_return!(selected_preview(state)?, Ok(0));
    lua_values!(
        state,
        Val::Num(f64::from(preview.current_item_level)),
        Val::Bool(preview.is_pvp_item_level),
    )
}
fn effect(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let (original, upgrade) = some_or_return!(
        selected_preview(state)?.and_then(|preview| {
            let offset = index.checked_sub(1)? as usize;
            preview.effects.get(offset).cloned()
        }),
        Ok(0)
    );
    let original = create_string(state, &original);
    let upgraded = upgrade.map_or(Val::Nil, |text| create_string(state, &text));
    lua_values!(state, original, upgraded)
}
fn pvp_levels(state: &mut LuaState) -> LuaResult<u32> {
    let (current, upgraded) = some_or_return!(
        selected_preview(state)?.and_then(|preview| preview.pvp_levels),
        Ok(0)
    );
    lua_values!(
        state,
        Val::Num(f64::from(current)),
        Val::Num(f64::from(upgraded))
    )
}
fn is_bound(state: &mut LuaState) -> LuaResult<u32> {
    let bound = selected_preview(state)?.is_some_and(|preview| preview.is_bound);
    lua_values!(state, Val::Bool(bound))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_ItemUpgrade", {
        "SetItemUpgradeFromLocation" => select,
        "ClearItemUpgrade" => |state| set_selected(state, None),
    })?;
    if sim(state)?.profile.source_family != crate::SourceFamily::WrathTitan {
        c_ns!(state, "C_ItemUpgrade", { "CanUpgradeItem" => can_upgrade })?;
    }
    if sim(state)?.profile.source_family.is_mainline_family() {
        c_ns!(state, "C_ItemUpgrade", {
            "CloseItemUpgrade" => close,
            "GetItemUpgradeItemInfo" => item_info,
            "IsItemBound" => is_bound,
            "GetItemUpgradeCurrentLevel" => current_level,
            "GetNumItemUpgradeEffects" => lua_get!(|state| {
                (selected_preview(state)?.map_or(0, |preview| preview.effects.len())) as f64
            }),
            "GetItemUpgradeEffect" => effect,
            "GetItemUpgradePvpItemLevelDeltaValues" => pvp_levels,
        })?;
    }
    Ok(())
}
