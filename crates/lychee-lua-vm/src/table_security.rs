//! Opt-in table-access policy and opaque secret keys for WoW consumers.
//!
//! This is not a general secret-value VM: wrappers cannot participate in Lua
//! arithmetic. Secret booleans support guarded control-flow and comparisons;
//! secret numbers support guarded ordering. Other wrapped payloads remain opaque.
//! The private payload is GC-traced and never stored in fenv.
//! Access-boundary callers must invoke `check_table_access` before reading or
//! mutating a table. Low-level arena/table operations remain trusted host APIs.

use crate::api::{LuaApiMut, stack_taint_origin, state_is_secure};
use crate::vm::gc::arena::GcRef;
use crate::vm::proto::Proto;
use crate::vm::state::LuaState;
use crate::vm::table::Table;
use crate::vm::value::Userdata;
use crate::{Lua, LuaResult, Val, runtime_error};

#[cfg(test)]
#[path = "table_security_tests.rs"]
mod tests;

const DISALLOW_TAINTED_ACCESS: u8 = 1;
const DISALLOW_SECRET_KEYS: u8 = 2;
const SECRET_WRAP_CONTENTS: u8 = 4;

/// Only a secret's payload tag, never its bytes, identity, or contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretPayloadKind {
    Nil,
    Boolean,
    Number,
    String,
    Table,
    Function,
    Userdata,
    Thread,
    LightUserdata,
}

/// Inspect an authentic live wrapper's payload kind, independent of caller
/// taint or revocation. Ordinary values/collected wrappers return None.
pub fn secret_payload_kind(state: &LuaState, value: Val) -> Option<SecretPayloadKind> {
    let Val::Userdata(reference) = value else {
        return None;
    };
    let payload = state.gc.userdata.get(reference)?.secret_value()?;
    Some(match payload {
        Val::Nil => SecretPayloadKind::Nil,
        Val::Bool(_) => SecretPayloadKind::Boolean,
        Val::Num(_) => SecretPayloadKind::Number,
        Val::Str(_) => SecretPayloadKind::String,
        Val::Table(_) => SecretPayloadKind::Table,
        Val::Function(_) => SecretPayloadKind::Function,
        Val::Userdata(_) => SecretPayloadKind::Userdata,
        Val::Thread(_) => SecretPayloadKind::Thread,
        Val::LightUserdata(_) => SecretPayloadKind::LightUserdata,
    })
}

/// Metadata-only test for a wrapped table or a table with SecretWrapContents.
/// A plain table merely containing wrappers is not a secret table.
pub fn is_secret_table(state: &LuaState, value: Val) -> bool {
    secret_payload_kind(state, value) == Some(SecretPayloadKind::Table)
        || matches!(value, Val::Table(table) if table_wraps_contents(state, table))
}

#[inline]
pub(crate) fn table_wraps_contents(state: &LuaState, table: GcRef<Table>) -> bool {
    if !state.has_secret_contents_policy {
        return false;
    }
    state
        .gc
        .tables
        .get(table)
        .is_some_and(|table| table.security_flags & SECRET_WRAP_CONTENTS != 0)
}

/// Apply the flagged table's shallow storage/result policy. Missing nil remains
/// public; existing wrappers are preserved. Below Lua-value wrap permission.
#[inline]
pub(crate) fn wrap_table_value(state: &mut LuaState, table: GcRef<Table>, value: Val) -> Val {
    wrap_contents_result(state, value, table_wraps_contents(state, table))
}

#[inline]
pub(crate) fn wrap_contents_result(state: &mut LuaState, value: Val, contents_secret: bool) -> Val {
    if contents_secret && !value.is_nil() && !is_secret_value(state, value) {
        Val::Userdata(state.gc.alloc_userdata(Userdata::secret(value)))
    } else {
        value
    }
}

fn enable_secret_contents(state: &mut LuaState, table: GcRef<Table>) -> LuaResult<()> {
    let target = state
        .gc
        .tables
        .get(table)
        .ok_or_else(|| runtime_error("table has been collected"))?;
    if state.gc.tables.is_frozen(table) || target.is_read_only() {
        return Err(runtime_error(
            "cannot secure contents of an immutable table",
        ));
    }
    if table_wraps_contents(state, table) {
        return Ok(());
    }
    let entries = collect_table_entries(target);
    state.has_secret_contents_policy = true;
    // No GC safe point occurs between wrapper allocation and table rooting.
    state
        .gc
        .tables
        .get_mut(table)
        .ok_or_else(|| runtime_error("table has been collected"))?
        .security_flags |= SECRET_WRAP_CONTENTS;
    wrap_existing_table_entries(state, table, entries)
}

fn collect_table_entries(table: &Table) -> Vec<(Val, Val)> {
    table
        .array_slice()
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, value)| !value.is_nil())
        .map(|(index, value)| (Val::Num((index + 1) as f64), value))
        .chain(table.hash_entries())
        .collect()
}

fn wrap_existing_table_entries(
    state: &mut LuaState,
    table: GcRef<Table>,
    entries: Vec<(Val, Val)>,
) -> LuaResult<()> {
    for (key, value) in entries {
        let value = wrap_table_value(state, table, value);
        state
            .gc
            .tables
            .get_mut(table)
            .ok_or_else(|| runtime_error("table has been collected"))?
            .raw_set(key, value, &state.gc.string_arena)?;
    }
    state.gc.barrier_back(table);
    Ok(())
}

/// Register the optional globals. Ordinary Lua states retain their default API.
pub fn register_table_security(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("settablesecurity", lua_set_table_security)?;
    lua.register_function("secretwrap", lua_secret_wrap)?;
    lua.register_function("secretunwrap", lua_secret_unwrap)?;
    lua.register_function("issecretvalue", lua_is_secret_value)?;
    Ok(())
}

/// Table operation a guard reports. The client's tainted-table guard sites pass
/// `index`, `get length of`, `iterate` and `perform indexed assignment on`
/// (S9 §10.1); which simulator site maps to which word is best-guess beyond
/// reads, writes, length and iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAccess {
    Index,
    IndexedAssignment,
    GetLength,
    Iterate,
}

impl TableAccess {
    const fn word(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::IndexedAssignment => "perform indexed assignment on",
            Self::GetLength => "get length of",
            Self::Iterate => "iterate",
        }
    }
}

/// Reject forbidden caller/key access. `None` covers keyless operations.
pub fn check_table_access(
    state: &LuaState,
    table: GcRef<Table>,
    key: Option<Val>,
    access: TableAccess,
) -> LuaResult<()> {
    let flags = state
        .gc
        .tables
        .get(table)
        .ok_or_else(|| runtime_error("table has been collected"))?
        .security_flags;
    if flags & DISALLOW_TAINTED_ACCESS != 0 && !state_is_secure(state) {
        let origin = stack_taint_origin(state).unwrap_or_default();
        return Err(runtime_error(format!(
            "attempted to {} a table that cannot be accessed while tainted (execution tainted by '{origin}')",
            access.word()
        )));
    }
    if flags & DISALLOW_SECRET_KEYS != 0 && key.is_some_and(|key| is_secret_value(state, key)) {
        return Err(runtime_error(format!(
            "attempted to {} a table that cannot be indexed with secret keys",
            access.word()
        )));
    }
    Ok(())
}

/// Add a restriction; options accumulate.
///
/// Option 2 shallowly wraps stored
/// values and future checked writes/results. Keys and absent nil remain public.
/// INFERRED: eager wrapper storage makes raw/retained-iterator reads secret too.
pub fn set_table_security(state: &mut LuaState, table: GcRef<Table>, option: u32) -> LuaResult<()> {
    let flag = match option {
        0 => DISALLOW_TAINTED_ACCESS,
        1 => DISALLOW_SECRET_KEYS,
        2 => return enable_secret_contents(state, table),
        _ => return Err(runtime_error("invalid TableSecurityOption")),
    };
    let target = state
        .gc
        .tables
        .get_mut(table)
        .ok_or_else(|| runtime_error("table has been collected"))?;
    target.security_flags |= flag;
    Ok(())
}

/// Inspect only VM-owned wrappers, not arbitrary host userdata.
pub fn is_secret_value(state: &LuaState, value: Val) -> bool {
    secret_caps(state, value).is_some()
}

/// Returns the capability bitmask (`Enum.SecretCapability`) of a live secret wrapper,
/// or `None` if `value` is not a VM-owned secret value.
pub fn secret_caps(state: &LuaState, value: Val) -> Option<u64> {
    let Val::Userdata(reference) = value else {
        return None;
    };
    state.gc.userdata.get(reference)?.secret_caps()
}

/// Filter `caps` to the type-valid `Enum.SecretCapability` subset for `value`.
/// Scalar=2, Index=4, Format=8, Toggle=16, Color=32, Asset=64.
pub fn type_valid_secret_caps(value: Val, caps: u64) -> u64 {
    const NUMBER_CAPS: u64 = 2 | 4 | 8 | 32 | 64;
    const STRING_CAPS: u64 = 8 | 64;
    const BOOL_CAPS: u64 = 16;
    match value {
        Val::Num(_) => caps & NUMBER_CAPS,
        Val::Str(_) => caps & STRING_CAPS,
        Val::Bool(_) => caps & BOOL_CAPS,
        _ => 0,
    }
}

/// Wrap without changing an already wrapped value. Returned values must be
/// rooted by the caller before any subsequent GC safe point.
pub fn wrap_secret(state: &mut LuaState, value: Val) -> LuaResult<Val> {
    if is_secret_value(state, value) {
        return Ok(value);
    }
    Ok(Val::Userdata(
        state.gc.alloc_userdata(Userdata::secret(value)),
    ))
}

/// Wrap `value` as a secret carrying the type-valid subset of `caps`.
/// Values that are already secret are returned unchanged (preserving existing caps).
pub fn wrap_secret_with_caps(state: &mut LuaState, value: Val, caps: u64) -> LuaResult<Val> {
    if is_secret_value(state, value) {
        return Ok(value);
    }
    let filtered = type_valid_secret_caps(value, caps);
    Ok(Val::Userdata(state.gc.alloc_userdata(
        Userdata::secret_with_caps(value, filtered),
    )))
}

/// Perform a raw table lookup with a taint barrier (`secureget`).
///
/// Enforces table access security and `SecretWrapContents`, while ensuring slot
/// taint from the looked-up field never propagates to the caller's execution frame.
pub fn secure_raw_get(state: &mut LuaState, table: GcRef<Table>, key: Val) -> LuaResult<Val> {
    let caller_ci = state.ci.saturating_sub(1);
    let saved_caller_taint = state
        .call_stack
        .get(caller_ci)
        .and_then(|ci| ci.taint.clone());
    check_table_access(state, table, Some(key), TableAccess::Index)?;
    state.prepare_table_fields(table)?;
    let raw = state
        .gc
        .tables
        .get(table)
        .map_or(Val::Nil, |t| t.get(key, &state.gc.string_arena));
    let wrapped = wrap_table_value(state, table, raw);
    if let Some(ci) = state.call_stack.get_mut(caller_ci) {
        ci.taint = saved_caller_taint;
    }
    Ok(wrapped)
}

/// Create a secret result from a boolean computed by trusted Rust host code.
/// Unlike `wrap_secret`, this does not accept a Lua value or change caller taint.
/// The caller must root the result (for example, push it) before another GC safe point.
pub fn wrap_host_secret_bool(state: &mut LuaState, value: bool) -> Val {
    Val::Userdata(state.gc.alloc_userdata(Userdata::secret(Val::Bool(value))))
}

/// Create a secret result from a number computed by trusted Rust host code.
/// Unlike `wrap_secret`, this does not accept a Lua value or change caller taint.
/// The caller must root the result before another GC safe point.
pub fn wrap_host_secret_number(state: &mut LuaState, value: f64) -> Val {
    Val::Userdata(state.gc.alloc_userdata(Userdata::secret(Val::Num(value))))
}

/// Inspect an authentic live secret number using trusted Rust host code.
///
/// Permitted even for tainted or access-revoked callers; no Lua callback is invoked.
/// Input, caller taint, revocation, and guarded `unwrap_secret` remain unchanged.
/// Ordinary values, nonnumeric wrappers, and stale userdata are rejected before
/// invoking the closure. Closure errors propagate unchanged.
///
/// The result is host-side: this API does not push a public Lua value or mint a
/// wrapper. Trusted callers must not publish or log plaintext, including through
/// closure errors. Generic `T` does not prevent a caller from choosing `Val`;
/// maintaining the host-only boundary is the embedder's responsibility.
pub fn inspect_host_secret_number<T>(
    state: &LuaState,
    value: Val,
    inspect: impl FnOnce(f64) -> LuaResult<T>,
) -> LuaResult<T> {
    let Val::Userdata(reference) = value else {
        return Err(runtime_error("secret number expected"));
    };
    let Some(Val::Num(number)) = state
        .gc
        .userdata
        .get(reference)
        .and_then(Userdata::secret_value)
    else {
        return Err(runtime_error("secret number expected"));
    };
    inspect(number)
}

/// Copy a string computed by trusted Rust host code into a VM-owned secret result.
/// Unlike `wrap_secret`, this does not accept a Lua value or change caller taint.
/// The caller must root the result before another GC safe point.
pub fn wrap_host_secret_string(state: &mut LuaState, value: &str) -> Val {
    let payload = Val::Str(state.gc.intern_string(value.as_bytes()));
    Val::Userdata(state.gc.alloc_userdata(Userdata::secret(payload)))
}

/// Transform an authentic secret string using trusted host code.
///
/// Allowed even for a tainted or access-revoked caller. Never passes plaintext to a Lua callback.
/// INFERRED: the output is always secret; other payload kinds are rejected.
/// Accepts arbitrary bytes (including NUL and non-UTF-8). Closure errors leave
/// the input unchanged. Root the returned value before another GC safe point.
/// The closure must not publish plaintext or include it in error messages.
pub fn transform_host_secret_string(
    state: &mut LuaState,
    value: Val,
    transform: impl FnOnce(&[u8]) -> LuaResult<Vec<u8>>,
) -> LuaResult<Val> {
    let Val::Userdata(reference) = value else {
        return Err(runtime_error("secret string expected"));
    };
    let Some(Val::Str(string)) = state
        .gc
        .userdata
        .get(reference)
        .and_then(Userdata::secret_value)
    else {
        return Err(runtime_error("secret string expected"));
    };
    let bytes = state
        .gc
        .string_arena
        .get(string)
        .ok_or_else(|| runtime_error("secret string has been collected"))?
        .data();
    let output = transform(bytes)?;
    let payload = Val::Str(state.gc.intern_string(&output));
    Ok(Val::Userdata(
        state.gc.alloc_userdata(Userdata::secret(payload)),
    ))
}

/// Operation words for the client's secret-value formatter (S9 §11).
/// `perform boolean test on`, `negate`, `index` and `perform indexed assignment on`
/// are observed at native call sites; the opcode each one maps to is best-guess.
pub(crate) const BOOLEAN_TEST: &str = "perform boolean test on";
pub(crate) const NEGATE: &str = "negate";
pub(crate) const INDEX: &str = "index";
pub(crate) const INDEXED_ASSIGNMENT: &str = "perform indexed assignment on";
/// Best-guess: no native comparison call site was observed.
pub(crate) const COMPARE: &str = "compare";

/// Where the VM read an operand: the position prefix and, for a register, the
/// variable name of the native named form.
#[derive(Clone, Copy)]
pub(crate) struct OperandSite<'a> {
    pub(crate) proto: &'a Proto,
    pub(crate) pc: usize,
    pub(crate) reg: Option<usize>,
}

fn secret_payload(state: &LuaState, value: Val) -> Option<Val> {
    let Val::Userdata(reference) = value else {
        return None;
    };
    state.gc.userdata.get(reference)?.secret_value()
}

/// Raise the native secret-value violation for `value` (S9 §12). The named
/// form needs a resolved variable name; the taint clause needs a taint origin.
pub(crate) fn secret_violation(
    state: &LuaState,
    op: &str,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> crate::LuaError {
    let type_name = secret_payload(state, value).map_or("userdata", Val::type_name);
    let name = site.and_then(|site| {
        crate::vm::debug_info::getobjname(
            site.proto,
            site.pc.saturating_sub(1),
            u32::try_from(site.reg?).ok()?,
            &state.gc.string_arena,
        )
    });
    let message = match (name, stack_taint_origin(state)) {
        (Some((kind, name)), Some(origin)) => format!(
            "attempt to {op} {kind} '{name}' (a secret {type_name} value, while execution tainted by '{origin}')"
        ),
        (Some((kind, name)), None) => {
            format!("attempt to {op} {kind} '{name}' (a secret {type_name} value)")
        }
        (None, Some(origin)) => {
            format!("attempt to {op} a secret {type_name} value (execution tainted by '{origin}')")
        }
        (None, None) => format!("attempt to {op} a secret {type_name} value"),
    };
    match site {
        Some(site) => crate::vm::execute::runtime_error(site.proto, site.pc, &message),
        None => runtime_error(message),
    }
}

/// Unwrap a secret operand of a Lua operation, raising the native violation
/// when the caller cannot access secrets. Ordinary values pass through.
fn unwrap_secret_operand(
    state: &LuaState,
    value: Val,
    op: &str,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Val> {
    let Some(payload) = secret_payload(state, value) else {
        return Ok(value);
    };
    if !can_access_secrets(state) {
        return Err(secret_violation(state, op, value, site));
    }
    Ok(payload)
}

/// Return a secret boolean's payload through the secure-caller guard.
/// Non-boolean secret wrappers and ordinary Lua values keep their original behavior.
fn checked_secret_bool(
    state: &LuaState,
    value: Val,
    op: &str,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Option<bool>> {
    let Some(Val::Bool(_)) = secret_payload(state, value) else {
        return Ok(None);
    };
    let Val::Bool(value) = unwrap_secret_operand(state, value, op, site)? else {
        unreachable!("a secret boolean's payload changed during inspection")
    };
    Ok(Some(value))
}

/// Evaluate truthiness without allowing a tainted caller to inspect a secret boolean.
/// Other opaque secret values retain their previous userdata truthiness.
#[inline(always)]
pub(crate) fn checked_truthiness(
    state: &LuaState,
    value: Val,
    op: &str,
    site: Option<OperandSite<'_>>,
) -> LuaResult<bool> {
    if !matches!(value, Val::Userdata(_)) {
        return Ok(value.is_truthy());
    }
    checked_truthiness_userdata(state, value, op, site)
}

#[cold]
fn checked_truthiness_userdata(
    state: &LuaState,
    value: Val,
    op: &str,
    site: Option<OperandSite<'_>>,
) -> LuaResult<bool> {
    Ok(checked_secret_bool(state, value, op, site)?.unwrap_or_else(|| value.is_truthy()))
}

/// Compare wrapped booleans and nil before userdata identity reveals a secret.
/// `None` delegates other values to the existing raw/metamethod path.
#[inline(always)]
pub(crate) fn checked_secret_equality(
    state: &LuaState,
    left: (Val, Option<OperandSite<'_>>),
    right: (Val, Option<OperandSite<'_>>),
) -> LuaResult<Option<bool>> {
    if !matches!(left.0, Val::Userdata(_)) && !matches!(right.0, Val::Userdata(_)) {
        return Ok(None);
    }
    checked_secret_equality_userdata(state, left, right)
}

#[cold]
fn checked_secret_equality_userdata(
    state: &LuaState,
    (left, left_site): (Val, Option<OperandSite<'_>>),
    (right, right_site): (Val, Option<OperandSite<'_>>),
) -> LuaResult<Option<bool>> {
    let left_bool = checked_secret_bool(state, left, COMPARE, left_site)?;
    let right_bool = checked_secret_bool(state, right, COMPARE, right_site)?;
    if left_bool.is_none() && right_bool.is_none() {
        let left_nil = checked_secret_nil(state, left, left_site)?;
        let right_nil = checked_secret_nil(state, right, right_site)?;
        if !left_nil && !right_nil {
            return Ok(None);
        }
        return Ok(Some(
            (left_nil || left.is_nil()) && (right_nil || right.is_nil()),
        ));
    }
    let left = left_bool.or(match left {
        Val::Bool(value) => Some(value),
        _ => None,
    });
    let right = right_bool.or(match right {
        Val::Bool(value) => Some(value),
        _ => None,
    });
    Ok(Some(left.is_some() && left == right))
}

fn checked_secret_nil(
    state: &LuaState,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> LuaResult<bool> {
    if !matches!(secret_payload(state, value), Some(Val::Nil)) {
        return Ok(false);
    }
    Ok(unwrap_secret_operand(state, value, COMPARE, site)?.is_nil())
}

/// Resolve a wrapped table only for ordinary Lua indexing. Fields returned
/// by the table or its __index chain remain plain Lua values; this is not
/// recursive secret propagation or a native-verified information-flow policy.
#[inline(always)]
pub(crate) fn checked_secret_table_read(
    state: &LuaState,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Val> {
    if !matches!(value, Val::Userdata(_)) {
        return Ok(value);
    }
    checked_secret_table_read_userdata(state, value, site)
}

#[cold]
fn checked_secret_table_read_userdata(
    state: &LuaState,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Val> {
    if !matches!(secret_payload(state, value), Some(Val::Table(_))) {
        return Ok(value);
    }
    unwrap_secret_operand(state, value, INDEX, site)
}

/// Inspect only wrapped booleans and numbers before order comparisons.
/// Lua still rejects ordering booleans; numeric payloads use ordinary Lua
/// ordering only after the stack-wide secure-caller check.
#[inline(always)]
pub(crate) fn checked_order_operand(
    state: &LuaState,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Val> {
    if !matches!(value, Val::Userdata(_)) {
        return Ok(value);
    }
    checked_order_operand_userdata(state, value, site)
}

#[cold]
fn checked_order_operand_userdata(
    state: &LuaState,
    value: Val,
    site: Option<OperandSite<'_>>,
) -> LuaResult<Val> {
    match secret_payload(state, value) {
        Some(Val::Bool(_) | Val::Num(_)) => unwrap_secret_operand(state, value, COMPARE, site),
        _ => Ok(value),
    }
}

/// Unwrap to the original value for trusted host APIs, preserving table and
/// ordinary-key identity.
#[inline(always)]
pub fn unwrap_secret(state: &LuaState, value: Val) -> LuaResult<Val> {
    if !matches!(value, Val::Userdata(_)) {
        return Ok(value);
    }
    unwrap_secret_userdata(state, value)
}

#[cold]
fn unwrap_secret_userdata(state: &LuaState, value: Val) -> LuaResult<Val> {
    let Some(payload) = secret_payload(state, value) else {
        return Ok(value);
    };
    if !can_access_secrets(state) {
        return Err(runtime_error(
            "secret access requires an untainted caller without revoked access",
        ));
    }
    Ok(payload)
}

/// Query the exact guard used by secret unwrapping.
///
/// Revocation is independent
/// of taint; securecall and debug taint edits cannot restore it. Saved resumer
/// frames also deny access, preventing coroutine entry from bypassing revocation.
pub fn can_access_secrets(state: &LuaState) -> bool {
    state_is_secure(state) && !state.secret_context_is_revoked()
}

/// Revoke the current Lua context's access, or the immediate caller when called
/// inside a Rust function (the host binding for dropsecretaccess).
///
/// INFERRED: denial lasts through all descendants, protected calls, securecall,
/// tail calls, and coroutine yields. Access returns when that frame ends, even
/// by error. This does not taint the frame. No top-level sentinel revocation.
pub fn revoke_secret_access(state: &mut LuaState) -> LuaResult<()> {
    let target = if state.call_stack[state.ci].is_lua {
        state.ci
    } else {
        state.ci.saturating_sub(1)
    };
    if target == 0 {
        return Err(runtime_error(
            "secret access revocation requires an active calling context",
        ));
    }
    state.mark_secret_context_revoked(target);
    Ok(())
}

fn lua_set_table_security(state: &mut LuaState) -> LuaResult<u32> {
    if !state_is_secure(state) {
        return Ok(0);
    }
    let Val::Table(table) = state.stack_get(state.base) else {
        return Err(runtime_error("settablesecurity requires a table"));
    };
    let option = state.stack_get(state.base + 1);
    let option = match option {
        Val::Num(0.0) => 0,
        Val::Num(1.0) => 1,
        Val::Num(2.0) => 2,
        _ => return Err(runtime_error("invalid TableSecurityOption")),
    };
    set_table_security(state, table, option)?;
    Ok(0)
}

fn lua_secret_wrap(state: &mut LuaState) -> LuaResult<u32> {
    let count = state.top - state.base;
    for index in 0..count {
        let value = wrap_secret(state, state.stack_get(state.base + index))?;
        state.push(value);
    }
    Ok(count as u32)
}

fn lua_secret_unwrap(state: &mut LuaState) -> LuaResult<u32> {
    let count = state.top - state.base;
    for index in 0..count {
        let value = unwrap_secret(state, state.stack_get(state.base + index))?;
        state.push(value);
    }
    Ok(count as u32)
}

fn lua_is_secret_value(state: &mut LuaState) -> LuaResult<u32> {
    let secret = is_secret_value(state, state.stack_get(state.base));
    state.push(Val::Bool(secret));
    Ok(1)
}
