// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_string_util.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::methods::{create_string, create_string_bytes, val_to_string};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
mod decimal;
pub(crate) mod hyperlinks;
pub fn register_c_string_util(state: &mut LuaState) -> LuaResult<()> {
    register_encoding_util_surface(state)?;
    decimal::register_escape_decimal_non_printables(state)?;
    let profile = crate::lua_api::sim(state)?.profile.clone();
    let modern = matches!(
        profile.source_family,
        crate::SourceFamily::Mainline | crate::SourceFamily::Forever
    );
    c_ns!(state, "C_StringUtil", { "EscapeQuotedCodes" => c_string_util_escape_quoted_codes })?;
    if modern {
        c_ns!(state, "C_StringUtil", {
            "EscapeLuaFormatString" => c_string_util_escape_lua_format_string,
            "EscapeLuaPatterns" => c_string_util_escape_lua_patterns,
            "WrapString" => c_string_util_wrap_string,
        })?;
    }
    if modern {
        c_ns!(state, "C_StringUtil", {
            "RemoveContiguousSpaces" => c_string_util_remove_contiguous_spaces,
        })?;
    }
    if modern {
        c_ns!(state, "C_StringUtil", { "TruncateWhenZero" => c_string_util_truncate_when_zero })?;
    }
    // Forever 70707 declares the Retail signatures of the helpers above and
    // below (StringUtilDocumentation.lua:10-203).
    // Forever shape VERIFIED at StringUtilDocumentation.lua:153; semantics
    // INFERRED from the existing Retail markup-stripping model.
    if modern {
        c_ns!(state, "C_StringUtil", { "StripHyperlinks" => c_string_util_strip_hyperlinks })?;
    }
    if modern {
        c_ns!(state, "C_StringUtil", {
            "FloorToNearestString" => |state| format_integer(state, f64::floor),
            "RoundToNearestString" => round_to_nearest_string,
        })?;
    }
    if modern && profile.interface_version >= 120005 {
        c_ns!(state, "C_StringUtil", { "StripTextureMarkupForLooseFiles" => strip_loose_file_textures })?;
    }
    Ok(())
}

fn strip_loose_file_textures(state: &mut LuaState) -> LuaResult<u32> {
    let text = String::from_stack(state, 1)?;
    let stripped = hyperlinks::strip_loose_file_textures(&text);
    lua_values!(state, create_string(state, &stripped))
}

pub fn c_string_util_escape_quoted_codes(state: &mut LuaState) -> LuaResult<u32> {
    let input = some_or_return!(
        val_to_string(state, stack_val(state, 1)),
        lua_values!(state, Val::Nil)
    );
    let escaped = input.replace('|', "||");
    lua_values!(state, create_string(state, &escaped))
}

pub fn c_string_util_escape_lua_format_string(state: &mut LuaState) -> LuaResult<u32> {
    transform_string_bytes(state, escape_lua_format_string)
}

pub fn c_string_util_escape_lua_patterns(state: &mut LuaState) -> LuaResult<u32> {
    transform_string_bytes(state, escape_lua_patterns)
}

pub fn c_string_util_wrap_string(state: &mut LuaState) -> LuaResult<u32> {
    let infix = some_or_return!(string_bytes(state, 1), lua_values!(state, Val::Nil));
    if infix.is_empty() {
        let empty_value = create_string_bytes(state, b"");
        state.push(empty_value);
        return Ok(1);
    }

    let prefix = string_bytes(state, 2).unwrap_or_default();
    let suffix = string_bytes(state, 3).unwrap_or_default();
    let mut wrapped = Vec::with_capacity(prefix.len() + infix.len() + suffix.len());
    wrapped.extend(prefix);
    wrapped.extend(infix);
    wrapped.extend(suffix);
    lua_values!(state, create_string_bytes(state, &wrapped))
}

fn c_string_util_remove_contiguous_spaces(state: &mut LuaState) -> LuaResult<u32> {
    let input = string_bytes(state, 1)
        .ok_or_else(|| runtime_error("RemoveContiguousSpaces expects string text"))?;
    let Val::Num(limit) = stack_val(state, 2) else {
        return Err(runtime_error(
            "RemoveContiguousSpaces expects numeric maxAllowedSpaces",
        ));
    };
    // Simulator policy; native invalid-limit validation remains unverified.
    let valid_limit = limit.is_finite() && limit >= 0.0 && limit.fract() == 0.0;
    if !valid_limit {
        return Err(runtime_error(
            "maxAllowedSpaces must be a finite nonnegative integer",
        ));
    }
    let max_spaces = limit.min(input.len() as f64) as usize;
    let trimmed = truncate_ascii_space_runs(&input, max_spaces);
    lua_values!(state, create_string_bytes(state, &trimmed))
}

fn c_string_util_truncate_when_zero(state: &mut LuaState) -> LuaResult<u32> {
    // Strict numeric validation is simulator policy, not native conformance.
    let Val::Num(number) = stack_val(state, 1) else {
        return Err(runtime_error("TruncateWhenZero expects a number"));
    };
    if !number.is_finite() {
        return Err(runtime_error("TruncateWhenZero expects a finite number"));
    }
    let integer = number.floor();
    let text = if integer == 0.0 {
        String::new()
    } else {
        format!("{integer:.0}")
    };
    lua_values!(state, create_string(state, &text))
}

fn c_string_util_strip_hyperlinks(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Str(_) = stack_val(state, 1) else {
        return Err(runtime_error("StripHyperlinks expects string text"));
    };
    let text = val_to_string(state, stack_val(state, 1))
        .ok_or_else(|| runtime_error("StripHyperlinks expects UTF-8 text"))?;
    // Ordinary Lua truthiness is simulator policy for optional flags.
    let enabled = |index| !matches!(stack_val(state, index), Val::Nil | Val::Bool(false));
    let options = hyperlinks::StripHyperlinksOptions {
        maintain_color: enabled(2),
        maintain_brackets: enabled(3),
        strip_newlines: enabled(4),
        maintain_atlases: enabled(5),
        maintain_textures: enabled(6),
    };
    let stripped = hyperlinks::strip_hyperlinks(&text, &options);
    lua_values!(state, create_string(state, &stripped))
}

fn truncate_ascii_space_runs(input: &[u8], max_spaces: usize) -> Vec<u8> {
    let mut spaces = 0;
    input
        .iter()
        .copied()
        .filter(|&byte| {
            if byte != b' ' {
                spaces = 0;
                return true;
            }
            if spaces == max_spaces {
                return false;
            }
            spaces += 1;
            true
        })
        .collect()
}

fn round_to_nearest_string(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED: nearest integer with ties toward positive infinity, like floor(n + .5).
    format_integer(state, |number| (number + 0.5).floor())
}

fn format_integer(state: &mut LuaState, round: fn(f64) -> f64) -> LuaResult<u32> {
    let number = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Num(number) = number else {
        return Err(runtime_error("integer formatting requires a number"));
    };
    // INFERRED: reject nonfinite inputs; native invalid-input policy is unverified.
    if !number.is_finite() {
        return Err(runtime_error("integer formatting requires a finite number"));
    }
    let rounded = round(number);
    let text = if rounded == 0.0 {
        "0".to_owned()
    } else {
        format!("{rounded:.0}")
    };
    lua_values!(state, create_string(state, &text))
}

fn transform_string_bytes(state: &mut LuaState, transform: fn(&[u8]) -> Vec<u8>) -> LuaResult<u32> {
    let input = some_or_return!(string_bytes(state, 1), lua_values!(state, Val::Nil));
    let transformed = transform(&input);
    lua_values!(state, create_string_bytes(state, &transformed))
}

fn string_bytes(state: &LuaState, index: i32) -> Option<Vec<u8>> {
    let Val::Str(string_ref) = stack_val(state, index) else {
        return None;
    };
    state
        .gc
        .string_arena
        .get(string_ref)
        .map(|string| string.data().to_vec())
}

fn escape_lua_format_string(input: &[u8]) -> Vec<u8> {
    escape_ascii_characters(input, b"%")
}

fn escape_lua_patterns(input: &[u8]) -> Vec<u8> {
    escape_ascii_characters(input, b"^$()%.[]*+-?")
}

fn escape_ascii_characters(input: &[u8], characters: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(input.len());
    for &byte in input {
        if characters.contains(&byte) {
            escaped.push(b'%');
        }
        escaped.push(byte);
    }
    escaped
}

use crate::lua_api::encoding::{json_to_lua_value, lua_value_to_json};
fn register_encoding_util_surface(state: &mut LuaState) -> LuaResult<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    c_ns!(state, "C_EncodingUtil", {
        "SerializeJSON" => encoding_util_serialize_json,
        "DeserializeJSON" => encoding_util_deserialize_json,
        "EncodeBase64" => |s| {
            let bytes = string_bytes(s, 1).ok_or_else(|| runtime_error("expected string"))?;
            let text = create_string(s, &STANDARD.encode(bytes));
            s.push(text);
            Ok(1)
        },
        "DecodeBase64" => |s| {
            let bytes = string_bytes(s, 1).ok_or_else(|| runtime_error("expected string"))?;
            let decoded = STANDARD
                .decode(bytes)
                .map_err(|_| runtime_error("invalid base64"))?;
            let text = create_string_bytes(s, &decoded);
            s.push(text);
            Ok(1)
        },
    })
}

fn encoding_util_serialize_json(state: &mut LuaState) -> LuaResult<u32> {
    let value = stack_val(state, 1);
    let json = some_or_return!(lua_value_to_json(state, value), Ok(0));
    lua_values!(state, create_string(state, &json.to_string()))
}

fn encoding_util_deserialize_json(state: &mut LuaState) -> LuaResult<u32> {
    let source = some_or_return!(val_to_string(state, stack_val(state, 1)), Ok(0));
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&source) else {
        return Ok(0);
    };
    lua_values!(state, json_to_lua_value(state, json))
}
