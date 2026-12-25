//! Typed offline contract engine for documented Blizzard `C_*` APIs across all 12 channels.
//!
//! Only registers functions that are NOT already implemented natively in `c_api/*.rs`.
//! Provides:
//! - Exact 12-channel bitmask gating (preserving verified product-family boundaries).
//! - Combat lockdown enforcement for `HasRestrictions = true` APIs.
//! - Untainted secret argument unwrapping (`SecretArguments = AllowedWhenUntainted`).
//! - Stateful `GameplayState::offline_domain` persistence for setters/toggles/collections
//!   and readback for getters/predicates (also seedable via `AdminAction` and preserved across reload).
//! - Exact Blizzard-documented return shapes (`STRUCT_SPECS`) and nilability.

#[rustfmt::skip]
mod specs;

use crate::bridge::stack_val;
use crate::lua_api::encoding::{json_to_lua_value, lua_value_to_json};
use crate::lua_api::methods::{
    create_string, create_table, table_get_static, table_set, table_set_static,
};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::table_security::unwrap_secret;
use lychee_lua_vm::vm::closure::{Closure, RustClosure};
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::table::Table;
use lychee_lua_vm::{LuaResult, Val};
use serde_json::Value;
use specs::{CONTRACT_SPECS, ContractSpec, NAMESPACE_SPANS, STRUCT_SPECS};

pub(crate) fn channel_bit(ch: ChannelId) -> u16 {
    match ch {
        ChannelId::Retail => 1 << 0,
        ChannelId::Ptr => 1 << 1,
        ChannelId::Ptr2 => 1 << 2,
        ChannelId::Beta => 1 << 3,
        ChannelId::Classic => 1 << 4,
        ChannelId::ClassicPtr => 1 << 5,
        ChannelId::ClassicEra => 1 << 6,
        ChannelId::ClassicEraPtr => 1 << 7,
        ChannelId::Anniversary => 1 << 8,
        ChannelId::Titan => 1 << 9,
        ChannelId::Forever => 1 << 10,
        ChannelId::ForeverPtr => 1 << 11,
    }
}

/// Ensures every `C_*` namespace documented for `ch` has a deferred shell table (or
/// materializes missing contract methods if the namespace table was already materialized).
pub(super) fn register_shells(state: &mut LuaState, ch: ChannelId) -> LuaResult<()> {
    let bit = channel_bit(ch);
    let global = Val::Table(state.global);
    for span in NAMESPACE_SPANS {
        if span.union_mask & bit == 0 {
            continue;
        }
        match table_get_static(state, global, span.ns) {
            Val::Nil => {
                let mut shell = Table::new();
                shell.defer_fields(span.ns, super::materialize);
                let shell = state.gc.alloc_table(shell);
                table_set_static(state, global, span.ns, Val::Table(shell));
            }
            Val::Table(table) => {
                let is_deferred = state
                    .gc
                    .tables
                    .get(table)
                    .is_some_and(|t| t.deferred_fields_name().is_some());
                if !is_deferred {
                    materialize_missing(state, table, span.ns)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Materializes all offline contract methods for `ns` on the current channel that are
/// NOT already present in `table` (never overwrites native Rust implementations).
pub(super) fn materialize_missing(
    state: &mut LuaState,
    table: GcRef<Table>,
    ns: &'static str,
) -> LuaResult<()> {
    let bit = channel_bit(sim(state)?.profile.channel);
    let Ok(span_idx) = NAMESPACE_SPANS.binary_search_by_key(&ns, |s| s.ns) else {
        return Ok(());
    };
    let span = &NAMESPACE_SPANS[span_idx];
    if span.union_mask & bit == 0 {
        return Ok(());
    }
    let table_val = Val::Table(table);
    for (offset, spec) in CONTRACT_SPECS[span.start..(span.start + span.len)]
        .iter()
        .enumerate()
    {
        let idx = span.start + offset;
        if spec.channel_mask & bit == 0 {
            continue;
        }
        if !table_get_static(state, table_val, spec.name).is_nil() {
            if let Ok(mut host) = sim_mut(state) {
                host.offline_contract_overlaps.insert((ns, spec.name));
            }
            continue;
        }
        let mut closure = RustClosure::new(dispatch, spec.name);
        closure.upvalues.push(Val::Num(idx as f64));
        let cl_ref = state.gc.alloc_closure(Closure::Rust(closure));
        table_set_static(state, table_val, spec.name, Val::Function(cl_ref));
        crate::lua_api::stub_api::bind(state, table_val, ns, spec.name)?;
    }
    Ok(())
}

/// Returns true if `(ns, method)` is backed by an active offline contract on `ch`.
pub fn has_contract(ch: ChannelId, ns: &str, method: &str) -> bool {
    let bit = channel_bit(ch);
    let Ok(span_idx) = NAMESPACE_SPANS.binary_search_by_key(&ns, |s| s.ns) else {
        return false;
    };
    let span = &NAMESPACE_SPANS[span_idx];
    if span.union_mask & bit == 0 {
        return false;
    }
    CONTRACT_SPECS[span.start..(span.start + span.len)]
        .iter()
        .any(|s| s.name == method && (s.channel_mask & bit) != 0)
}

/// Returns how many offline contract methods are available for `(ns, ch)`.
#[allow(dead_code)]
pub(crate) fn contract_count_for_channel(ch: ChannelId) -> usize {
    let bit = channel_bit(ch);
    CONTRACT_SPECS
        .iter()
        .filter(|s| s.channel_mask & bit != 0)
        .count()
}

/// Lists all `(ns, name)` contract entries active on `ch` for coverage reporting.
#[allow(dead_code)]
pub(crate) fn active_contracts_for_channel(ch: ChannelId) -> Vec<(&'static str, &'static str)> {
    let bit = channel_bit(ch);
    CONTRACT_SPECS
        .iter()
        .filter(|s| s.channel_mask & bit != 0)
        .map(|s| (s.ns, s.name))
        .collect()
}

fn dispatch(state: &mut LuaState) -> LuaResult<u32> {
    let spec_idx = {
        let func_slot = state.call_stack[state.ci].func;
        match state.stack.get(func_slot).copied() {
            Some(Val::Function(cl_ref)) => state
                .gc
                .closures
                .get(cl_ref)
                .and_then(Closure::as_rust)
                .and_then(|rc| rc.upvalues.first().copied().and_then(Val::as_number))
                .map(|n| n as usize),
            _ => None,
        }
    };
    let Some(idx) = spec_idx else {
        return Ok(0);
    };
    let spec = &CONTRACT_SPECS[idx];
    let nargs = state.top.saturating_sub(state.base);

    // Unwrap secret arguments when AllowedWhenUntainted is set.
    let unwrap_secrets = (spec.flags & 2) != 0;
    let mut args = Vec::with_capacity(nargs.min(16));
    for i in 1..=nargs.min(16) {
        let raw = stack_val(state, i as i32);
        let val = if unwrap_secrets {
            unwrap_secret(state, raw)?
        } else {
            raw
        };
        args.push(val);
    }

    // Enforce combat lockdown on HasRestrictions = true mutators.
    let is_restricted = (spec.flags & 1) != 0;
    if is_restricted && sim(state)?.world.in_combat {
        return push_restricted_denial(state, spec);
    }

    // Convert arguments to JSON for offline_domain storage/lookup.
    let arg_jsons: Vec<Option<Value>> = args.iter().map(|&v| lua_value_to_json(state, v)).collect();

    match spec.op {
        1 => handle_setter(state, spec, &arg_jsons),
        2 => handle_toggle(state, spec, &arg_jsons),
        3 => handle_add(state, spec, &arg_jsons),
        4 => handle_remove(state, spec, &arg_jsons),
        5 => handle_clear(state, spec, &arg_jsons),
        _ => handle_query(state, spec, &arg_jsons),
    }
}

fn push_restricted_denial(state: &mut LuaState, spec: &ContractSpec) -> LuaResult<u32> {
    if spec.returns.is_empty() {
        return Ok(0);
    }
    if spec.returns.len() == 1 && (spec.returns[0] & 1023) == 1 {
        state.push(Val::Bool(false));
        return Ok(1);
    }
    state.push(Val::Nil);
    Ok(1)
}

fn key_suffix(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn handle_setter(
    state: &mut LuaState,
    spec: &ContractSpec,
    args: &[Option<Value>],
) -> LuaResult<u32> {
    // Validate required arguments count and presence for mutators.
    if !spec.req_args.is_empty()
        && (args.len() < spec.req_args.len()
            || args.iter().take(spec.req_args.len()).any(Option::is_none))
    {
        return push_default_returns(state, spec);
    }
    let (key, val) = if args.is_empty() {
        let flag = !spec.name.starts_with("Disable");
        (spec.state_key.to_owned(), Value::Bool(flag))
    } else if args.len() == 1 {
        (
            spec.state_key.to_owned(),
            args[0].clone().unwrap_or(Value::Null),
        )
    } else if args.len() >= 3 {
        let items: Vec<Value> = args
            .iter()
            .map(|a| a.clone().unwrap_or(Value::Null))
            .collect();
        (
            spec.state_key.to_owned(),
            serde_json::json!({ "__tuple": items }),
        )
    } else if let Some(sfx) = args[0].as_ref().and_then(key_suffix) {
        (
            format!("{}:{sfx}", spec.state_key),
            args[1].clone().unwrap_or(Value::Null),
        )
    } else {
        (
            spec.state_key.to_owned(),
            args[0].clone().unwrap_or(Value::Null),
        )
    };
    {
        let mut h = sim_mut(state)?;
        if val.is_null() {
            h.gameplay.offline_domain.remove(&(spec.ns.to_owned(), key));
        } else {
            h.gameplay
                .offline_domain
                .insert((spec.ns.to_owned(), key), val);
        }
    }
    if spec.returns.len() == 1 && (spec.returns[0] & 1023) == 1 {
        state.push(Val::Bool(true));
        return Ok(1);
    }
    push_default_returns(state, spec)
}

fn handle_toggle(
    state: &mut LuaState,
    spec: &ContractSpec,
    args: &[Option<Value>],
) -> LuaResult<u32> {
    let key = args
        .first()
        .and_then(|a| a.as_ref().and_then(key_suffix))
        .map_or_else(
            || spec.state_key.to_owned(),
            |sfx| format!("{}:{sfx}", spec.state_key),
        );
    let next = {
        let mut h = sim_mut(state)?;
        let cur = h
            .gameplay
            .offline_domain
            .get(&(spec.ns.to_owned(), key.clone()))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let next = !cur;
        h.gameplay
            .offline_domain
            .insert((spec.ns.to_owned(), key), Value::Bool(next));
        next
    };
    if spec.returns.len() == 1 && (spec.returns[0] & 1023) == 1 {
        state.push(Val::Bool(next));
        return Ok(1);
    }
    push_default_returns(state, spec)
}

fn handle_add(state: &mut LuaState, spec: &ContractSpec, args: &[Option<Value>]) -> LuaResult<u32> {
    let Some(item) = args.first().and_then(|a| a.clone()) else {
        return push_default_returns(state, spec);
    };
    {
        let mut h = sim_mut(state)?;
        let entry = h
            .gameplay
            .offline_domain
            .entry((spec.ns.to_owned(), spec.state_key.to_owned()))
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(arr) = entry
            && !arr.contains(&item)
        {
            arr.push(item);
        }
    }
    if spec.returns.len() == 1 && (spec.returns[0] & 1023) == 1 {
        state.push(Val::Bool(true));
        return Ok(1);
    }
    push_default_returns(state, spec)
}

fn handle_remove(
    state: &mut LuaState,
    spec: &ContractSpec,
    args: &[Option<Value>],
) -> LuaResult<u32> {
    let removed = if let Some(item) = args.first().and_then(|a| a.clone()) {
        let mut h = sim_mut(state)?;
        let mut did = false;
        if let Some(Value::Array(arr)) = h
            .gameplay
            .offline_domain
            .get_mut(&(spec.ns.to_owned(), spec.state_key.to_owned()))
        {
            let before = arr.len();
            arr.retain(|v| v != &item);
            did = arr.len() != before;
        }
        if let Some(sfx) = key_suffix(&item) {
            let k = (spec.ns.to_owned(), format!("{}:{sfx}", spec.state_key));
            if h.gameplay.offline_domain.remove(&k).is_some() {
                did = true;
            }
        }
        did
    } else {
        false
    };
    if spec.returns.len() == 1 && (spec.returns[0] & 1023) == 1 {
        state.push(Val::Bool(removed));
        return Ok(1);
    }
    push_default_returns(state, spec)
}

fn handle_clear(
    state: &mut LuaState,
    spec: &ContractSpec,
    args: &[Option<Value>],
) -> LuaResult<u32> {
    let mut h = sim_mut(state)?;
    if let Some(sfx) = args.first().and_then(|a| a.as_ref().and_then(key_suffix)) {
        h.gameplay
            .offline_domain
            .remove(&(spec.ns.to_owned(), format!("{}:{sfx}", spec.state_key)));
    } else {
        let prefix = format!("{}:", spec.state_key);
        h.gameplay
            .offline_domain
            .retain(|(ns, k), _| ns != spec.ns || (k != spec.state_key && !k.starts_with(&prefix)));
    }
    drop(h);
    push_default_returns(state, spec)
}

fn handle_query(
    state: &mut LuaState,
    spec: &ContractSpec,
    args: &[Option<Value>],
) -> LuaResult<u32> {
    let found = {
        let h = sim(state)?;
        let exact_indexed = args
            .first()
            .and_then(|a| a.as_ref().and_then(key_suffix))
            .and_then(|sfx| {
                h.gameplay
                    .offline_domain
                    .get(&(spec.ns.to_owned(), format!("{}:{sfx}", spec.state_key)))
                    .cloned()
            });
        exact_indexed.or_else(|| {
            h.gameplay
                .offline_domain
                .get(&(spec.ns.to_owned(), spec.state_key.to_owned()))
                .cloned()
        })
    };
    if let Some(val) = found {
        // Multi-return tuple stored by a multi-argument setter (e.g. SetCamera/GetCamera).
        if let Value::Object(ref map) = val
            && let Some(Value::Array(items)) = map.get("__tuple")
        {
            let target_len = spec.returns.len().max(items.len());
            for i in 0..target_len {
                if let Some(item) = items.get(i) {
                    let lua_v = json_to_lua_value(state, item.clone());
                    state.push(lua_v);
                } else if let Some(&code) = spec.returns.get(i) {
                    push_one_default(state, code);
                } else {
                    state.push(Val::Nil);
                }
            }
            return Ok(target_len as u32);
        }
        // Predicate membership check against stored array (e.g., AddTrackedX(id) -> IsTrackedX(id)).
        if spec.returns.len() == 1
            && (spec.returns[0] & 1023) == 1
            && let Value::Array(ref arr) = val
        {
            let matched = if let Some(Some(needle)) = args.first() {
                arr.contains(needle)
            } else {
                !arr.is_empty()
            };
            state.push(Val::Bool(matched));
            return Ok(1);
        }
        // Count query against stored array (e.g., GetNumX() when X is stored as an array).
        if spec.returns.len() == 1
            && (spec.returns[0] & 1023) == 2
            && let Value::Array(ref arr) = val
        {
            state.push(Val::Num(arr.len() as f64));
            return Ok(1);
        }
        let lua_v = json_to_lua_value(state, val);
        state.push(lua_v);
        for &code in spec.returns.iter().skip(1) {
            push_one_default(state, code);
        }
        return Ok(spec.returns.len().max(1) as u32);
    }
    push_default_returns(state, spec)
}

fn push_one_default(state: &mut LuaState, code: u16) {
    if code >= 1024 {
        state.push(Val::Nil);
        return;
    }
    let v = match code {
        1 => Val::Bool(false),
        2 => Val::Num(0.0),
        3 => create_string(state, ""),
        4 => create_table(state),
        _ => Val::Nil,
    };
    state.push(v);
}

fn push_default_returns(state: &mut LuaState, spec: &ContractSpec) -> LuaResult<u32> {
    if spec.returns.is_empty() {
        return Ok(0);
    }
    for &code in spec.returns {
        if code >= 1024 {
            state.push(Val::Nil);
            continue;
        }
        let v = match code {
            1 => Val::Bool(false),
            2 => Val::Num(0.0),
            3 => create_string(state, ""),
            4 => create_table(state),
            c if c >= 128 => build_struct(state, (c - 128) as usize),
            _ => Val::Nil,
        };
        state.push(v);
    }
    Ok(spec.returns.len() as u32)
}

fn build_struct(state: &mut LuaState, sid: usize) -> Val {
    let tbl = create_table(state);
    if let Some(fields) = STRUCT_SPECS.get(sid) {
        for f in *fields {
            let fv = match f.kind {
                1 => Val::Bool(false),
                2 => Val::Num(0.0),
                3 => create_string(state, ""),
                4 => create_table(state),
                _ => Val::Nil,
            };
            table_set(state, tbl, f.name, fv);
        }
    }
    tbl
}
