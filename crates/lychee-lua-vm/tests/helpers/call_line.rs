//! Call-site line attribution for Lua 5.1 call syntax forms.
//!
//! PUC-Rio `lparser.c` records `funcargs` line at entry and applies it to
//! `OP_CALL` with `luaK_fixline`, so the call line is the opening token of
//! the argument list, not the start of the function expression.

use super::run_rilua;

fn current_line(source: &str) -> String {
    let (stdout, stderr, code) = run_rilua(source);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    stdout.trim().to_owned()
}

#[test]
fn multiline_iife_currentline_is_call_paren_line() {
    let stdout = current_line(
        r#"local line = (function()
  return debug.getinfo(2, "l").currentline
end
)()
print(line)"#,
    );
    assert_eq!(stdout, "4");
}

#[test]
fn multiline_iife_traceback_reports_call_line() {
    let (_, stderr, code) = run_rilua(
        r#"(function()
  error("x")
end
)()"#,
    );
    assert_ne!(code, 0);
    assert!(stderr.contains(":4: in main chunk"), "got: {stderr}");
}

#[test]
fn multiline_args_currentline_is_opening_paren_line() {
    let stdout = current_line(
        r#"local probe = function(a, b)
  return debug.getinfo(2, "l").currentline
end
local line = (probe
)(
  1,
  2
)
print(line)"#,
    );
    assert_eq!(stdout, "5");
}

#[test]
fn table_constructor_call_currentline_is_opening_brace_line() {
    let stdout = current_line(
        r#"local probe = function(t)
  return debug.getinfo(2, "l").currentline
end
local line = (probe)
{
  value = 1
}
print(line)"#,
    );
    assert_eq!(stdout, "5");
}

#[test]
fn string_call_currentline_is_string_line() {
    let stdout = current_line(
        r#"local probe = function(s)
  return debug.getinfo(2, "l").currentline
end
local line = (probe)
"hello"
print(line)"#,
    );
    assert_eq!(stdout, "5");
}

#[test]
fn method_call_currentline_is_argument_list_line() {
    let stdout = current_line(
        r#"local obj = {
  probe = function(self, value)
    return debug.getinfo(2, "l").currentline
  end,
}
local line = (obj
):probe(
  1
)
print(line)"#,
    );
    assert_eq!(stdout, "7");
}
