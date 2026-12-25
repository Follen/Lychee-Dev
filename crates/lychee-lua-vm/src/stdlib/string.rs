//! String library: pattern matching, formatting, string manipulation.
//!
//! Reference: `lstrlib.c` in PUC-Rio Lua 5.1.1.

use super::{arg, bad_argument, check_args, check_string, nargs};
use crate::error::{LuaError, LuaResult};
use crate::table_security::{BOOLEAN_TEST, checked_truthiness, is_secret_value};
use crate::vm::state::LuaState;
use crate::vm::value::{Userdata, Val};

/// Extracts a numeric argument, coercing strings to numbers.
/// Matches PUC-Rio's `luaL_checknumber` behavior.
fn check_number(state: &LuaState, name: &str, n: usize) -> LuaResult<f64> {
    let val = arg(state, n);
    match val {
        Val::Num(v) => Ok(v),
        Val::Str(r) => {
            let data = state
                .gc
                .string_arena
                .get(r)
                .map(|s| s.data())
                .unwrap_or_default();
            crate::vm::execute::str_to_number(data).ok_or_else(|| {
                let text = String::from_utf8_lossy(data);
                bad_argument(name, n + 1, &format!("number expected, got '{text}'"))
            })
        }
        _ => Err(bad_argument(name, n + 1, "number expected")),
    }
}

/// Extracts an integer argument (truncates float), coercing strings.
/// Matches PUC-Rio's `luaL_checkinteger`.
#[allow(clippy::cast_possible_truncation)]
fn check_int(state: &LuaState, name: &str, n: usize) -> LuaResult<i64> {
    Ok(check_number(state, name, n)? as i64)
}

/// Extracts an optional integer argument, defaulting to `default` if nil/absent.
#[allow(clippy::cast_possible_truncation)]
fn opt_int(state: &LuaState, name: &str, n: usize, default: i64) -> LuaResult<i64> {
    if nargs(state) <= n || matches!(arg(state, n), Val::Nil) {
        return Ok(default);
    }
    check_int(state, name, n)
}

/// Relative string position: negative means back from end.
/// PUC-Rio's `posrelat`.
fn posrelat(pos: i64, len: usize) -> i64 {
    if pos >= 0 { pos } else { pos + len as i64 + 1 }
}

/// `string.len(s)` -- Returns the length of a string.
pub fn str_len(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.len", state, 1)?;
    let s = check_string(state, "string.len", 0)?;
    #[allow(clippy::cast_precision_loss)]
    let len = s.len() as f64;
    state.push_result(Val::Num(len))
}

/// `string.byte(s [, i [, j]])` -- Returns byte values of characters.
pub fn str_byte(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.byte", state, 1)?;
    let s = check_string(state, "string.byte", 0)?;
    let len = s.len();

    let posi = opt_int(state, "string.byte", 1, 1).map(|i| posrelat(i, len))?;
    let pose = opt_int(state, "string.byte", 2, posi).map(|j| posrelat(j, len))?;

    let posi = posi.max(1) as usize;
    let pose = pose.min(len as i64).max(0) as usize;

    if posi > pose {
        return Ok(0);
    }

    let n = pose - posi + 1;
    state.ensure_stack(state.top + n);

    for i in posi..=pose {
        state.push(Val::Num(f64::from(s[i - 1])));
    }

    Ok(n as u32)
}

/// `string.char(...)` -- Returns a string of characters from byte values.
pub fn str_char(state: &mut LuaState) -> LuaResult<u32> {
    let n = nargs(state);
    let mut buf = Vec::with_capacity(n);

    for i in 0..n {
        let c = check_number(state, "string.char", i)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = c as u32;
        if byte > 255 {
            return Err(bad_argument("string.char", i + 1, "invalid value"));
        }
        #[allow(clippy::cast_possible_truncation)]
        buf.push(byte as u8);
    }

    let r = state.gc.intern_string(&buf);
    state.push_result(Val::Str(r))
}

/// `string.sub(s, i [, j])` -- Returns a substring.
pub fn str_sub(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.sub", state, 2)?;
    let s = check_string(state, "string.sub", 0)?;
    let len = s.len();

    let start = posrelat(check_int(state, "string.sub", 1)?, len);
    #[allow(clippy::cast_possible_truncation)]
    let end = opt_int(state, "string.sub", 2, len as i64).map(|j| posrelat(j, len))?;

    let start = start.max(1) as usize;
    let end = end.min(len as i64).max(0) as usize;

    if start <= end {
        let r = state.gc.intern_string(&s[start - 1..end]);
        state.push(Val::Str(r));
    } else {
        let r = state.gc.intern_string_static(b"");
        state.push(Val::Str(r));
    }
    Ok(1)
}

/// Leaf-compatible `string.sub` using zero-copy substring interning on hits.
pub fn str_sub_leaf(state: &mut LuaState) -> LuaResult<u32> {
    if let Some(result) = intern_numeric_slice(state) {
        let value = Val::Str(result);
        if state.in_leaf_call() {
            state.leaf_result(0, value);
        } else {
            state.push(value);
        }
        return Ok(1);
    }
    if state.in_leaf_call() {
        return Ok(crate::vm::closure::LEAF_FALLBACK_RESULT);
    }
    str_sub(state)
}

#[inline]
fn intern_numeric_slice(
    state: &mut LuaState,
) -> Option<crate::vm::gc::arena::GcRef<crate::vm::string::LuaString>> {
    if nargs(state) < 2 {
        return None;
    }
    let (Val::Str(source), Val::Num(first)) = (arg(state, 0), arg(state, 1)) else {
        return None;
    };
    let len = state.gc.string_arena.get(source)?.len();
    let last = match arg(state, 2) {
        Val::Num(last) => posrelat(last as i64, len),
        Val::Nil => len as i64,
        _ => return None,
    };
    let start = posrelat(first as i64, len).max(1) as usize;
    let end = last.clamp(0, len as i64) as usize;
    if start == 1 && end == len {
        return Some(source);
    }
    let (start, end) = if start <= end {
        (start - 1, end)
    } else {
        (0, 0)
    };
    state.gc.intern_string_subslice(source, start, end)
}

/// PUC-Rio 32-bit limit: ~4GB. Use same limit for cross-platform consistency.
const MAX_STRING_SIZE: usize = (u32::MAX - 2) as usize;

/// `string.rep(s, n)` -- Returns a string repeated n times.
pub fn str_rep(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.rep", state, 2)?;
    let s = check_string(state, "string.rep", 0)?;
    let n = check_int(state, "string.rep", 1)?;

    if n <= 0 {
        let r = state.gc.intern_string_static(b"");
        state.push(Val::Str(r));
    } else {
        let total = s.len().saturating_mul(n as usize);
        if total > MAX_STRING_SIZE {
            return Err(LuaError::Runtime(crate::RuntimeError {
                message: "string length overflow".to_string(),
                level: 0,
                traceback: vec![],
            }));
        }
        let mut buf = Vec::with_capacity(total);
        for _ in 0..n {
            buf.extend_from_slice(&s);
        }
        let r = state.gc.intern_string(&buf);
        state.push(Val::Str(r));
    }
    Ok(1)
}

/// `string.reverse(s)` -- Returns the string reversed.
pub fn str_reverse(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.reverse", state, 1)?;
    let s = check_string(state, "string.reverse", 0)?;
    let mut reversed = s;
    reversed.reverse();
    let r = state.gc.intern_string(&reversed);
    state.push_result(Val::Str(r))
}

/// `string.lower(s)` -- Returns the string with all uppercase letters lowered.
/// Uses libc `tolower` for locale-aware conversion (matching PUC-Rio).
#[allow(unsafe_code)]
pub fn str_lower(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.lower", state, 1)?;
    let s = check_string(state, "string.lower", 0)?;
    let lowered: Vec<u8> = s
        .iter()
        .map(|&c| unsafe { tolower(i32::from(c)) as u8 })
        .collect();
    let r = state.gc.intern_string(&lowered);
    state.push_result(Val::Str(r))
}

/// `string.upper(s)` -- Returns the string with all lowercase letters raised.
/// Uses libc `toupper` for locale-aware conversion (matching PUC-Rio).
#[allow(unsafe_code)]
pub fn str_upper(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.upper", state, 1)?;
    let s = check_string(state, "string.upper", 0)?;
    let uppered: Vec<u8> = s
        .iter()
        .map(|&c| unsafe { toupper(i32::from(c)) as u8 })
        .collect();
    let r = state.gc.intern_string(&uppered);
    state.push_result(Val::Str(r))
}

/// Maximum number of captures for pattern matching.
const LUA_MAXCAPTURES: usize = 32;

/// `string.format(formatstring, ...)` -- Formats values into a string.
///
/// Supports: %d, %i, %u, %f, %e, %E, %g, %G, %o, %x, %X, %c, %s, %q, %%.
/// Width, precision, and flags (-, +, space, 0, #) are supported.
///
/// Reference: `str_format` in `lstrlib.c`.
pub fn str_format(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.format", state, 1)?;
    let fmt = check_string(state, "string.format", 0)?;
    let secret_result = (0..nargs(state)).any(|index| is_secret_value(state, arg(state, index)));
    let mut result = Vec::new();
    let mut arg_idx = 1usize; // Next argument index (0 = format string itself).
    let mut i = 0;

    while i < fmt.len() {
        if fmt[i] != b'%' {
            result.push(fmt[i]);
            i += 1;
            continue;
        }
        i += 1; // Skip '%'.
        if i >= fmt.len() {
            return Err(bad_argument(
                "string.format",
                1,
                "invalid format string (ends with '%')",
            ));
        }

        if fmt[i] == b'%' {
            result.push(b'%');
            i += 1;
            continue;
        }

        let spec = FormatSpec::parse(&fmt, &mut i)?;
        let val = arg(state, arg_idx);
        arg_idx += 1;
        match spec.conversion {
            b'd' | b'i' | b'u' | b'o' | b'x' | b'X' | b'f' | b'e' | b'E' | b'g' | b'G' => {
                let n = coerce_to_number_err(state, val, "string.format", arg_idx)?;
                result.extend_from_slice(spec.number(n).as_bytes());
            }
            b'c' => {
                let n = coerce_to_number_err(state, val, "string.format", arg_idx)?;
                result.push((n as u32 & 0xff) as u8);
            }
            b's' => {
                if append_secret_format_string(state, val, &mut result, arg_idx)? {
                    continue;
                }
                if let Val::Str(r) = val {
                    let bytes = state.gc.string_arena.get(r).map_or(&[][..], |s| s.data());
                    spec.append_string(bytes, &mut result);
                } else {
                    spec.append_string(val.to_string().as_bytes(), &mut result);
                }
            }
            b'q' => {
                let Val::Str(r) = val else {
                    return Err(bad_argument("string.format", arg_idx, "string expected"));
                };
                let s = state
                    .gc
                    .string_arena
                    .get(r)
                    .map(|s| s.data())
                    .unwrap_or_default();
                result.push(b'"');
                for &byte in s {
                    match byte {
                        b'\\' => result.extend_from_slice(b"\\\\"),
                        b'"' => result.extend_from_slice(b"\\\""),
                        // PUC-Rio: newline is escaped as backslash + actual newline.
                        b'\n' => {
                            result.push(b'\\');
                            result.push(b'\n');
                        }
                        b'\r' => result.extend_from_slice(b"\\r"),
                        // PUC-Rio: null byte is escaped as \000 (3-digit octal).
                        b'\0' => result.extend_from_slice(b"\\000"),
                        _ => result.push(byte),
                    }
                }
                result.push(b'"');
            }
            _ => {
                return Err(bad_argument(
                    "string.format",
                    1,
                    &format!("invalid option '%{}'", char::from(spec.conversion)),
                ));
            }
        }
    }

    let r = state.gc.intern_string(&result);
    let output = if secret_result {
        Val::Userdata(state.gc.alloc_userdata(Userdata::secret(Val::Str(r))))
    } else {
        Val::Str(r)
    };
    state.push_result(output)
}

/// Opaque `%s` operation: copy VM-private string bytes without exposing a Lua
/// payload. Secret strings ignore width and precision; the caller wraps the
/// complete result. Tainted-call permission is inferred, not native-verified.
fn append_secret_format_string(
    state: &LuaState,
    value: Val,
    output: &mut Vec<u8>,
    arg_index: usize,
) -> LuaResult<bool> {
    let Val::Userdata(reference) = value else {
        return Ok(false);
    };
    let Some(payload) = state
        .gc
        .userdata
        .get(reference)
        .and_then(Userdata::secret_value)
    else {
        return Ok(false);
    };
    let Val::Str(reference) = payload else {
        return Err(bad_argument(
            "string.format",
            arg_index,
            "secret string expected",
        ));
    };
    let string = state.gc.string_arena.get(reference).ok_or_else(|| {
        bad_argument(
            "string.format",
            arg_index,
            "secret string has been collected",
        )
    })?;
    output.extend_from_slice(string.data());
    Ok(true)
}

/// Coerce a value to f64 or return an error.
fn coerce_to_number_err(state: &LuaState, val: Val, name: &str, arg_n: usize) -> LuaResult<f64> {
    match val {
        Val::Num(n) => Ok(n),
        Val::Str(r) => {
            let s = state
                .gc
                .string_arena
                .get(r)
                .map(|s| String::from_utf8_lossy(s.data()).to_string())
                .unwrap_or_default();
            s.trim()
                .parse::<f64>()
                .map_err(|_| bad_argument(name, arg_n, "number expected"))
        }
        _ => Err(bad_argument(name, arg_n, "number expected")),
    }
}

struct FormatSpec<'a> {
    flags: &'a [u8],
    width: usize,
    precision: Option<usize>,
    conversion: u8,
}

impl<'a> FormatSpec<'a> {
    fn parse(fmt: &'a [u8], pos: &mut usize) -> LuaResult<Self> {
        let start = *pos;
        while fmt.get(*pos).is_some_and(|b| b"-+ #0".contains(b)) {
            *pos += 1;
        }
        let flags = &fmt[start..*pos];
        let width = Self::decimal(fmt, pos).unwrap_or(0);
        let precision = if fmt.get(*pos) == Some(&b'.') {
            *pos += 1;
            if fmt.get(*pos).is_some_and(u8::is_ascii_digit) {
                Self::decimal(fmt, pos)
            } else {
                Some(0)
            }
        } else {
            None
        };
        let conversion = *fmt
            .get(*pos)
            .ok_or_else(|| bad_argument("string.format", 1, "invalid format string"))?;
        *pos += 1;
        Ok(Self {
            flags,
            width,
            precision,
            conversion,
        })
    }

    fn decimal(fmt: &[u8], pos: &mut usize) -> Option<usize> {
        let start = *pos;
        while fmt.get(*pos).is_some_and(u8::is_ascii_digit) {
            *pos += 1;
        }
        std::str::from_utf8(&fmt[start..*pos]).ok()?.parse().ok()
    }

    fn sign(&self, negative: bool) -> &'static str {
        if negative {
            "-"
        } else if self.flags.contains(&b'+') {
            "+"
        } else if self.flags.contains(&b' ') {
            " "
        } else {
            ""
        }
    }

    fn number(&self, n: f64) -> String {
        let alt = self.flags.contains(&b'#');
        let unsigned = n as u64;
        let (prefix, digits) = match self.conversion {
            b'd' | b'i' => {
                let integer = n as i64;
                (self.sign(integer < 0), integer.unsigned_abs().to_string())
            }
            b'u' => ("", unsigned.to_string()),
            b'o' => (
                if alt && unsigned != 0 { "0" } else { "" },
                format!("{unsigned:o}"),
            ),
            b'x' => (if alt { "0x" } else { "" }, format!("{unsigned:x}")),
            b'X' => (if alt { "0X" } else { "" }, format!("{unsigned:X}")),
            _ => return self.float(n),
        };
        self.pad_number(prefix, &digits, true)
    }

    fn pad_number(&self, sign: &str, digits: &str, allow_zero: bool) -> String {
        pad_number(
            sign,
            digits,
            self.width,
            self.flags.contains(&b'-'),
            allow_zero && self.flags.contains(&b'0'),
        )
    }

    fn float(&self, n: f64) -> String {
        if !n.is_finite() {
            let upper = self.conversion.is_ascii_uppercase();
            let digits = match (n.is_nan(), upper) {
                (true, true) => "NAN",
                (true, false) => "nan",
                (false, true) => "INF",
                (false, false) => "inf",
            };
            return self.pad_number(self.sign(n.is_sign_negative()), digits, false);
        }
        let prec = self.precision.unwrap_or(6);
        let formatted = match self.conversion {
            b'f' => format!("{n:.prec$}"),
            b'e' => normalize_exponent_sign(&format!("{n:.prec$e}")),
            b'E' => normalize_exponent_sign(&format!("{n:.prec$E}")),
            _ => format_g(n, prec.max(1), self.conversion == b'G'),
        };
        // The Lua comparison treats negative zero as nonnegative for the optional sign.
        let sign = if n >= 0.0 { self.sign(false) } else { "" };
        if sign.is_empty() && formatted.len() >= self.width {
            return formatted;
        }
        if sign.is_empty()
            && let Some(digits) = formatted.strip_prefix('-')
        {
            return self.pad_number("-", digits, true);
        }
        self.pad_number(sign, &formatted, true)
    }

    fn append_string(&self, bytes: &[u8], out: &mut Vec<u8>) {
        let len = bytes.len().min(self.precision.unwrap_or(usize::MAX));
        let padding = self.width.saturating_sub(len);
        let left_align = self.flags.contains(&b'-');
        if !left_align {
            out.resize(out.len() + padding, b' ');
        }
        out.extend_from_slice(&bytes[..len]);
        if left_align {
            out.resize(out.len() + padding, b' ');
        }
    }
}

/// Pads a number with sign/prefix, digits, and appropriate padding.
fn pad_number(sign: &str, digits: &str, width: usize, left_align: bool, pad_zero: bool) -> String {
    let total = sign.len() + digits.len();
    if total >= width {
        return format!("{sign}{digits}");
    }
    let padding = width - total;
    if left_align {
        format!("{sign}{digits}{:padding$}", "")
    } else if pad_zero {
        format!("{sign}{:0>padding$}{digits}", "")
    } else {
        format!("{:>padding$}{sign}{digits}", "")
    }
}

/// Normalizes the exponent in scientific notation strings to match C printf:
/// - Always includes a sign (`e+10` not `e10`)
/// - Pads to at least 2 digits (`e+05` not `e+5`)
fn normalize_exponent_sign(s: &str) -> String {
    if let Some(e_pos) = s.find(['e', 'E']) {
        let (before, exp_part) = s.split_at(e_pos);
        let e_char = &exp_part[..1];
        let exp_digits = &exp_part[1..];
        let (sign, digits) = if let Some(rest) = exp_digits.strip_prefix('-') {
            ("-", rest)
        } else if let Some(rest) = exp_digits.strip_prefix('+') {
            ("+", rest)
        } else {
            ("+", exp_digits)
        };
        // C printf pads exponent to at least 2 digits.
        if digits.len() < 2 {
            format!("{before}{e_char}{sign}0{digits}")
        } else {
            format!("{before}{e_char}{sign}{digits}")
        }
    } else {
        s.to_string()
    }
}

/// Format a finite float using %g/%G rules.
fn format_g(n: f64, prec: usize, upper: bool) -> String {
    if n == 0.0 {
        // Preserve negative zero.
        return if n.is_sign_negative() {
            "-0".to_string()
        } else {
            "0".to_string()
        };
    }

    // Use scientific notation to determine which format to use.
    let exp = n.abs().log10().floor() as i32;

    if exp < -4 || exp >= prec as i32 {
        // Use %e format, then strip trailing zeros.
        let e_prec = prec.saturating_sub(1);
        let formatted = if upper {
            format!("{n:.e_prec$E}")
        } else {
            format!("{n:.e_prec$e}")
        };
        strip_trailing_zeros_scientific(&formatted)
    } else {
        // Use %f format with adjusted precision, then strip trailing zeros.
        // prec = total significant digits, exp+1 = digits before decimal point.
        // When exp is negative, we need MORE fractional digits, not fewer.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let f_prec = (prec as i32 - (exp + 1)).max(0) as usize;
        let formatted = format!("{n:.f_prec$}");
        strip_trailing_zeros_fixed(&formatted)
    }
}

/// Strip trailing zeros from a fixed-point formatted number.
fn strip_trailing_zeros_fixed(s: &str) -> String {
    if s.contains('.') {
        let trimmed = s.trim_end_matches('0');
        let trimmed = trimmed.trim_end_matches('.');
        trimmed.to_string()
    } else {
        s.to_string()
    }
}

/// Strip trailing zeros from a scientific notation number.
/// Also normalizes the exponent to always include a sign (C printf compat).
fn strip_trailing_zeros_scientific(s: &str) -> String {
    if let Some(e_pos) = s.find(['e', 'E']) {
        let (mantissa, exp_part) = s.split_at(e_pos);
        let trimmed = strip_trailing_zeros_fixed(mantissa);
        normalize_exponent_sign(&format!("{trimmed}{exp_part}"))
    } else {
        s.to_string()
    }
}

// Pattern matching engine

/// Match state for pattern matching operations.
struct MatchState<'a> {
    /// Source string being searched.
    src: &'a [u8],
    /// Pattern string.
    pat: &'a [u8],
    /// Captures.
    captures: Vec<Capture>,
    /// Number of open (incomplete) captures.
    level: usize,
    /// Recursion depth counter for match_ function.
    depth: u32,
}

/// A pattern capture result.
#[derive(Clone, Copy)]
struct Capture {
    /// Start position in source string.
    start: usize,
    /// Length of capture. `CAP_UNFINISHED` = not yet closed,
    /// `CAP_POSITION` = position capture.
    len: CaptureLen,
}

#[derive(Clone, Copy)]
enum CaptureLen {
    Finished(usize),
    Unfinished,
    Position,
}

/// Maximum recursion depth for pattern matching.
const MAXCCALLS: u32 = 200;

enum Quantifier {
    Greedy,   // *
    Plus,     // +
    Lazy,     // -
    Optional, // ?
    None,
}

// Locale-aware character classification and case conversion.
// On native targets, these are libc functions that respect the current
// C locale (set via os.setlocale). On WASM, ASCII-only stubs are used.
// All declarations live in platform.rs.
use crate::platform::{
    isalnum, isalpha, iscntrl, isdigit, islower, ispunct, isspace, isupper, isxdigit, tolower,
    toupper,
};

/// Match a character against a character class letter.
/// Uses libc functions for locale-aware classification (matching PUC-Rio).
#[allow(unsafe_code)]
fn matchclass(ch: u8, class: u8) -> bool {
    let c = i32::from(ch);
    let lower_class = class.to_ascii_lowercase();
    // SAFETY: isalpha et al. are standard C functions that accept any int
    // value; unsigned char values (0-255) are always valid arguments.
    let result = match lower_class {
        b'a' => unsafe { isalpha(c) != 0 },
        b'c' => unsafe { iscntrl(c) != 0 },
        b'd' => unsafe { isdigit(c) != 0 },
        b'l' => unsafe { islower(c) != 0 },
        b'p' => unsafe { ispunct(c) != 0 },
        b's' => unsafe { isspace(c) != 0 },
        b'u' => unsafe { isupper(c) != 0 },
        b'w' => unsafe { isalnum(c) != 0 },
        b'x' => unsafe { isxdigit(c) != 0 },
        b'z' => ch == 0,         // PUC-Rio: case 'z': res = (c == 0)
        _ => return ch == class, // Literal match for non-class escapes.
    };
    // Uppercase class means complement.
    if class.is_ascii_uppercase() {
        !result
    } else {
        result
    }
}

impl<'a> MatchState<'a> {
    fn new(src: &'a [u8], pat: &'a [u8]) -> Self {
        Self {
            src,
            pat,
            captures: Vec::new(),
            level: 0,
            depth: 0,
        }
    }

    /// Main pattern matching function. Tries to match pattern starting at
    /// `pat_pos` against source starting at `src_pos`.
    ///
    /// Returns `Some(end_pos)` where end_pos is the position past the match
    /// in the source, or `None` if no match.
    fn match_(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        self.depth += 1;
        if self.depth > MAXCCALLS {
            return Err(crate::runtime_error("pattern too complex"));
        }
        let result = self.match_inner(src_pos, pat_pos);
        self.depth -= 1;
        result
    }

    fn match_inner(&mut self, mut src_pos: usize, mut pat_pos: usize) -> LuaResult<Option<usize>> {
        loop {
            if pat_pos >= self.pat.len() {
                return Ok(Some(src_pos));
            }

            match self.pat[pat_pos] {
                b'(' => {
                    if pat_pos + 1 < self.pat.len() && self.pat[pat_pos + 1] == b')' {
                        return self.match_position_capture(src_pos, pat_pos);
                    }
                    return self.match_open_capture(src_pos, pat_pos);
                }
                b')' => {
                    return self.match_close_capture(src_pos, pat_pos);
                }
                b'$' if pat_pos + 1 >= self.pat.len() => {
                    return Ok(if src_pos == self.src.len() {
                        Some(src_pos)
                    } else {
                        None
                    });
                }
                _ => {}
            }

            let (class_end, quantifier) = self.get_quantifier(pat_pos);

            match quantifier {
                Quantifier::Greedy => {
                    // '*' - match 0 or more, greedy.
                    return self.match_greedy(src_pos, pat_pos, class_end + 1);
                }
                Quantifier::Lazy => {
                    // '-' - match 0 or more, lazy.
                    return self.match_lazy(src_pos, pat_pos, class_end + 1);
                }
                Quantifier::Plus => {
                    // '+' - match 1 or more, greedy.
                    if src_pos < self.src.len() && self.singlematch(src_pos, pat_pos) {
                        return self.match_greedy(src_pos + 1, pat_pos, class_end + 1);
                    }
                    return Ok(None);
                }
                Quantifier::Optional => {
                    // '?' - match 0 or 1.
                    if src_pos < self.src.len()
                        && self.singlematch(src_pos, pat_pos)
                        && let Some(end) = self.match_(src_pos + 1, class_end + 1)?
                    {
                        return Ok(Some(end));
                    }
                    pat_pos = class_end + 1;
                }
                Quantifier::None => {
                    if pat_pos < self.pat.len()
                        && self.pat[pat_pos] == b'%'
                        && pat_pos + 1 < self.pat.len()
                    {
                        match self.pat[pat_pos + 1] {
                            b'b' => {
                                return self.match_balance(src_pos, pat_pos);
                            }
                            b'f' => {
                                return self.match_frontier(src_pos, pat_pos);
                            }
                            c if c.is_ascii_digit() => {
                                return self.match_backref(src_pos, pat_pos);
                            }
                            _ => {}
                        }
                    }

                    if src_pos < self.src.len() && self.singlematch(src_pos, pat_pos) {
                        src_pos += 1;
                        pat_pos = class_end;
                        continue;
                    }
                    return Ok(None);
                }
            }
        }
    }

    /// Greedy match: match as many as possible, then backtrack.
    fn match_greedy(
        &mut self,
        src_pos: usize,
        pat_class_start: usize,
        pat_rest: usize,
    ) -> LuaResult<Option<usize>> {
        let mut count = 0;
        while src_pos + count < self.src.len() && self.singlematch(src_pos + count, pat_class_start)
        {
            count += 1;
        }
        // Try from longest match down.
        while count >= 0_i64 as usize {
            if let Some(end) = self.match_(src_pos + count, pat_rest)? {
                return Ok(Some(end));
            }
            if count == 0 {
                break;
            }
            count -= 1;
        }
        Ok(None)
    }

    /// Lazy match: match as few as possible, grow.
    fn match_lazy(
        &mut self,
        src_pos: usize,
        pat_class_start: usize,
        pat_rest: usize,
    ) -> LuaResult<Option<usize>> {
        let mut count = 0;
        loop {
            if let Some(end) = self.match_(src_pos + count, pat_rest)? {
                return Ok(Some(end));
            }
            if src_pos + count < self.src.len()
                && self.singlematch(src_pos + count, pat_class_start)
            {
                count += 1;
            } else {
                return Ok(None);
            }
        }
    }

    /// Match a single character against the pattern class at `pat_pos`.
    fn singlematch(&self, src_pos: usize, pat_pos: usize) -> bool {
        if src_pos >= self.src.len() {
            return false;
        }
        let ch = self.src[src_pos];
        let p = self.pat[pat_pos];
        match p {
            b'.' => true, // Match any character.
            b'%' => {
                if pat_pos + 1 < self.pat.len() {
                    matchclass(ch, self.pat[pat_pos + 1])
                } else {
                    false
                }
            }
            b'[' => {
                let (matches, _end) = self.matchbracketclass(ch, pat_pos);
                matches
            }
            _ => ch == p,
        }
    }

    /// Match a character against a bracket class `[set]`.
    /// PUC-Rio: `matchbracketclass(c, p, ec)` where p points to `[` and ec to `]`.
    fn matchbracketclass(&self, ch: u8, pat_pos: usize) -> (bool, usize) {
        // Find the closing ']' first (class_end handles ] after [^ correctly).
        let class_end_pos = self.class_end(pat_pos);
        // ec is the position of ']', class_end returns one past it.
        let ec = class_end_pos - 1;

        let mut pos = pat_pos + 1; // Skip '['.
        let complement = pos < ec && self.pat[pos] == b'^';
        if complement {
            pos += 1;
        }

        // PUC-Rio: while (++p < ec) — pre-increment processes chars between
        // (the opening `[`/`^`) and `ec` (the closing `]`).
        let mut matched = false;
        while pos < ec {
            if self.pat[pos] == b'%' && pos + 1 < ec {
                pos += 1;
                if matchclass(ch, self.pat[pos]) {
                    matched = true;
                }
                pos += 1;
            } else if pos + 2 < ec && self.pat[pos + 1] == b'-' {
                if ch >= self.pat[pos] && ch <= self.pat[pos + 2] {
                    matched = true;
                }
                pos += 3;
            } else {
                if ch == self.pat[pos] {
                    matched = true;
                }
                pos += 1;
            }
        }

        (if complement { !matched } else { matched }, class_end_pos)
    }

    /// Returns the end position of the pattern class and what quantifier follows.
    fn get_quantifier(&self, pat_pos: usize) -> (usize, Quantifier) {
        let class_end = self.class_end(pat_pos);
        if class_end < self.pat.len() {
            match self.pat[class_end] {
                b'*' => (class_end, Quantifier::Greedy),
                b'+' => (class_end, Quantifier::Plus),
                b'-' => (class_end, Quantifier::Lazy),
                b'?' => (class_end, Quantifier::Optional),
                _ => (class_end, Quantifier::None),
            }
        } else {
            (class_end, Quantifier::None)
        }
    }

    /// Returns the position past the class pattern at `pat_pos`.
    fn class_end(&self, pat_pos: usize) -> usize {
        if pat_pos >= self.pat.len() {
            return pat_pos;
        }
        match self.pat[pat_pos] {
            b'%' => {
                if pat_pos + 1 < self.pat.len() {
                    pat_pos + 2
                } else {
                    pat_pos + 1
                }
            }
            b'[' => {
                let mut pos = pat_pos + 1;
                if pos < self.pat.len() && self.pat[pos] == b'^' {
                    pos += 1;
                }
                // PUC-Rio uses do { ... } while (*p != ']') which processes
                // at least one character before checking for ']'. This handles
                // `]` immediately after `[` or `[^` as a literal.
                loop {
                    if pos >= self.pat.len() {
                        return pos;
                    }
                    if self.pat[pos] == b'%' && pos + 1 < self.pat.len() {
                        pos += 1; // Skip escaped char in bracket.
                    }
                    pos += 1;
                    // Check for closing ']' AFTER processing the character.
                    if pos < self.pat.len() && self.pat[pos] == b']' {
                        return pos + 1;
                    }
                }
            }
            _ => pat_pos + 1,
        }
    }

    /// Opens a new capture group.
    fn match_open_capture(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        if self.captures.len() >= LUA_MAXCAPTURES {
            return Err(crate::runtime_error("too many captures"));
        }
        let cap_idx = self.captures.len();
        self.captures.push(Capture {
            start: src_pos,
            len: CaptureLen::Unfinished,
        });
        self.level += 1;

        let result = self.match_(src_pos, pat_pos + 1)?;
        if result.is_none() {
            // Backtrack: remove the capture.
            self.captures.truncate(cap_idx);
            self.level -= 1;
        }
        Ok(result)
    }

    /// Handles a position capture `()`.
    fn match_position_capture(
        &mut self,
        src_pos: usize,
        pat_pos: usize,
    ) -> LuaResult<Option<usize>> {
        if self.captures.len() >= LUA_MAXCAPTURES {
            return Err(crate::runtime_error("too many captures"));
        }
        let cap_idx = self.captures.len();
        self.captures.push(Capture {
            start: src_pos,
            len: CaptureLen::Position,
        });
        self.level += 1;

        let result = self.match_(src_pos, pat_pos + 2)?;
        if result.is_none() {
            self.captures.truncate(cap_idx);
            self.level -= 1;
        }
        Ok(result)
    }

    /// Closes the most recent open capture.
    fn match_close_capture(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        let cap_idx = self.find_open_capture()?;
        let start = self.captures[cap_idx].start;
        self.captures[cap_idx].len = CaptureLen::Finished(src_pos - start);
        self.level -= 1;

        let result = self.match_(src_pos, pat_pos + 1)?;
        if result.is_none() {
            // Backtrack: reopen.
            self.captures[cap_idx].len = CaptureLen::Unfinished;
            self.level += 1;
        }
        Ok(result)
    }

    /// Finds the most recent unfinished capture index.
    fn find_open_capture(&self) -> LuaResult<usize> {
        for i in (0..self.captures.len()).rev() {
            if matches!(self.captures[i].len, CaptureLen::Unfinished) {
                return Ok(i);
            }
        }
        Err(crate::runtime_error("invalid pattern capture"))
    }

    /// Match `%bxy`: balanced match for delimiters x and y.
    fn match_balance(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        if pat_pos + 3 >= self.pat.len() {
            return Err(crate::runtime_error("unbalanced pattern"));
        }
        let open = self.pat[pat_pos + 2];
        let close = self.pat[pat_pos + 3];

        if src_pos >= self.src.len() || self.src[src_pos] != open {
            return Ok(None);
        }

        let mut count = 1i32;
        let mut pos = src_pos + 1;
        while pos < self.src.len() {
            // PUC-Rio checks close first, so when open==close,
            // each occurrence decrements (matching nearest pair).
            if self.src[pos] == close {
                count -= 1;
                if count == 0 {
                    return self.match_(pos + 1, pat_pos + 4);
                }
            } else if self.src[pos] == open {
                count += 1;
            }
            pos += 1;
        }
        Ok(None)
    }

    /// Match `%f[set]`: frontier pattern.
    fn match_frontier(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        if pat_pos + 2 >= self.pat.len() || self.pat[pat_pos + 2] != b'[' {
            return Err(crate::runtime_error("missing '[' after '%f' in pattern"));
        }

        let prev = if src_pos > 0 {
            self.src[src_pos - 1]
        } else {
            b'\0'
        };
        let curr = if src_pos < self.src.len() {
            self.src[src_pos]
        } else {
            b'\0'
        };

        let (prev_matches, bracket_end) = self.matchbracketclass(prev, pat_pos + 2);
        let (curr_matches, _) = self.matchbracketclass(curr, pat_pos + 2);

        if !prev_matches && curr_matches {
            self.match_(src_pos, bracket_end)
        } else {
            Ok(None)
        }
    }

    /// Match `%N` back-reference (1-9).
    fn match_backref(&mut self, src_pos: usize, pat_pos: usize) -> LuaResult<Option<usize>> {
        // PUC-Rio's check_capture: l = digit - '1'; error if l < 0 || l >= level || unfinished
        let n = (self.pat[pat_pos + 1] - b'0') as usize;
        if n == 0 || n > self.captures.len() {
            return Err(crate::runtime_error("invalid capture index"));
        }
        let cap = self.captures[n - 1];
        let CaptureLen::Finished(len) = cap.len else {
            return Err(crate::runtime_error("invalid capture index"));
        };

        if src_pos + len > self.src.len() {
            return Ok(None);
        }
        if self.src[src_pos..src_pos + len] == self.src[cap.start..cap.start + len] {
            self.match_(src_pos + len, pat_pos + 2)
        } else {
            Ok(None)
        }
    }
}

/// `string.find(s, pattern [, init [, plain]])` -- Find first match.
///
/// Returns start and end indices (1-based) plus captures, or nil.
pub fn str_find(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.find", state, 2)?;
    let s = check_string(state, "string.find", 0)?;
    let pat = check_string(state, "string.find", 1)?;

    let plain_val = arg(state, 3);

    let init = opt_int(state, "string.find", 2, 1).map(|i| posrelat(i, s.len()))?;
    let init = (init.max(1) as usize).saturating_sub(1); // Convert to 0-based.
    let plain = checked_truthiness(state, plain_val, BOOLEAN_TEST, None)?;

    if plain {
        if let Some(pos) = find_plain(&s[init..], &pat) {
            let start = init + pos + 1; // 1-based.
            let end = start + pat.len() - 1;
            #[allow(clippy::cast_precision_loss)]
            {
                state.push(Val::Num(start as f64));
                state.push(Val::Num(end as f64));
            }
            Ok(2)
        } else {
            state.push_result(Val::Nil)
        }
    } else {
        let anchor = !pat.is_empty() && pat[0] == b'^';
        let pat_start = usize::from(anchor);
        let pattern = &pat[pat_start..];

        let mut pos = init;
        loop {
            let mut ms = MatchState::new(&s, pattern);
            if let Some(end_pos) = ms.match_(pos, 0)? {
                #[allow(clippy::cast_precision_loss)]
                {
                    state.push(Val::Num((pos + 1) as f64));
                    state.push(Val::Num(end_pos as f64));
                }
                let n_caps = push_captures(state, &ms, &s)?;
                return Ok(2 + n_caps);
            }
            pos += 1;
            if anchor || pos > s.len() {
                break;
            }
        }
        state.push_result(Val::Nil)
    }
}

/// Plain substring search.
fn find_plain(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Push captures from a match state onto the Lua stack.
fn push_captures(state: &mut LuaState, ms: &MatchState<'_>, src: &[u8]) -> LuaResult<u32> {
    let n = ms.captures.len();
    if n == 0 {
        return Ok(0);
    }

    state.ensure_stack(state.top + n);
    for cap in &ms.captures {
        match cap.len {
            CaptureLen::Position => {
                #[allow(clippy::cast_precision_loss)]
                state.push(Val::Num((cap.start + 1) as f64));
            }
            CaptureLen::Finished(len) => {
                let r = state.gc.intern_string(&src[cap.start..cap.start + len]);
                state.push(Val::Str(r));
            }
            CaptureLen::Unfinished => {
                return Err(crate::runtime_error("unfinished capture"));
            }
        }
    }
    Ok(n as u32)
}

/// `string.match(s, pattern [, init])` -- Extract captures from first match.
pub fn str_match(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.match", state, 2)?;
    let s = check_string(state, "string.match", 0)?;
    let pat = check_string(state, "string.match", 1)?;

    let init_raw = opt_int(state, "string.match", 2, 1)?;
    let init = posrelat(init_raw, s.len());
    let init = (init.max(1) as usize).saturating_sub(1);

    let anchor = !pat.is_empty() && pat[0] == b'^';
    let pat_start = usize::from(anchor);
    let pattern = &pat[pat_start..];

    let mut pos = init;
    loop {
        let mut ms = MatchState::new(&s, pattern);
        if let Some(end_pos) = ms.match_(pos, 0)? {
            if ms.captures.is_empty() {
                // No captures: return the whole match.
                let r = state.gc.intern_string(&s[pos..end_pos]);
                state.push(Val::Str(r));
                return Ok(1);
            }
            return push_captures(state, &ms, &s).map(|n| if n == 0 { 1 } else { n });
        }
        pos += 1;
        if anchor || pos > s.len() {
            break;
        }
    }
    state.push_result(Val::Nil)
}

/// `string.gmatch(s, pattern)` -- Returns an iterator for all matches.
///
/// We implement this by creating a Rust closure that holds state.
pub fn str_gmatch(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.gmatch", state, 2)?;
    let s_val = arg(state, 0);
    let pat_val = arg(state, 1);

    // Store the source string and pattern as upvalues, plus the current position.
    let closure = crate::vm::closure::Closure::Rust(crate::vm::closure::RustClosure {
        func: gmatch_aux,
        upvalues: vec![s_val, pat_val, Val::Num(0.0)],
        name: "gmatch_aux".to_string(),
        env: None,
        leaf: false,
    });
    let closure_ref = state.gc.alloc_closure(closure);
    state.push_result(Val::Function(closure_ref))
}

/// Iterator function for gmatch. Upvalues: [source_string, pattern, position].
fn gmatch_aux(state: &mut LuaState) -> LuaResult<u32> {
    let func_idx = state.call_stack[state.ci].func;
    let func_val = state.stack_get(func_idx);
    let Val::Function(closure_ref) = func_val else {
        return Ok(0);
    };

    let (s_val, pat_val, pos_val) = {
        let cl = state
            .gc
            .closures
            .get(closure_ref)
            .ok_or_else(|| crate::runtime_error("gmatch: invalid closure"))?;
        let upvalues = match cl {
            crate::vm::closure::Closure::Rust(rc) => &rc.upvalues,
            crate::vm::closure::Closure::Lua(_) => {
                return Ok(0);
            }
        };
        if upvalues.len() < 3 {
            return Ok(0);
        }
        (upvalues[0], upvalues[1], upvalues[2])
    };

    let s = match s_val {
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .map(|s| s.data().to_vec())
            .unwrap_or_default(),
        _ => return Ok(0),
    };
    let pat = match pat_val {
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .map(|s| s.data().to_vec())
            .unwrap_or_default(),
        _ => return Ok(0),
    };
    let Val::Num(pos_f) = pos_val else {
        return Ok(0);
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut pos = pos_f as usize;

    let anchor = !pat.is_empty() && pat[0] == b'^';
    let pat_start = usize::from(anchor);
    let pattern = &pat[pat_start..];

    while pos <= s.len() {
        let mut ms = MatchState::new(&s, pattern);
        if let Some(end_pos) = ms.match_(pos, 0)? {
            // Update position upvalue. Ensure we advance at least 1 char
            // for empty matches to avoid infinite loops.
            let new_pos = if end_pos == pos { end_pos + 1 } else { end_pos };

            if let Some(cl) = state.gc.closures.get_mut(closure_ref)
                && let crate::vm::closure::Closure::Rust(rc) = cl
            {
                #[allow(clippy::cast_precision_loss)]
                {
                    rc.upvalues[2] = Val::Num(new_pos as f64);
                }
            }

            if ms.captures.is_empty() {
                let r = state.gc.intern_string(&s[pos..end_pos]);
                state.push(Val::Str(r));
                return Ok(1);
            }
            return push_captures(state, &ms, &s);
        }
        pos += 1;
        if anchor {
            break;
        }
    }
    Ok(0)
}

/// `string.gsub(s, pattern, repl [, n])` -- Global substitution.
///
/// `repl` can be a string, table, or function.
pub fn str_gsub(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.gsub", state, 3)?;
    let s = check_string(state, "string.gsub", 0)?;
    let pat = check_string(state, "string.gsub", 1)?;
    let repl_val = arg(state, 2);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let max_replacements = opt_int(state, "string.gsub", 3, i64::MAX)?.max(0) as usize;

    let anchor = !pat.is_empty() && pat[0] == b'^';
    let pat_start = usize::from(anchor);
    let pattern = &pat[pat_start..];

    let mut result = Vec::new();
    let mut pos = 0usize;
    let mut count = 0usize;

    while count < max_replacements && pos <= s.len() {
        let mut ms = MatchState::new(&s, pattern);
        let match_result = ms.match_(pos, 0)?;

        if let Some(end_pos) = match_result {
            count += 1;

            let replacement = get_gsub_replacement(state, &ms, &s, pos, end_pos, repl_val)?;
            result.extend_from_slice(&replacement);

            // Advance past the match. For empty matches, advance by 1 char.
            if end_pos == pos {
                if pos < s.len() {
                    result.push(s[pos]);
                }
                pos += 1;
            } else {
                pos = end_pos;
            }
        } else {
            if pos < s.len() {
                result.push(s[pos]);
            }
            pos += 1;
        }

        if anchor {
            break;
        }
    }

    if pos <= s.len() {
        result.extend_from_slice(&s[pos..]);
    }

    let r = state.gc.intern_string(&result);
    state.push(Val::Str(r));
    #[allow(clippy::cast_precision_loss)]
    state.push(Val::Num(count as f64));
    Ok(2)
}

/// Gets the replacement string for a gsub match.
fn get_gsub_replacement(
    state: &mut LuaState,
    ms: &MatchState<'_>,
    src: &[u8],
    match_start: usize,
    match_end: usize,
    repl: Val,
) -> LuaResult<Vec<u8>> {
    match repl {
        Val::Str(r) => {
            // String replacement with capture references (%0-%9).
            let repl_bytes = state
                .gc
                .string_arena
                .get(r)
                .map(|s| s.data().to_vec())
                .unwrap_or_default();

            let mut result = Vec::new();
            let mut i = 0;
            while i < repl_bytes.len() {
                if repl_bytes[i] == b'%' && i + 1 < repl_bytes.len() {
                    let next = repl_bytes[i + 1];
                    if next.is_ascii_digit() {
                        let n = (next - b'0') as usize;
                        if n == 0 {
                            // %0 = whole match.
                            result.extend_from_slice(&src[match_start..match_end]);
                        } else {
                            // PUC-Rio push_onecapture: index = n-1
                            let cap_idx = n - 1;
                            if cap_idx >= ms.captures.len() {
                                // i >= level: if i == 0 (cap_idx == 0 && no captures),
                                // return whole match; otherwise error.
                                if cap_idx == 0 && ms.captures.is_empty() {
                                    result.extend_from_slice(&src[match_start..match_end]);
                                } else {
                                    return Err(crate::runtime_error(format!(
                                        "invalid capture index %{n}"
                                    )));
                                }
                            } else {
                                let cap = ms.captures[cap_idx];
                                match cap.len {
                                    CaptureLen::Finished(len) => {
                                        result.extend_from_slice(&src[cap.start..cap.start + len]);
                                    }
                                    CaptureLen::Position => {
                                        let pos_str = format!("{}", cap.start + 1);
                                        result.extend_from_slice(pos_str.as_bytes());
                                    }
                                    CaptureLen::Unfinished => {
                                        return Err(crate::runtime_error("unfinished capture"));
                                    }
                                }
                            }
                        }
                        i += 2;
                        continue;
                    } else if next == b'%' {
                        result.push(b'%');
                        i += 2;
                        continue;
                    }
                }
                result.push(repl_bytes[i]);
                i += 1;
            }
            Ok(result)
        }
        Val::Table(_) => {
            // Table replacement: look up first capture (or whole match) as key.
            // Uses gettable for __index metamethod support.
            let key = if ms.captures.is_empty() {
                let r = state.gc.intern_string(&src[match_start..match_end]);
                Val::Str(r)
            } else {
                get_capture_val(state, &ms.captures[0], src)?
            };
            let val = state.gettable(repl, key)?;
            Ok(val_to_replacement(state, val, src, match_start, match_end))
        }
        Val::Function(_) => {
            // Function replacement: call with captures (or whole match).
            let call_base = state.top;
            state.ensure_stack(call_base + LUA_MAXCAPTURES + 2);
            state.stack_set(call_base, repl);

            if ms.captures.is_empty() {
                let r = state.gc.intern_string(&src[match_start..match_end]);
                state.stack_set(call_base + 1, Val::Str(r));
                state.top = call_base + 2;
            } else {
                let mut n = 0;
                for cap in &ms.captures {
                    let val = get_capture_val(state, cap, src)?;
                    state.stack_set(call_base + 1 + n, val);
                    n += 1;
                }
                state.top = call_base + 1 + n;
            }

            state.call_function(call_base, 1)?;

            let result_val = state.stack_get(call_base);
            state.top = call_base;

            Ok(val_to_replacement(
                state,
                result_val,
                src,
                match_start,
                match_end,
            ))
        }
        _ => {
            // Non-string, non-table, non-function: use as-is.
            Ok(src[match_start..match_end].to_vec())
        }
    }
}

/// Convert a capture to a Val.
fn get_capture_val(state: &mut LuaState, cap: &Capture, src: &[u8]) -> LuaResult<Val> {
    match cap.len {
        CaptureLen::Position =>
        {
            #[allow(clippy::cast_precision_loss)]
            Ok(Val::Num((cap.start + 1) as f64))
        }
        CaptureLen::Finished(len) => {
            let r = state.gc.intern_string(&src[cap.start..cap.start + len]);
            Ok(Val::Str(r))
        }
        CaptureLen::Unfinished => Err(crate::runtime_error("unfinished capture")),
    }
}

/// Convert a replacement value to bytes. If nil/false, use the original match.
fn val_to_replacement(
    state: &LuaState,
    val: Val,
    src: &[u8],
    match_start: usize,
    match_end: usize,
) -> Vec<u8> {
    if val.is_nil() || val == Val::Bool(false) {
        return src[match_start..match_end].to_vec();
    }
    match val {
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .map(|s| s.data().to_vec())
            .unwrap_or_default(),
        _ => format!("{val}").into_bytes(),
    }
}

/// `string.dump(function)` -- Serializes a function to a binary string.
///
/// Stub: not yet implemented (requires bytecode serialization).
pub fn str_dump(state: &mut LuaState) -> LuaResult<u32> {
    check_args("string.dump", state, 1)?;

    let func_val = arg(state, 0);
    let Val::Function(closure_ref) = func_val else {
        return Err(bad_argument("string.dump", 1, "function expected"));
    };

    let proto = {
        let Some(closure) = state.gc.closures.get(closure_ref) else {
            return Err(crate::runtime_error("unable to dump given function"));
        };
        match closure {
            crate::vm::closure::Closure::Lua(lua_cl) => {
                crate::vm::proto::ProtoRef::clone(&lua_cl.proto)
            }
            crate::vm::closure::Closure::Rust(_) => {
                return Err(crate::runtime_error("unable to dump given function"));
            }
        }
    };

    // Dump with the string arena (patched Proto from a live closure).
    let bytes = crate::vm::dump::dump(&proto, Some(&state.gc.string_arena), false);

    let str_ref = state.gc.intern_string(&bytes);
    state.push_result(Val::Str(str_ref))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{decode_bytes, decode_string, set_args, string_val};

    use crate::vm::table::Table;

    fn bytes_val(state: &mut LuaState, value: &[u8]) -> Val {
        Val::Str(state.gc.intern_string(value))
    }

    fn runtime_message(err: LuaError) -> String {
        match err {
            LuaError::Runtime(err) => err.message,
            other => panic!("expected runtime error, got {other:?}"),
        }
    }

    #[test]
    fn sub_and_rep_handle_boundaries_and_size_limit() {
        let mut state = LuaState::new();

        let abcdef = string_val(&mut state, "abcdef");
        let sub_args = [abcdef, Val::Num(-2.0), Val::Num(-1.0)];
        set_args(&mut state, &sub_args);
        let result_start = state.top;
        assert_eq!(str_sub(&mut state).expect("string.sub failed"), 1);
        assert_eq!(decode_string(&state, state.stack_get(result_start)), "ef");

        let empty_args = [abcdef, Val::Num(10.0), Val::Num(20.0)];
        set_args(&mut state, &empty_args);
        let result_start = state.top;
        assert_eq!(str_sub(&mut state).expect("string.sub failed"), 1);
        assert_eq!(decode_string(&state, state.stack_get(result_start)), "");

        let x = string_val(&mut state, "x");
        let rep_args = [x, Val::Num((MAX_STRING_SIZE as f64) + 1.0)];
        set_args(&mut state, &rep_args);
        let err = str_rep(&mut state).expect_err("string.rep should fail on overflow");
        assert_eq!(runtime_message(err), "string length overflow");
    }

    #[test]
    fn format_handles_q_escaping_and_raw_byte_precision() {
        let mut state = LuaState::new();

        let q_format = string_val(&mut state, "%q");
        let q_value = bytes_val(&mut state, b"a\0\r\n\"\\");
        let q_args = [q_format, q_value];
        set_args(&mut state, &q_args);
        let result_start = state.top;
        assert_eq!(str_format(&mut state).expect("string.format failed"), 1);
        assert_eq!(
            decode_bytes(&state, state.stack_get(result_start)),
            b"\"a\\000\\r\\\n\\\"\\\\\""
        );

        let s_format = string_val(&mut state, "%.2s");
        let s_value = bytes_val(&mut state, &[0xed, 0xa0, 0x80]);
        let s_args = [s_format, s_value];
        set_args(&mut state, &s_args);
        let result_start = state.top;
        assert_eq!(str_format(&mut state).expect("string.format failed"), 1);
        assert_eq!(
            decode_bytes(&state, state.stack_get(result_start)),
            vec![0xed, 0xa0]
        );
    }

    #[test]
    fn find_plain_empty_pattern_returns_empty_range_from_init() {
        let mut state = LuaState::new();

        let haystack = string_val(&mut state, "abc");
        let needle = string_val(&mut state, "");
        let args = [haystack, needle, Val::Num(3.0), Val::Bool(true)];
        set_args(&mut state, &args);
        let result_start = state.top;
        assert_eq!(str_find(&mut state).expect("string.find failed"), 2);
        assert_eq!(state.stack_get(result_start), Val::Num(3.0));
        assert_eq!(state.stack_get(result_start + 1), Val::Num(2.0));
    }

    #[test]
    fn match_supports_frontier_and_backreference_patterns() {
        let mut state = LuaState::new();

        let frontier_source = string_val(&mut state, "!foo bar");
        let frontier_pattern = string_val(&mut state, "%f[%a]foo");
        let frontier_args = [frontier_source, frontier_pattern];
        set_args(&mut state, &frontier_args);
        let result_start = state.top;
        assert_eq!(str_match(&mut state).expect("string.match failed"), 1);
        assert_eq!(decode_string(&state, state.stack_get(result_start)), "foo");

        let backref_source = string_val(&mut state, "one one");
        let backref_pattern = string_val(&mut state, "(%a+)%s+%1");
        let backref_args = [backref_source, backref_pattern];
        set_args(&mut state, &backref_args);
        let result_start = state.top;
        assert_eq!(str_match(&mut state).expect("string.match failed"), 1);
        assert_eq!(decode_string(&state, state.stack_get(result_start)), "one");
    }

    #[test]
    fn gsub_advances_through_empty_matches_with_position_captures() {
        let mut state = LuaState::new();

        let source = string_val(&mut state, "ab");
        let pattern = string_val(&mut state, "()");
        let replacement = string_val(&mut state, "<%1>");
        let args = [source, pattern, replacement];
        set_args(&mut state, &args);
        let result_start = state.top;
        assert_eq!(str_gsub(&mut state).expect("string.gsub failed"), 2);
        assert_eq!(
            decode_string(&state, state.stack_get(result_start)),
            "<1>a<2>b<3>"
        );
        assert_eq!(state.stack_get(result_start + 1), Val::Num(3.0));
    }

    #[test]
    fn gsub_table_replacement_uses_falsey_fallback_to_original_match() {
        let mut state = LuaState::new();
        let replacements = state.gc.alloc_table(Table::new());
        let cat = string_val(&mut state, "cat");
        let dog = string_val(&mut state, "dog");
        let wolf = string_val(&mut state, "wolf");
        {
            let table = state
                .gc
                .tables
                .get_mut(replacements)
                .expect("missing table");
            table
                .raw_set(cat, Val::Bool(false), &state.gc.string_arena)
                .expect("raw_set failed");
            table
                .raw_set(dog, wolf, &state.gc.string_arena)
                .expect("raw_set failed");
        }

        let source = string_val(&mut state, "cat dog");
        let pattern = string_val(&mut state, "(%a+)");
        let args = [source, pattern, Val::Table(replacements)];
        set_args(&mut state, &args);
        let result_start = state.top;
        assert_eq!(str_gsub(&mut state).expect("string.gsub failed"), 2);
        assert_eq!(
            decode_string(&state, state.stack_get(result_start)),
            "cat wolf"
        );
        assert_eq!(state.stack_get(result_start + 1), Val::Num(2.0));
    }

    #[test]
    fn gsub_rejects_invalid_capture_references() {
        let mut state = LuaState::new();

        let source = string_val(&mut state, "abc");
        let pattern = string_val(&mut state, "a");
        let replacement = string_val(&mut state, "%2");
        let args = [source, pattern, replacement];
        set_args(&mut state, &args);
        let err = str_gsub(&mut state).expect_err("string.gsub should reject %2");
        assert_eq!(runtime_message(err), "invalid capture index %2");
    }
}
