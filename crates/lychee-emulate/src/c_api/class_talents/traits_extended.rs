use super::{talents_state, talents_state_mut};
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{create_table, table_set_num};
use crate::lua_api::sim;
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let ch = sim(state)?.profile.channel;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );

    c_ns!(state, "C_Traits", {
        "CanEditConfig" => |s| {
            let _cfg = Option::<i32>::from_stack(s, 1)?;
            let in_combat = sim(s)?.world.in_combat;
            let restricted = talents_state(s)?.edit_restricted;
            if in_combat {
                (false, "Cannot edit talents in combat").into_stack(s)
            } else if restricted {
                (false, "Talent editing is currently restricted").into_stack(s)
            } else {
                (true, Val::Nil).into_stack(s)
            }
        },
        "CanPurchaseRank" => can_purchase_rank,
        "CanRefundRank" => can_refund_rank,
        "PurchaseRank" => |s| purchase_rank(s, false),
        "PurchaseAllRanks" => |s| purchase_rank(s, true),
        "TryPurchaseAllRanks" => |s| purchase_rank(s, true),
        "TryPurchaseToNode" => |s| purchase_rank(s, false),
        "RefundRank" => |s| refund_rank(s, false),
        "RefundAllRanks" => |s| refund_rank(s, true),
        "TryRefundToNode" => |s| refund_rank(s, false),
        "SetSelection" => set_selection,
        "StageConfig" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let exists = talents_state(s)?.configs.contains_key(&cfg);
            exists.into_stack(s)
        },
        "CommitConfig" => commit_config,
        "RollbackConfig" => rollback_config,
        "ResetTree" => reset_tree,
        "ResetTreeByCurrency" => reset_tree,
        "ConfigHasStagedChanges" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let t = talents_state(s)?;
            let has = t.staged_ranks.keys().any(|&(c, _)| c == cfg)
                || t.staged_selections.keys().any(|&(c, _)| c == cfg);
            drop(t);
            has.into_stack(s)
        },
        "GetStagedChanges" => get_staged_changes,
        "GetStagedChangesCost" => |s| create_table(s).into_stack(s),
        "CascadeRepurchaseRanks" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let node = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let entry = Option::<u32>::from_stack(s, 3)?.unwrap_or(0);
            if node == 0 {
                return false.into_stack(s);
            }
            let mut t = talents_state_mut(s)?;
            t.cascade_history.push((cfg, node, entry));
            *t.staged_ranks.entry((cfg, node)).or_insert(0) += 1;
            if entry != 0 {
                t.staged_selections.insert((cfg, node), entry);
            }
            drop(t);
            true.into_stack(s)
        },
        "ClearCascadeRepurchaseHistory" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?;
            let mut t = talents_state_mut(s)?;
            if let Some(c) = cfg {
                t.cascade_history.retain(|&(cid, _, _)| cid != c);
            } else {
                t.cascade_history.clear();
            }
            Ok(0)
        },
        "CloseTraitSystemInteraction" => |_| Ok(0),
        "TalentTestUnlearnSpells" => |_| Ok(0),
        "IsReadyForCommit" => |s| {
            let ready = !sim(s)?.world.in_combat && !talents_state(s)?.edit_restricted;
            ready.into_stack(s)
        },
        "GenerateImportString" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let out = {
                let t = talents_state(s)?;
                t.configs
                    .get(&cfg)
                    .map(|c| format!("LYCHEE_LOADOUT_V2:{}:{}", c.spec, c.id))
                    .unwrap_or_default()
            };
            out.into_stack(s)
        },
        "GenerateInspectImportString" => |s| {
            let target = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
            let out = if target.is_empty() {
                String::new()
            } else {
                format!("LYCHEE_INSPECT_V2:{target}")
            };
            out.into_stack(s)
        },
        "HasValidInspectData" => |s| false.into_stack(s),
        "GetLoadoutSerializationVersion" => |s| 2_u32.into_stack(s),
        "GetConfigsByType" => |s| {
            let _kind = Option::<u32>::from_stack(s, 1)?;
            let ids: Vec<i32> = talents_state(s)?.configs.keys().copied().collect();
            let out = create_table(s);
            if let Val::Table(tbl) = out {
                for (i, id) in ids.into_iter().enumerate() {
                    table_set_num(s, tbl, (i + 1) as f64, Val::Num(f64::from(id)));
                }
            }
            out.into_stack(s)
        },
        "GetConfigIDBySystemID" => |s| {
            let _sys = Option::<u32>::from_stack(s, 1)?;
            let id = talents_state(s)?.active_config_id;
            id.into_stack(s)
        },
        "GetSystemIDByTreeID" => |s| {
            let id = u32::from_stack(s, 1)?;
            let DataLookup::Found { value, .. } = sim(s)?.data_provider.trait_tree_system(id)
            else {
                return Ok(0);
            };
            value.into_stack(s)
        },
        "GetConfigVariationID" => |s| {
            let _sys = Option::<u32>::from_stack(s, 1)?;
            0_u32.into_stack(s)
        },
        "GetConditionInfo" => |s| {
            let _cfg = Option::<i32>::from_stack(s, 1)?;
            let cond_id = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            if cond_id == 0 {
                return Ok(0);
            }
            lua_obj!(s, {
                "condID" => cond_id,
                "ranksGranted" => 0,
                "isAlwaysMet" => true,
                "isMet" => true,
                "isGate" => false,
                "isSufficient" => false,
                "type" => 0,
                "spentAmountRequired" => 0,
            })
            .into_stack(s)
        },
        "GetEntryInfo" => |s| {
            let _cfg = Option::<i32>::from_stack(s, 1)?;
            let entry_id = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            if entry_id == 0 {
                return Ok(0);
            }
            lua_obj!(s, {
                "definitionID" => entry_id,
                "type" => 0,
                "maxRanks" => 1,
                "isAvailable" => true,
            })
            .into_stack(s)
        },
        "GetNodeCost" => |s| {
            let _cfg = Option::<i32>::from_stack(s, 1)?;
            let node = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let rows = if node > 0 {
                serde_json::json!([{ "ID": 1, "amount": 1 }])
            } else {
                serde_json::json!([])
            };
            json_to_lua_value(s, rows).into_stack(s)
        },
        "GetTraitCurrencyInfo" => |s| {
            let cid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            (0_u32, 0_u32, cid, 0_u32).into_stack(s)
        },
        "GetTreeCurrencyInfo" => |s| {
            let cfg = Option::<i32>::from_stack(s, 1)?;
            let _tree = Option::<u32>::from_stack(s, 2)?;
            let exclude_staged = Option::<bool>::from_stack(s, 3)?.unwrap_or(false);
            let rows: Vec<serde_json::Value> = {
                let t = talents_state(s)?;
                let target_cfg = cfg.or(t.active_config_id).unwrap_or(0);
                if t.currency_balances.is_empty() {
                    let avail = t
                        .configs
                        .get(&target_cfg)
                        .or_else(|| t.active_config_id.and_then(|id| t.configs.get(&id)))
                        .map_or(0, |c| c.available_points);
                    let staged_delta: i32 = if exclude_staged {
                        0
                    } else {
                        t.staged_ranks
                            .iter()
                            .filter_map(|(&(c, _), &d)| (c == target_cfg).then_some(d))
                            .sum()
                    };
                    let adj_qty = ((avail as i32) - staged_delta).max(0) as u32;
                    let adj_spent = staged_delta.max(0) as u32;
                    vec![serde_json::json!({
                        "traitCurrencyID": 1,
                        "quantity": adj_qty,
                        "maxQuantity": avail,
                        "spent": adj_spent,
                    })]
                } else {
                    let staged_delta: i32 = if exclude_staged {
                        0
                    } else {
                        t.staged_ranks
                            .iter()
                            .filter_map(|(&(c, _), &d)| (c == target_cfg).then_some(d))
                            .sum()
                    };
                    t.currency_balances
                        .iter()
                        .map(|(&cid, &(qty, spent))| {
                            let max_q = qty + spent;
                            let adj_spent = ((spent as i32) + staged_delta).clamp(0, max_q as i32) as u32;
                            let adj_qty = max_q.saturating_sub(adj_spent);
                            serde_json::json!({
                                "traitCurrencyID": cid,
                                "quantity": adj_qty,
                                "maxQuantity": max_q,
                                "spent": adj_spent,
                            })
                        })
                        .collect()
                }
            };
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetTreeHash" => |s| {
            let tree = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let bytes: Vec<u32> = (0..16).map(|i| (tree.wrapping_add(i)) & 0xFF).collect();
            json_to_lua_value(s, serde_json::json!(bytes)).into_stack(s)
        },
        "GetTraitDescription" => |s| {
            let _entry = Option::<u32>::from_stack(s, 1)?;
            let _rank = Option::<u32>::from_stack(s, 2)?;
            "".into_stack(s)
        },
        "GetTraitSystemFlags" => |s| 0_u32.into_stack(s),
        "GetTraitSystemWidgetSetID" => |_| Ok(0),
        "GetIncreasedTraitData" => |s| create_table(s).into_stack(s),
    })?;

    if is_modern_non_beta {
        c_ns!(state, "C_Traits", {
            "GetGroupCurrencyInfo" => |s| create_table(s).into_stack(s),
            "GetGroupDisplayInfoByTreeID" => |s| create_table(s).into_stack(s),
            "GetMaxAvailableTraitCurrency" => |s| {
                let cid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let max = talents_state(s)?
                    .currency_balances
                    .get(&cid)
                    .map_or(0, |&(q, sp)| q + sp);
                max.into_stack(s)
            },
            "GetTraitCurrencyForAchievement" => |s| 0_u32.into_stack(s),
        })?;
    }

    Ok(())
}

fn current_rank(t: &super::Talents, cfg: i32, node: u32) -> u32 {
    let base = t.committed_ranks.get(&(cfg, node)).copied().unwrap_or(0) as i32;
    let delta = t.staged_ranks.get(&(cfg, node)).copied().unwrap_or(0);
    (base + delta).max(0) as u32
}

fn can_purchase_rank(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let node = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    if node == 0 || sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let t = talents_state(state)?;
    let max = t.node_max_ranks.get(&node).copied().unwrap_or(1);
    let can = !t.edit_restricted && current_rank(&t, cfg, node) < max;
    drop(t);
    can.into_stack(state)
}

fn can_refund_rank(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let node = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    if node == 0 || sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let t = talents_state(state)?;
    let can = !t.edit_restricted && current_rank(&t, cfg, node) > 0;
    drop(t);
    can.into_stack(state)
}

fn purchase_rank(state: &mut LuaState, all: bool) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let node = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    if node == 0 || sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let ok = {
        let mut t = talents_state_mut(state)?;
        if t.edit_restricted {
            false
        } else {
            let max = t.node_max_ranks.get(&node).copied().unwrap_or(1);
            let cur = current_rank(&t, cfg, node);
            if cur >= max {
                false
            } else {
                let add = if all { max - cur } else { 1 } as i32;
                let entry = t.staged_ranks.entry((cfg, node)).or_insert(0);
                *entry += add;
                if *entry == 0 {
                    t.staged_ranks.remove(&(cfg, node));
                }
                true
            }
        }
    };
    if ok {
        crate::lua_api::frame::event(state, "TRAIT_NODE_CHANGED", &[Val::Num(f64::from(node))])?;
    }
    ok.into_stack(state)
}

fn refund_rank(state: &mut LuaState, all: bool) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let node = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    if node == 0 || sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let ok = {
        let mut t = talents_state_mut(state)?;
        if t.edit_restricted {
            false
        } else {
            let cur = current_rank(&t, cfg, node);
            if cur == 0 {
                false
            } else {
                let sub = if all { cur } else { 1 } as i32;
                let entry = t.staged_ranks.entry((cfg, node)).or_insert(0);
                *entry -= sub;
                if *entry == 0 {
                    t.staged_ranks.remove(&(cfg, node));
                }
                true
            }
        }
    };
    if ok {
        crate::lua_api::frame::event(state, "TRAIT_NODE_CHANGED", &[Val::Num(f64::from(node))])?;
    }
    ok.into_stack(state)
}

fn set_selection(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let node = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let entry_id = Option::<u32>::from_stack(state, 3)?;
    if node == 0 || sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    {
        let mut t = talents_state_mut(state)?;
        if t.edit_restricted {
            drop(t);
            return false.into_stack(state);
        }
        match entry_id {
            Some(eid) if eid > 0 => {
                t.staged_selections.insert((cfg, node), eid);
            }
            _ => {
                t.staged_selections.remove(&(cfg, node));
            }
        }
    }
    crate::lua_api::frame::event(state, "TRAIT_NODE_CHANGED", &[Val::Num(f64::from(node))])?;
    true.into_stack(state)
}

fn commit_config(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    if sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let ok = {
        let mut t = talents_state_mut(state)?;
        if t.edit_restricted {
            false
        } else {
            let deltas: Vec<(u32, i32)> = t
                .staged_ranks
                .iter()
                .filter_map(|(&(c, n), &d)| (c == cfg).then_some((n, d)))
                .collect();
            for (n, d) in deltas {
                let cur = t.committed_ranks.get(&(cfg, n)).copied().unwrap_or(0) as i32;
                let next = (cur + d).max(0) as u32;
                if next == 0 {
                    t.committed_ranks.remove(&(cfg, n));
                } else {
                    t.committed_ranks.insert((cfg, n), next);
                }
                t.staged_ranks.remove(&(cfg, n));
            }
            let sels: Vec<(u32, u32)> = t
                .staged_selections
                .iter()
                .filter_map(|(&(c, n), &e)| (c == cfg).then_some((n, e)))
                .collect();
            for (n, e) in sels {
                t.committed_selections.insert((cfg, n), e);
                t.staged_selections.remove(&(cfg, n));
            }
            true
        }
    };
    if ok {
        crate::lua_api::frame::event(state, "TRAIT_CONFIG_UPDATED", &[Val::Num(f64::from(cfg))])?;
    }
    ok.into_stack(state)
}

fn rollback_config(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let mut t = talents_state_mut(state)?;
    t.staged_ranks.retain(|&(c, _), _| c != cfg);
    t.staged_selections.retain(|&(c, _), _| c != cfg);
    drop(t);
    true.into_stack(state)
}

fn reset_tree(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let tree_id = Option::<u32>::from_stack(state, 2)?;
    let currency_id = Option::<u32>::from_stack(state, 3)?;
    if sim(state)?.world.in_combat {
        return false.into_stack(state);
    }
    let mut t = talents_state_mut(state)?;
    if t.edit_restricted {
        drop(t);
        return false.into_stack(state);
    }
    if let Some(cid) = currency_id
        && !t.currency_balances.is_empty()
        && !t.currency_balances.contains_key(&cid)
    {
        drop(t);
        return false.into_stack(state);
    }
    let tree_nodes: Option<std::collections::BTreeSet<u32>> = tree_id.and_then(|tid| {
        t.tree_info
            .get(&(cfg, tid))
            .and_then(|v| v.get("nodes"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_u64().map(|n| n as u32))
                    .collect()
            })
    });
    let in_scope = |node: u32| tree_nodes.as_ref().is_none_or(|set| set.contains(&node));
    t.staged_ranks.retain(|&(c, n), _| c != cfg || !in_scope(n));
    let nodes: Vec<(u32, u32)> = t
        .committed_ranks
        .iter()
        .filter_map(|(&(c, n), &r)| (c == cfg && r > 0 && in_scope(n)).then_some((n, r)))
        .collect();
    for (n, r) in nodes {
        t.staged_ranks.insert((cfg, n), -(r as i32));
    }
    t.staged_selections
        .retain(|&(c, n), _| c != cfg || !in_scope(n));
    drop(t);
    crate::lua_api::frame::event(state, "TRAIT_TREE_CHANGED", &[Val::Num(f64::from(cfg))])?;
    true.into_stack(state)
}

fn get_staged_changes(state: &mut LuaState) -> LuaResult<u32> {
    let cfg = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let (purchases, refunds, swaps): (Vec<u32>, Vec<u32>, Vec<u32>) = {
        let t = talents_state(state)?;
        let p = t
            .staged_ranks
            .iter()
            .filter_map(|(&(c, n), &d)| (c == cfg && d > 0).then_some(n))
            .collect();
        let r = t
            .staged_ranks
            .iter()
            .filter_map(|(&(c, n), &d)| (c == cfg && d < 0).then_some(n))
            .collect();
        let sw = t
            .staged_selections
            .iter()
            .filter_map(|(&(c, n), _)| (c == cfg).then_some(n))
            .collect();
        (p, r, sw)
    };
    let tp = json_to_lua_value(state, serde_json::json!(purchases));
    let tr = json_to_lua_value(state, serde_json::json!(refunds));
    let ts = json_to_lua_value(state, serde_json::json!(swaps));
    (tp, tr, ts).into_stack(state)
}
