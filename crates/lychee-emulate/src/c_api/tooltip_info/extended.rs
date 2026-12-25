use super::{aura_to_tooltip, publish, unit_aura_by_id_tooltip};
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::sim;
use crate::{DataLookup, ItemTooltipQuery};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    c_ns!(s, "C_TooltipInfo", {
        "GetUnitAuraByAuraInstanceID" => |s| unit_aura_by_id_tooltip(s, None),
        "GetAchievementByID" => get_achievement_tooltip,
        "GetBackpackToken" => get_backpack_token_tooltip,
        "GetCurrencyToken" => get_currency_token_tooltip,
        "GetSpellBookItem" => get_spellbook_item_tooltip,
        "GetPetAction" => get_pet_action_tooltip,
        "GetGuildBankItem" => get_guild_bank_item_tooltip,
        "GetMerchantItem" => get_merchant_item_tooltip,
        "GetInboxItem" => get_inbox_item_tooltip,
        "GetInventoryItemByID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            item_or_fallback(s, id)
        },
        "GetOwnedItemByID" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            item_or_fallback(s, id)
        },
        "GetItemKey" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            item_or_fallback(s, id)
        },
        "GetItemByGUID" => get_item_by_guid_tooltip,
        "GetBagItemChild" => |s| super::bag_item(s),
        "GetMountBySpellID" => get_mount_by_spell_tooltip,
        "GetShapeshift" => get_shapeshift_tooltip,
        "GetQuestPartyProgress" => get_quest_tooltip,
        "GetQuestLogSpecialItem" => get_quest_log_special_item,
        "GetQuestLogItem" => get_quest_reward_tooltip,
        "GetQuestLogCurrency" => get_quest_reward_currency_tooltip,
        "GetQuestItem" => get_quest_reward_tooltip,
        "GetQuestCurrency" => get_quest_reward_currency_tooltip,
        "GetRecipeResultItem" => get_recipe_tooltip,
        "GetRecipeResultItemForOrder" => get_recipe_tooltip,
        "GetRecipeReagentItem" => get_recipe_tooltip,
        "GetRecipeRankInfo" => get_recipe_tooltip,
        "GetTalent" => get_talent_tooltip,
        "GetPvpTalent" => get_talent_tooltip,
        "GetTraitEntry" => get_trait_entry_tooltip,
        "GetSlottedKeystone" => get_slotted_keystone_tooltip,
        "GetWeeklyReward" => get_weekly_reward_tooltip,
        "GetSendMailItem" => get_send_mail_item_tooltip,
        "GetTotem" => get_totem_tooltip,
        "GetLootItem" => get_loot_slot_tooltip,
        "GetLootCurrency" => get_loot_slot_tooltip,
        "GetLootRollItem" => |s| {
            let roll_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let link = sim(s)?
                .gameplay
                .loot_history
                .iter()
                .find(|r| r.roll_id == roll_id)
                .map(|r| r.item_link.clone());
            match link {
                Some(l) => simple_tooltip(s, 0, roll_id, &l),
                None => Val::Nil.into_stack(s),
            }
        },
        "GetBuybackItem" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let id = idx
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.gameplay.economy.buyback_items.get(i as usize).copied());
            match id {
                Some(item_id) => item_or_fallback(s, item_id),
                None => Val::Nil.into_stack(s),
            }
        },
        "GetCompanionPet" => get_companion_pet_tooltip,
        "GetMinimapMouseover" => get_minimap_mouseover_tooltip,
        "GetWorldCursor" => get_world_cursor_tooltip,
        "GetWorldLootObject" => |s| Val::Nil.into_stack(s),
        "GetArtifactItem" => |s| Val::Nil.into_stack(s),
        "GetArtifactPowerByID" => get_spell_like_tooltip,
        "GetAzeriteEssence" => get_spell_like_tooltip,
        "GetAzeriteEssenceSlot" => |s| Val::Nil.into_stack(s),
        "GetAzeritePower" => |s| {
            let power_id = Option::<u32>::from_stack(s, 3)?.unwrap_or(0);
            simple_tooltip(s, 1, power_id, &format!("Azerite Power #{power_id}"))
        },
        "GetConduit" => get_spell_like_tooltip,
        "GetEnhancedConduit" => get_spell_like_tooltip,
        "GetExistingSocketGem" => |s| Val::Nil.into_stack(s),
        "GetSocketGem" => |s| Val::Nil.into_stack(s),
        "GetSocketedItem" => |s| Val::Nil.into_stack(s),
        "GetSocketedRelic" => |s| Val::Nil.into_stack(s),
        "GetInstanceLockEncountersComplete" => |s| Val::Nil.into_stack(s),
        "GetItemByItemModifiedAppearanceID" => |s| Val::Nil.into_stack(s),
        "GetItemInteractionItem" => |s| Val::Nil.into_stack(s),
        "GetLFGDungeonReward" => |s| Val::Nil.into_stack(s),
        "GetLFGDungeonShortageReward" => |s| Val::Nil.into_stack(s),
        "GetMerchantCostItem" => |s| Val::Nil.into_stack(s),
        "GetOutfit" => |s| Val::Nil.into_stack(s),
        "GetPossession" => |s| Val::Nil.into_stack(s),
        "GetPvpBrawl" => |s| Val::Nil.into_stack(s),
        "GetRuneforgeResultItem" => |s| Val::Nil.into_stack(s),
        "GetTradePlayerItem" => |s| Val::Nil.into_stack(s),
        "GetTradeTargetItem" => |s| Val::Nil.into_stack(s),
        "GetTrainerService" => |s| Val::Nil.into_stack(s),
        "GetUpgradeItem" => |s| Val::Nil.into_stack(s),
    })
}

fn simple_tooltip(s: &mut LuaState, kind: u32, id: u32, title: &str) -> LuaResult<u32> {
    if id == 0 {
        return Val::Nil.into_stack(s);
    }
    let tooltip = serde_json::json!({
        "type": kind,
        "id": id,
        "lines": [{ "type": 0, "leftText": title }],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}

fn item_or_fallback(s: &mut LuaState, id: u32) -> LuaResult<u32> {
    if id == 0 {
        return Val::Nil.into_stack(s);
    }
    if matches!(
        sim(s)?
            .data_provider
            .item_tooltip(ItemTooltipQuery::Item(id)),
        DataLookup::Found { .. }
    ) {
        return publish(s, ItemTooltipQuery::Item(id));
    }
    simple_tooltip(s, 0, id, &format!("Item #{id}"))
}

fn get_achievement_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    if id == 0 {
        return Val::Nil.into_stack(s);
    }
    let earned = sim(s)?.gameplay.achievements.earned.contains(&(id as i32));
    let status = if earned { "Completed" } else { "In Progress" };
    let tooltip = serde_json::json!({
        "type": 12,
        "id": id,
        "lines": [
            { "type": 0, "leftText": format!("Achievement #{id}") },
            { "type": 0, "leftText": status },
        ],
    });
    json_to_lua_value(s, tooltip).into_stack(s)
}

fn get_backpack_token_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let info = {
        let h = sim(s)?;
        idx.checked_sub(1)
            .and_then(|i| h.gameplay.backpack_currencies.get(i as usize).copied())
            .map(|id| {
                let name = h
                    .gameplay
                    .currency_info
                    .get(&id)
                    .and_then(|v| v.get("name")?.as_str())
                    .unwrap_or("Currency")
                    .to_string();
                (id, name)
            })
    };
    match info {
        Some((id, name)) => simple_tooltip(s, 5, id, &name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_currency_token_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let info = {
        let h = sim(s)?;
        idx.checked_sub(1)
            .and_then(|i| h.gameplay.currency_info.iter().nth(i as usize))
            .map(|(&id, v)| {
                let name = v
                    .get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("Currency")
                    .to_string();
                (id, name)
            })
    };
    match info {
        Some((id, name)) => simple_tooltip(s, 5, id, &name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_spellbook_item_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let bank = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
    let spell_id = {
        let h = sim(s)?;
        slot.checked_sub(1).and_then(|i| match bank {
            0 => h.gameplay.known_spells.keys().nth(i as usize).copied(),
            1 => h.gameplay.pet_known_spells.iter().nth(i as usize).copied(),
            _ => None,
        })
    };
    let Some(id) = spell_id else {
        return Val::Nil.into_stack(s);
    };
    let name = match sim(s)?.data_provider.spell_name(id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Spell #{id}"),
    };
    simple_tooltip(s, 1, id, &name)
}

fn get_pet_action_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
    let entry = slot
        .checked_sub(1)
        .and_then(|i| sim(s).ok()?.gameplay.pet_bar.slots.get(i).cloned())
        .filter(|p| p.has_action);
    let Some(p) = entry else {
        return Val::Nil.into_stack(s);
    };
    let title = p
        .name
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("Pet Action #{slot}"));
    simple_tooltip(s, 1, p.spell_id.unwrap_or(slot as u32), &title)
}

fn get_guild_bank_item_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let tab = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
    let slot = Option::<i32>::from_stack(s, 2)?.unwrap_or(0);
    let item_id = sim(s)?
        .gameplay
        .guild
        .bank
        .items
        .get(&(tab, slot))
        .map(|&(id, _)| id);
    match item_id {
        Some(id) => item_or_fallback(s, id),
        None => Val::Nil.into_stack(s),
    }
}

fn get_merchant_item_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let id = {
        let h = sim(s)?;
        slot.checked_sub(1)
            .and_then(|i| h.gameplay.merchant_items.get(i as usize))
            .and_then(|v| v.get("itemID")?.as_u64())
            .map(|n| n as u32)
    };
    match id {
        Some(id) => item_or_fallback(s, id),
        None => Val::Nil.into_stack(s),
    }
}

fn get_inbox_item_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let msg = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let subject = {
        let h = sim(s)?;
        msg.checked_sub(1)
            .and_then(|i| h.gameplay.inbox.get(i as usize))
            .map(|m| m.subject.clone())
    };
    match subject {
        Some(title) => simple_tooltip(s, 0, msg, &title),
        None => Val::Nil.into_stack(s),
    }
}

fn get_item_by_guid_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
    let id = guid
        .rsplit('-')
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    item_or_fallback(s, id)
}

fn get_mount_by_spell_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    if id == 0 {
        return Val::Nil.into_stack(s);
    }
    let name = match sim(s)?.data_provider.spell_name(id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Mount #{id}"),
    };
    simple_tooltip(s, 15, id, &name)
}

fn get_shapeshift_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let form = slot
        .checked_sub(1)
        .and_then(|i| sim(s).ok()?.gameplay.shapes.forms.get(i as usize).cloned());
    match form {
        Some(f) => simple_tooltip(s, 1, f.spell_id, &f.name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_quest_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let qid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
    let title = sim(s)?
        .gameplay
        .quest_log
        .entries
        .iter()
        .find(|q| q.quest_id == Some(qid))
        .map(|q| q.title.clone());
    match title {
        Some(t) => simple_tooltip(s, 4, qid.max(0) as u32, &t),
        None => Val::Nil.into_stack(s),
    }
}

fn get_quest_log_special_item(s: &mut LuaState) -> LuaResult<u32> {
    let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let item = {
        let h = sim(s)?;
        idx.checked_sub(1)
            .and_then(|i| h.gameplay.quest_log.entries.get(i as usize))
            .and_then(|q| q.quest_id.map(|id| (id.max(0) as u32, q.title.clone())))
    };
    match item {
        Some((id, t)) => simple_tooltip(s, 0, id, &t),
        None => Val::Nil.into_stack(s),
    }
}

fn get_quest_reward_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let _ = aura_to_tooltip;
    let kind = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
    let idx = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
    let qid = Option::<u32>::from_stack(s, 3)?;
    let info = {
        let h = sim(s)?;
        let quest_id = qid
            .or_else(|| {
                h.gameplay
                    .quest_offer
                    .as_ref()
                    .map(|o| o.quest_id.max(0) as u32)
            })
            .or_else(|| h.gameplay.quest_log.selected.map(|q| q.max(0) as u32));
        quest_id.filter(|&id| id > 0 && idx > 0).map(|id| {
            let title = h
                .gameplay
                .quest_log
                .entries
                .iter()
                .find(|e| e.quest_id == Some(id as i32))
                .map_or_else(
                    || format!("Quest {id} {kind} #{idx}"),
                    |e| format!("{} ({kind} #{idx})", e.title),
                );
            (id, title)
        })
    };
    match info {
        Some((id, title)) => simple_tooltip(s, 0, id, &title),
        None => Val::Nil.into_stack(s),
    }
}

fn get_quest_reward_currency_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let _kind = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
    let idx = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
    let cur = {
        let h = sim(s)?;
        idx.checked_sub(1).and_then(|i| {
            h.gameplay
                .quest_offer
                .as_ref()
                .and_then(|o| o.currencies.get(i as usize))
                .map(|c| (c.currency_id, c.name.clone()))
        })
    };
    match cur {
        Some((id, name)) => simple_tooltip(s, 5, id, &name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_recipe_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    if id == 0 {
        return Val::Nil.into_stack(s);
    }
    let name = match sim(s)?.data_provider.spell_name(id) {
        DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Recipe #{id}"),
    };
    simple_tooltip(s, 1, id, &name)
}

fn get_talent_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    simple_tooltip(s, 1, id, &format!("Talent #{id}"))
}

fn get_trait_entry_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    simple_tooltip(s, 1, id, &format!("Trait Entry #{id}"))
}

fn get_slotted_keystone_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let ks = sim(s)?.gameplay.keystone;
    match ks {
        Some((map_id, lvl)) => simple_tooltip(s, 0, map_id, &format!("Mythic Keystone +{lvl}")),
        None => Val::Nil.into_stack(s),
    }
}

fn get_weekly_reward_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let dbid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
    if dbid.is_empty() {
        return Val::Nil.into_stack(s);
    }
    simple_tooltip(s, 0, 1, &format!("Great Vault Reward {dbid}"))
}

fn get_send_mail_item_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    let id = idx.checked_sub(1).and_then(|i| {
        sim(s)
            .ok()?
            .gameplay
            .mail_attachments
            .get(i as usize)
            .copied()
    });
    match id {
        Some(id) => item_or_fallback(s, id),
        None => Val::Nil.into_stack(s),
    }
}

fn get_totem_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
    let totem = slot
        .checked_sub(1)
        .and_then(|i| sim(s).ok()?.gameplay.totems.get(i).cloned().flatten());
    match totem {
        Some(t) => simple_tooltip(s, 1, slot as u32, &t.name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_loot_slot_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
    let item_id = slot.checked_sub(1).and_then(|i| {
        sim(s)
            .ok()?
            .gameplay
            .pending_loot
            .as_ref()?
            .get(i)
            .copied()
            .flatten()
            .map(|(id, _)| id)
    });
    match item_id {
        Some(id) => item_or_fallback(s, id),
        None => Val::Nil.into_stack(s),
    }
}

fn get_companion_pet_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
    if guid.is_empty() {
        return Val::Nil.into_stack(s);
    }
    simple_tooltip(s, 10, 1, &guid)
}

fn get_minimap_mouseover_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let zone = sim(s)?.world.zone_name.clone();
    simple_tooltip(s, 8, 1, &zone)
}

fn get_world_cursor_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let unit = sim(s)?.world.units.get("mouseover").cloned();
    match unit {
        Some(u) => simple_tooltip(s, 2, 1, &u.name),
        None => Val::Nil.into_stack(s),
    }
}

fn get_spell_like_tooltip(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
    simple_tooltip(s, 1, id, &format!("Effect #{id}"))
}
