// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (utility_system_spell, GPL-3.0-only).
use crate::bridge::stack_val;
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
pub fn strsplit(state: &mut LuaState) -> LuaResult<u32> {
    let delim = val_to_string_bytes(state, stack_val(state, 1));
    let input = val_to_string_bytes(state, stack_val(state, 2));
    let limit = match stack_val(state, 3) {
        Val::Num(n) if n > 0.0 => Some(n as usize),
        _ => None,
    };
    let (Some(delim), Some(input)) = (delim, input) else {
        state.push(Val::Nil);
        return Ok(1);
    };

    let pieces = split_on_delimiter_set(&input, &delim, limit);
    let count = pieces.len() as u32;
    for piece in pieces {
        let s = state.gc.intern_string(&piece);
        state.push(Val::Str(s));
    }
    Ok(count.max(1))
}

fn split_on_delimiter_set(input: &[u8], delim: &[u8], limit: Option<usize>) -> Vec<Vec<u8>> {
    let mut delim_lookup = [false; 256];
    for &byte in delim {
        delim_lookup[byte as usize] = true;
    }
    let mut pieces = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let max_pieces = limit.unwrap_or(usize::MAX);
    for &byte in input {
        let is_delim = delim_lookup[byte as usize];
        let can_split = pieces.len() + 1 < max_pieces;
        if is_delim && can_split {
            pieces.push(std::mem::take(&mut current));
        } else {
            current.push(byte);
        }
    }
    pieces.push(current);
    pieces
}

/// `strjoin(delimiter, ...)` — concatenate the variadic arguments separated by
/// `delimiter` with `lua_concat` semantics: strings and numbers only, anything
/// else raises "attempt to concatenate a <type> value" (3.3.5a Script_strjoin;
/// Retail 12.1.5 observation in Meorawr/elune#16).
pub fn strjoin(state: &mut LuaState) -> LuaResult<u32> {
    let nargs = (state.top as i32 - state.base as i32) as usize;
    let mut out: Vec<u8> = Vec::new();
    for index in 2..=nargs {
        if index > 2 {
            out.extend_from_slice(&concat_operand_bytes(state, stack_val(state, 1))?);
        }
        let slot = state.base + index - 1;
        out.extend_from_slice(&concat_operand_bytes(state, state.stack_get(slot))?);
    }
    let joined = state.gc.intern_string(&out);
    state.push(Val::Str(joined));
    Ok(1)
}

/// `strtrim(str [, chars])` — strip leading and trailing bytes from `chars` (default `" \t\r\n"`).
pub fn strtrim(state: &mut LuaState) -> LuaResult<u32> {
    let Some(input) = val_to_string_bytes(state, stack_val(state, 1)) else {
        let empty = state.gc.intern_string(b"");
        state.push(Val::Str(empty));
        return Ok(1);
    };
    let chars = val_to_string_bytes(state, stack_val(state, 2))
        .unwrap_or_else(|| b" \t\r\n".to_vec());
    let mut lookup = [false; 256];
    for &b in &chars {
        lookup[b as usize] = true;
    }
    let start = input
        .iter()
        .position(|&b| !lookup[b as usize])
        .unwrap_or(input.len());
    let end = input
        .iter()
        .rposition(|&b| !lookup[b as usize])
        .map_or(start, |idx| idx + 1);
    let trimmed = state.gc.intern_string(&input[start..end]);
    state.push(Val::Str(trimmed));
    Ok(1)
}

/// `strsplittable(delimiter, str [, pieces])` — same as `strsplit`, returned as a 1-based Lua table.
pub fn strsplittable(state: &mut LuaState) -> LuaResult<u32> {
    let delim = val_to_string_bytes(state, stack_val(state, 1));
    let input = val_to_string_bytes(state, stack_val(state, 2));
    let limit = match stack_val(state, 3) {
        Val::Num(n) if n > 0.0 => Some(n as usize),
        _ => None,
    };
    let table_ref = state.gc.alloc_table(lychee_lua_vm::vm::table::Table::new());
    if let (Some(delim), Some(input)) = (delim, input) {
        let pieces = split_on_delimiter_set(&input, &delim, limit);
        for (idx, piece) in pieces.into_iter().enumerate() {
            let s = state.gc.intern_string(&piece);
            if let Some(table) = state.gc.tables.get_mut(table_ref) {
                table.raw_set(
                    Val::Num((idx + 1) as f64),
                    Val::Str(s),
                    &state.gc.string_arena,
                )?;
            }
        }
    }
    state.push(Val::Table(table_ref));
    Ok(1)
}

/// `strconcat(...)` — concatenate all string/number arguments without a delimiter.
pub fn strconcat(state: &mut LuaState) -> LuaResult<u32> {
    let nargs = (state.top as i32 - state.base as i32).max(0) as usize;
    let mut out: Vec<u8> = Vec::new();
    for index in 1..=nargs {
        let slot = state.base + index - 1;
        out.extend_from_slice(&concat_operand_bytes(state, state.stack_get(slot))?);
    }
    let joined = state.gc.intern_string(&out);
    state.push(Val::Str(joined));
    Ok(1)
}

/// `strlenutf8(str)` — count UTF-8 code points (leading bytes != 10xxxxxx).
pub fn strlenutf8(state: &mut LuaState) -> LuaResult<u32> {
    let count = val_to_string_bytes(state, stack_val(state, 1))
        .map_or(0usize, |bytes| {
            bytes.iter().filter(|&&b| (b & 0xC0) != 0x80).count()
        });
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn concat_operand_bytes(state: &LuaState, val: Val) -> LuaResult<Vec<u8>> {
    match val {
        Val::Str(s) => Ok(state
            .gc
            .string_arena
            .get(s)
            .map(|s| s.data().to_vec())
            .unwrap_or_default()),
        // `Val`'s Display uses Lua's %.14g number formatting.
        Val::Num(_) => Ok(val.to_string().into_bytes()),
        other => Err(runtime_error(format!(
            "attempt to concatenate a {} value",
            other.type_name()
        ))),
    }
}

fn val_to_string_bytes(state: &LuaState, val: Val) -> Option<Vec<u8>> {
    match val {
        Val::Str(s) => state.gc.string_arena.get(s).map(|s| s.data().to_vec()),
        Val::Num(n) => Some(format!("{n}").into_bytes()),
        Val::Bool(b) => Some(if b {
            b"true".to_vec()
        } else {
            b"false".to_vec()
        }),
        _ => None,
    }
}
