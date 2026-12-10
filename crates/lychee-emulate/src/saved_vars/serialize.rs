// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/saved_variables_serialize.rs, GPL-3.0-only).
use std::fmt::Write;

use lychee_lua_vm::Val;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::table::Table;

/// Serialize one owned global without substituting or omitting unsupported data.
/// On failure, leave any previously serialized assignments intact.
pub(super) fn serialize_assignment(
    out: &mut String,
    state: &LuaState,
    name: &str,
    value: Val,
) -> Result<(), String> {
    if !valid_global_name(name) {
        return Err(unsupported("invalid SavedVariables global name"));
    }
    let start = out.len();
    let _ = write!(out, "{name} = ");
    if let Err(error) = serialize_value(out, state, value, 0, &mut Vec::new()) {
        out.truncate(start);
        return Err(format!("SavedVariables {name}: {error}"));
    }
    out.push('\n');
    Ok(())
}

/// Serialize one owned global for UI reload, omitting unsupported entries
/// (functions, userdata, cycles, non-finite numbers, or nesting beyond 64).
pub(super) fn serialize_assignment_lossy(
    out: &mut String,
    state: &LuaState,
    name: &str,
    value: Val,
) {
    if !valid_global_name(name) {
        return;
    }
    let start = out.len();
    let _ = write!(out, "{name} = ");
    if serialize_value_lossy(out, state, value, 0, &mut Vec::new()) {
        out.push('\n');
    } else {
        out.truncate(start);
    }
}

fn serialize_value_lossy(
    out: &mut String,
    state: &LuaState,
    value: Val,
    depth: usize,
    seen: &mut Vec<GcRef<Table>>,
) -> bool {
    match value {
        Val::Nil => out.push_str("nil"),
        Val::Bool(value) => out.push_str(if value { "true" } else { "false" }),
        Val::Num(value) if value.is_finite() => {
            let _ = write!(out, "{value}");
        }
        Val::Str(value) => {
            let Some(string) = state.gc.string_arena.get(value) else {
                return false;
            };
            write_bytes(out, string.data());
        }
        Val::Table(table) => return serialize_table_lossy(out, state, table, depth, seen),
        _ => return false,
    }
    true
}

fn serialize_table_lossy(
    out: &mut String,
    state: &LuaState,
    table_ref: GcRef<Table>,
    depth: usize,
    seen: &mut Vec<GcRef<Table>>,
) -> bool {
    if seen.contains(&table_ref) || depth >= 64 {
        return false;
    }
    let Some(table) = state.gc.tables.get(table_ref) else {
        return false;
    };
    seen.push(table_ref);
    out.push_str("{\n");
    let indent = "\t".repeat(depth + 1);
    let array_values = table.array_slice();
    let mut dense_ok = true;
    let mut sparse = Vec::new();
    for (index, &value) in array_values.iter().enumerate() {
        if matches!(value, Val::Nil) {
            dense_ok = false;
            continue;
        }
        if dense_ok {
            let entry_start = out.len();
            let _ = write!(out, "{indent}");
            if serialize_value_lossy(out, state, value, depth + 1, seen) {
                let _ = writeln!(out, ", -- [{}]", index + 1);
            } else {
                out.truncate(entry_start);
                dense_ok = false;
            }
        } else {
            sparse.push((SavedVarKey::Number((index + 1) as f64), value));
        }
    }
    for (key, value) in table.hash_entries() {
        if matches!(value, Val::Nil) {
            continue;
        }
        if let Ok(key) = classify_key(state, key) {
            sparse.push((key, value));
        }
    }
    sparse.sort_by(|left, right| left.0.cmp(&right.0));
    for (key, value) in sparse {
        let entry_start = out.len();
        let _ = write!(out, "{indent}[");
        if write_key(out, &key).is_ok() {
            out.push_str("] = ");
            if serialize_value_lossy(out, state, value, depth + 1, seen) {
                out.push_str(",\n");
                continue;
            }
        }
        out.truncate(entry_start);
    }
    let _ = write!(out, "{}}}", "\t".repeat(depth));
    seen.pop();
    true
}

fn valid_global_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !matches!(
            name,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

fn unsupported(message: &str) -> String {
    message.to_string()
}

fn serialize_value(
    out: &mut String,
    state: &LuaState,
    value: Val,
    depth: usize,
    seen: &mut Vec<GcRef<Table>>,
) -> Result<(), String> {
    match value {
        Val::Nil => out.push_str("nil"),
        Val::Bool(value) => out.push_str(if value { "true" } else { "false" }),
        Val::Num(value) => write_number(out, value)?,
        Val::Str(value) => {
            let value = state
                .gc
                .string_arena
                .get(value)
                .ok_or_else(|| unsupported("invalid string reference"))?;
            write_bytes(out, value.data());
        }
        Val::Table(table) => serialize_table(out, state, table, depth, seen)?,
        _ => {
            return Err(unsupported(&format!(
                "unsupported value type: {}",
                value.type_name()
            )));
        }
    }
    Ok(())
}

fn write_number(out: &mut String, value: f64) -> Result<(), String> {
    if !value.is_finite() {
        return Err(unsupported("non-finite number"));
    }
    // Rust's shortest decimal representation round-trips finite f64 values.
    // Avoid converting integral numbers to i64, which also loses signed zero.
    let _ = write!(out, "{value}");
    Ok(())
}

fn write_bytes(out: &mut String, value: &[u8]) {
    out.push('"');
    for &byte in value {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            b' '..=b'~' => out.push(char::from(byte)),
            // Lua decimal escapes consume up to three digits. Always emit all
            // three so a following ASCII digit cannot become part of the byte.
            _ => {
                let _ = write!(out, "\\{byte:03}");
            }
        }
    }
    out.push('"');
}

fn serialize_table(
    out: &mut String,
    state: &LuaState,
    table_ref: GcRef<Table>,
    depth: usize,
    seen: &mut Vec<GcRef<Table>>,
) -> Result<(), String> {
    if seen.contains(&table_ref) {
        return Err(unsupported("cyclic table"));
    }
    // Bound recursion before overflowing Rust's stack or Lua's parser limit.
    if depth >= 128 {
        return Err(unsupported("table nesting exceeds supported depth (128)"));
    }
    seen.push(table_ref);

    out.push_str("{\n");
    let indent = "\t".repeat(depth + 1);
    let table = state
        .gc
        .tables
        .get(table_ref)
        .ok_or_else(|| unsupported("invalid table reference"))?;
    let array_values = table.array_slice();
    let array_len = array_values
        .iter()
        .take_while(|value| !matches!(value, Val::Nil))
        .count();

    for (index, value) in array_values.iter().take(array_len).copied().enumerate() {
        let _ = write!(out, "{indent}");
        serialize_value(out, state, value, depth + 1, seen)?;
        let _ = writeln!(out, ", -- [{}]", index + 1);
    }

    for (key, value) in collect_remaining_entries(state, table, array_len)? {
        let _ = write!(out, "{indent}[");
        write_key(out, &key)?;
        out.push_str("] = ");
        serialize_value(out, state, value, depth + 1, seen)?;
        out.push_str(",\n");
    }

    let _ = write!(out, "{}}}", "\t".repeat(depth));
    seen.pop();
    Ok(())
}

fn collect_remaining_entries(
    state: &LuaState,
    table: &Table,
    array_len: usize,
) -> Result<Vec<(SavedVarKey, Val)>, String> {
    let mut entries = Vec::new();
    // The dense prefix ends at the first hole, but later occupied array slots
    // remain saved data and need explicit numeric keys.
    for (index, &value) in table.array_slice().iter().enumerate().skip(array_len) {
        if !matches!(value, Val::Nil) {
            entries.push((SavedVarKey::Number((index + 1) as f64), value));
        }
    }
    for (key, value) in table.hash_entries() {
        // Hash tombstones retain their key after deletion. They are not data.
        if !matches!(value, Val::Nil) {
            entries.push((classify_key(state, key)?, value));
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

fn classify_key(state: &LuaState, key: Val) -> Result<SavedVarKey, String> {
    match key {
        Val::Str(key) => {
            let string = state
                .gc
                .string_arena
                .get(key)
                .ok_or_else(|| unsupported("invalid string key reference"))?;
            Ok(SavedVarKey::String(string.data().to_vec()))
        }
        Val::Num(number) if number.is_finite() => Ok(SavedVarKey::Number(number)),
        Val::Num(_) => Err(unsupported("non-finite numeric key")),
        Val::Bool(value) => Ok(SavedVarKey::Bool(value)),
        _ => Err(unsupported(&format!(
            "unsupported table key type: {}",
            key.type_name()
        ))),
    }
}

fn write_key(out: &mut String, key: &SavedVarKey) -> Result<(), String> {
    match key {
        SavedVarKey::String(key) => write_bytes(out, key),
        SavedVarKey::Number(number) => write_number(out, *number)?,
        SavedVarKey::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
enum SavedVarKey {
    String(Vec<u8>),
    Number(f64),
    Bool(bool),
}

impl SavedVarKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering::{Greater, Less};
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.total_cmp(right),
            (Self::Bool(left), Self::Bool(right)) => left.cmp(right),
            (Self::String(left), Self::String(right)) => left.cmp(right),
            (Self::Number(_), _) | (Self::Bool(_), Self::String(_)) => Less,
            _ => Greater,
        }
    }
}
