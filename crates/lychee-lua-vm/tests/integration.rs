//! End-to-end tests for the embedded Lua compiler and VM.

#![allow(clippy::expect_used)]

#[macro_use]
#[path = "helpers/cases.rs"]
mod cases;

#[path = "helpers/chunk.rs"]
mod chunk;
use chunk::run_chunk as run_rilua;

#[path = "helpers/call_line.rs"]
mod call_line;

#[path = "helpers/compiler_nil_initialization.rs"]
mod compiler_nil_initialization;

#[path = "helpers/closure_taint.rs"]
mod closure_taint;

#[path = "helpers/secret_kind.rs"]
mod secret_kind;

#[path = "helpers/execution_watchdog.rs"]
mod execution_watchdog;

#[path = "helpers/secret_access.rs"]
mod secret_access;

#[path = "helpers/host_secret_transform.rs"]
mod host_secret_transform;

#[path = "helpers/secret_string_formatting.rs"]
mod secret_string_formatting;

#[path = "helpers/table_security.rs"]
mod table_security;
#[path = "helpers/table_security_stdlib.rs"]
mod table_security_stdlib;

#[path = "helpers/table_security_vm.rs"]
mod table_security_vm;

fn output(source: &str) -> String {
    let (stdout, stderr, code) = run_rilua(source);
    assert_eq!(code, 0, "{stderr}");
    stdout
}

fn failure(source: &str) -> String {
    let (_, stderr, code) = run_rilua(source);
    assert_ne!(code, 0);
    stderr
}

fn expect_output(source: &str, expected: &str) {
    assert_eq!(output(source), expected);
}

fn expect_trimmed(source: &str, expected: &str) {
    assert_eq!(output(source).trim(), expected);
}

fn expect_failure_contains(source: &str, expected: &str) {
    let stderr = failure(source);
    assert!(stderr.contains(expected), "{stderr}");
}

fn expect_output_contains(source: &str, expected: &str) {
    let stdout = output(source);
    assert!(stdout.contains(expected), "{stdout}");
}

fn expect_error_output(source: &str, prefix: &str, fragment: &str) {
    let stdout = output(source);
    assert!(stdout.starts_with(prefix), "{stdout}");
    assert!(stdout.contains(fragment), "{stdout}");
}

// print tests

test_cases! { expect_output;
    print_number => "print(42)", "42\n";
    print_string => "print(\"hello\")", "hello\n";
    lua51_unknown_short_string_escapes_execute => r#"
        local pattern = "([^\.]*)\.([^\.]*)\.([^\.]*)"
        assert(pattern == "([^.]*).([^.]*).([^.]*)")
        local _, _, major, minor, patch = string.find("1.2.3", pattern)
        assert(major == "1" and minor == "2" and patch == "3")
        assert('\s+\z \?' == 's+z ?')
        assert("\65\066\x43\u0044" == "ABCD")
        print(pattern)
        "#, "([^.]*).([^.]*).([^.]*)\n";
    print_multiple => "print(1, 2, 3)", "1\t2\t3\n";
    print_nil => "print(nil)", "nil\n";
    print_bool => "print(true, false)", "true\tfalse\n";
    print_no_args => "print()", "\n";
    named_arg_parameter_in_vararg_function_keeps_parameter_binding => r##"
        local function check(arg, argIndex, ...)
            print(arg, argIndex, select("#", ...), select(1, ...))
        end
        check("value", 7, "function")
        "##, "value\t7\t1\tfunction\n";

    // Variable and expression tests
    variable_assignment => "x = 42 print(x)", "42\n";
    arithmetic_print => "print(1 + 2)", "3\n";
    string_variable => "x = \"world\" print(\"hello\", x)", "hello\tworld\n";
    multiple_assignments => "a = 1 b = 2 print(a + b)", "3\n";
    print_negative_number => "print(-5)", "-5\n";
    print_float => "print(3.14)", "3.14\n";
}

// Error handling tests

#[test]
fn syntax_error() {
    let stderr = failure("if then");
    assert!(!stderr.is_empty(), "syntax error should produce stderr");
}

// Stdlib functions

test_cases! { expect_output;
    type_function =>
        "print(type(1), type('s'), type(nil), type(true), type({}), type(print))", "number\tstring\tnil\tboolean\ttable\tfunction\n";
    tostring_function => "print(tostring(42), tostring(nil), tostring(true))", "42\tnil\ttrue\n";
    tonumber_function => "print(tonumber('42'), tonumber('ff', 16))", "42\t255\n";
    assert_function_success => "print(assert(42, 'msg'))", "42\tmsg\n";
}

test_cases! { expect_failure_contains;
    assert_function_failure => "assert(false, 'test failed')", "test failed";
    error_function => "error('boom')", "boom";
}

test_cases! { expect_output;
    pcall_success => "print(pcall(function() return 1, 2, 3 end))", "true\t1\t2\t3\n";
}

test_cases! { expect_error_output;
    pcall_error => "print(pcall(function() error('boom') end))", "false\t", "boom";
    xpcall_with_handler =>
        "print(xpcall(function() error('boom') end, function(e) return 'caught: ' .. e end))", "false\t", "caught:";
}

test_cases! { expect_output;
    select_count => "print(select('#', 1, 2, 3))", "3\n";
    select_range => "print(select(2, 'a', 'b', 'c'))", "b\tc\n";
    unpack_function => "print(unpack({10, 20, 30}))", "10\t20\t30\n";
    rawget_rawset_rawequal =>
        "local t = {}; rawset(t, 'x', 42); print(rawget(t, 'x'), rawequal(1, 1), rawequal(1, 2))", "42\ttrue\tfalse\n";

    // Metamethods
    metamethod_add => "local t = setmetatable({}, {__add = function(a,b) return 42 end}); print(t + 1)", "42\n";
    metamethod_index_function =>
        "local t = setmetatable({}, {__index = function(t,k) return k end}); print(t.hello)", "hello\n";
    metamethod_index_table => "local base = {x = 10}; local t = setmetatable({}, {__index = base}); print(t.x)", "10\n";
    metamethod_newindex =>
        "local log = {}; local t = setmetatable({}, {__newindex = function(t,k,v) log[k] = v end}); t.x = 42; print(rawget(t, 'x'), log.x)", "nil\t42\n";
    plain_table_new_slot_assignment_rawsets_without_metatable =>
        "local t = {}; t.x = 42; print(rawget(t, 'x'))", "42\n";
    metamethod_call =>
        "local t = setmetatable({}, {__call = function(self, a, b) return a + b end}); print(t(3, 4))", "7\n";
    metamethod_tostring =>
        "local t = setmetatable({}, {__tostring = function(self) return 'mytable' end}); print(tostring(t))", "mytable\n";
    // In Lua 5.1.1, __len is NOT called for tables (only for userdata).
    // Tables always use raw length.
    // Raw length, not 99.
    metamethod_len_table_ignores =>
        "local t = setmetatable({1, 2, 3}, {__len = function(self) return 99 end}); print(#t)", "3\n";
    metamethod_unm =>
        "local t = setmetatable({}, {__unm = function(self) return 'negated' end}); print(-t)", "negated\n";
    metamethod_concat =>
        "local t = setmetatable({}, {__concat = function(a,b) return 'joined' end}); print(t .. 'x')", "joined\n";
    // a == b uses shared __eq, returns true. a == {} has no shared __eq, returns false.
    metamethod_eq =>
        "local mt = {__eq = function(a,b) return true end}; local a = setmetatable({}, mt); local b = setmetatable({}, mt); print(a == b, a == {})", "true\tfalse\n";
    metamethod_lt_le =>
        "local mt = {__lt = function(a,b) return true end, __le = function(a,b) return true end}; local a = setmetatable({}, mt); local b = setmetatable({}, mt); print(a < b, a <= b)", "true\ttrue\n";
    setmetatable_getmetatable =>
        "local mt = {}; local t = setmetatable({}, mt); print(getmetatable(t) == mt)", "true\n";
    metatable_protection =>
        "local t = setmetatable({}, {__metatable = 'protected'}); print(getmetatable(t)); print(pcall(setmetatable, t, {}))", "protected\nfalse\tcannot change a protected metatable\n";
}

test_cases! { expect_error_output;
    pcall_nested =>
        "print(pcall(function() return pcall(function() error('inner') end) end))", "true\tfalse\t", "inner";
}

// Globals, iterators, loading, environments

test_cases! { expect_output;
    version_global => "print(_VERSION)", "Lua 5.1\n";
    g_global_is_table => "print(type(_G))", "table\n";
    g_self_referential => "print(_G == _G)", "true\n";
    g_contains_print => "print(_G.print == print)", "true\n";
    next_basic => "local k, v = next({a=1}) print(k, v)", "a\t1\n";
    next_nil_at_end => "local t = {a=1} local k = next(t) print(next(t, k))", "nil\n";
    next_empty_table => "print(next({}))", "nil\n";
}

#[test]
fn next_visits_table_inserted_sequence_in_index_order() {
    let code_str = r#"
local t = {}
table.insert(t, "general")
table.insert(t, "profiles")
table.insert(t, "plugins")
local out = {}
for _, value in next, t do
  table.insert(out, value)
end
print(table.concat(out, ","))
"#;
    let (stdout, stderr, code) = run_rilua(code_str);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "general,profiles,plugins\n");
}

test_cases! { expect_output;
    pairs_iteration => "local sum = 0; for k, v in pairs({a=1, b=2, c=3}) do sum = sum + v end; print(sum)", "6\n";
    ipairs_basic => "for i, v in ipairs({10, 20, 30}) do print(i, v) end", "1\t10\n2\t20\n3\t30\n";
    ipairs_stops_at_nil =>
        "local t = {1, 2, nil, 4}; local count = 0; for i, v in ipairs(t) do count = count + 1 end; print(count)", "2\n";
    loadstring_success => "local f = loadstring('return 1+2') print(f())", "3\n";
    loadstring_error => "local f, err = loadstring('if then') print(f, type(err))", "nil\tstring\n";
}

#[test]
fn loadstring_with_name() {
    let stdout = output(
        "local f, err = loadstring('error(\"test\")', 'mychunk') local ok, msg = pcall(f) print(msg)",
    );
    assert!(stdout.contains("mychunk"));
    assert!(stdout.contains("test"));
}

test_cases! { expect_output;
    loadstring_returns_function => "local f = loadstring('return 42') print(type(f), f())", "function\t42\n";
}

test_cases! { expect_output_contains;
    // Bug #22: loadstring("break label") should report "no loop to break"
    // with source formatted as [string "..."].
    loadstring_break_outside_loop =>
        "local f, err = loadstring('break label') print(err)", "[string \"break label\"]:1: no loop to break near 'label'";
}

test_cases! { expect_output;
    collectgarbage_count => "print(type(collectgarbage('count')))", "number\n";
    collectgarbage_collect => "collectgarbage() print('ok')", "ok\n";
}

#[test]
fn collectgarbage_step() {
    // step(0) does not complete a full cycle in one step (returns false).
    // This matches PUC-Rio: the budget (GCSTEPSIZE/100 * stepmul = 2000) is
    // not enough to propagate through the main thread + global table + all
    // stdlib tables in a single luaC_step call.
    let (stdout, _, code) = run_rilua("print(collectgarbage('step', 0))");
    assert_eq!(code, 0);
    assert_eq!(stdout, "false\n");

    // A larger step argument completes the cycle: step(1000) returns true.
    let (stdout, _, code) = run_rilua("print(collectgarbage('step', 1000))");
    assert_eq!(code, 0);
    assert_eq!(stdout, "true\n");
}

test_cases! { expect_output;
    getfenv_level_zero => "print(getfenv(0) == _G)", "true\n";
    setfenv_level_zero => "local env = setmetatable({print=print}, {__index=_G}) setfenv(0, env) print('ok')", "ok\n";
    setfenv_function => "local f = function() return x end local env = {x = 42} setfenv(f, env) print(f())", "42\n";
    getfenv_returns_table => "print(type(getfenv(1)))", "table\n";
    newproxy_basic => "local p = newproxy() print(type(p))", "userdata\n";
    newproxy_false => "local p = newproxy(false) print(type(p))", "userdata\n";
    newproxy_with_metatable => "local p = newproxy(true) print(type(getmetatable(p)))", "table\n";
    newproxy_tostring_metamethod => "local p = newproxy(true) \
         local mt = getmetatable(p) \
         mt.__tostring = function() return 'proxy!' end \
         print(tostring(p))", "proxy!\n";
    newproxy_index_metamethod => "local p = newproxy(true) \
         local mt = getmetatable(p) \
         mt.__index = function(_, k) return k .. '!' end \
         print(p.hello)", "hello!\n";
    newproxy_shared_metatable => "local p1 = newproxy(true) \
         getmetatable(p1).__index = function(_, k) return 42 end \
         local p2 = newproxy(p1) \
         print(p2.x)", "42\n";
    newproxy_type_is_userdata => "print(type(newproxy())) \
         print(type(newproxy(true))) \
         print(type(newproxy(false)))", "userdata\nuserdata\nuserdata\n";
    load_function =>
        "local i = 0 local chunks = {'ret', 'urn ', '42'} local f = load(function() i = i + 1 return chunks[i] end) print(f())", "42\n";
    // Character-at-a-time reader with global assignment (based on calls.lua).
    // Tests that streaming works for multi-statement code with upvalues.
    load_function_streaming_char_at_a_time => r#"
        x = "x = 10 + 23; local a = function () x = 'hi' end; return 'done'"
        local i = 0
        function read1(x)
          return function ()
            collectgarbage()
            i = i + 1
            return string.sub(x, i, i)
          end
        end
        local a = assert(load(read1(x), "modname"))
        assert(a() == "done" and _G.x == 33)
        assert(debug.getinfo(a).source == "modname")
        print("ok")
        "#, "ok\n";
    // PUC-Rio calls.lua line 250: reader is called lazily, so a syntax
    // error at character 2 means i == 2, not the full string length.
    load_function_streaming_syntax_error_stops_early => r#"
        local i = 0
        function read1(x)
          return function ()
            collectgarbage()
            i = i + 1
            return string.sub(x, i, i)
          end
        end
        local a, b = load(read1("*a = 123"))
        assert(not a and type(b) == "string" and i == 2)
        print("ok")
        "#, "ok\n";
    // PUC-Rio calls.lua line 252: reader that errors should return nil + message.
    load_function_reader_error_propagates => r#"
        local a, b = load(function () error("hhi") end)
        assert(not a and string.find(b, "hhi"))
        print("ok")
        "#, "ok\n";
    // PUC-Rio calls.lua line 266: nested function definitions via streaming reader.
    load_function_streaming_nested_functions => r#"
        local i = 0
        function read1(x)
          return function ()
            collectgarbage()
            i = i + 1
            return string.sub(x, i, i)
          end
        end
        local x = [[
          return function (x)
            return function (y)
             return function (z)
               return x+y+z
             end
           end
          end
        ]]
        local a = assert(load(read1(x)))
        assert(a()(2)(3)(10) == 15)
        print("ok")
        "#, "ok\n";
    // Reader that returns nil immediately should produce an empty chunk.
    load_function_empty_reader => "local f = load(function() return nil end) print(type(f))", "function\n";

    // string library tests
    string_len => "print(string.len('hello'))", "5\n";
    string_len_empty => "print(string.len(''))", "0\n";
    string_byte_single => "print(string.byte('A'))", "65\n";
    string_byte_range => "print(string.byte('abc', 1, 3))", "97\t98\t99\n";
    string_char => "print(string.char(72, 101))", "He\n";
    string_sub => "print(string.sub('hello', 2, 4))", "ell\n";
    string_sub_negative => "print(string.sub('hello', -3))", "llo\n";
    string_rep => "print(string.rep('ab', 3))", "ababab\n";
    string_rep_zero => "print(string.rep('ab', 0))", "\n";
    string_reverse => "print(string.reverse('hello'))", "olleh\n";
    string_lower => "print(string.lower('Hello World'))", "hello world\n";
    string_upper => "print(string.upper('Hello World'))", "HELLO WORLD\n";
    string_format_basic => "print(string.format('%d %s', 42, 'hi'))", "42 hi\n";
    string_format_hex => "print(string.format('%x', 255))", "ff\n";
    string_format_float => "print(string.format('%f', 3.14))", "3.140000\n";
    string_format_quoted => r#"print(string.format('%q', 'hello "world"'))"#, "\"hello \\\"world\\\"\"\n";
    string_format_percent => "print(string.format('100%%'))", "100%\n";
    string_find_plain => "print(string.find('hello world', 'world'))", "7\t11\n";
    string_find_pattern => "print(string.find('hello123', '%d+'))", "6\t8\n";
    string_find_not_found => "print(string.find('hello', 'xyz'))", "nil\n";
    string_match_captures => "print(string.match('2024-01-15', '(%d+)-(%d+)-(%d+)'))", "2024\t01\t15\n";
    string_match_no_capture => "print(string.match('hello', '%a+'))", "hello\n";
    string_gmatch_iteration =>
        "local t = {} for w in string.gmatch('hello world foo', '%a+') do t[#t+1] = w end print(t[1], t[2], t[3])", "hello\tworld\tfoo\n";
    string_gsub_basic => "print(string.gsub('hello', 'l', 'L'))", "heLLo\t2\n";
    string_gsub_with_limit => "print(string.gsub('hello', 'l', 'L', 1))", "heLlo\t1\n";
    string_gsub_pattern => "print(string.gsub('abc123', '%d', '*'))", "abc***\t3\n";
    string_method_upper => "print(('hello'):upper())", "HELLO\n";
    string_method_len => "print(('abc'):len())", "3\n";
    string_method_sub => "print(('hello'):sub(1, 3))", "hel\n";
    string_method_rep => "print(('ab'):rep(3))", "ababab\n";
    string_method_reverse => "print(('hello'):reverse())", "olleh\n";
    string_method_find => "print(('hello world'):find('world'))", "7\t11\n";
    string_method_format => "print(string.format('%s=%d', 'x', 10))", "x=10\n";
    string_method_gsub => "print(('aaa'):gsub('a', 'b'))", "bbb\t3\n";
    string_method_byte => "print(('ABC'):byte(1, 3))", "65\t66\t67\n";
    string_method_lower => "print(('HELLO'):lower())", "hello\n";
    string_find_with_captures => "print(string.find('hello world', '(w%a+)'))", "7\t11\tworld\n";
    string_format_g => "print(string.format('%g', 100000))", "100000\n";
    string_format_g_scientific => "print(string.format('%g', 1e10))", "1e+10\n";
    string_gsub_function_replacement =>
        "print(string.gsub('abc', '%a', function(c) return string.upper(c) end))", "ABC\t3\n";
    string_gsub_table_replacement => "local t = {a='A', b='B'} print(string.gsub('aXb', '%a', t))", "AXB\t3\n";
    string_find_anchor => "print(string.find('hello', '^hel'))", "1\t3\n";
    string_find_anchor_no_match => "print(string.find('hello', '^llo'))", "nil\n";
    string_match_empty_capture => "print(string.match('hello', '()h'))", "1\n";
    string_global_type => "print(type(string))", "table\n";
    string_global_has_functions => "print(type(string.len), type(string.format))", "function\tfunction\n";

    // table library tests
    table_global_type => "print(type(table))", "table\n";
    table_global_has_functions =>
        "print(type(table.concat), type(table.insert), type(table.sort))", "function\tfunction\tfunction\n";

    // -- table.concat --
    table_concat_basic => "print(table.concat({1, 2, 3}, ', '))", "1, 2, 3\n";
    table_concat_strings => "print(table.concat({'a', 'b', 'c'}))", "abc\n";
    table_concat_default_sep => "print(table.concat({'x', 'y', 'z'}))", "xyz\n";
    table_concat_range => "print(table.concat({'a', 'b', 'c', 'd'}, '-', 2, 3))", "b-c\n";
    table_concat_empty => "print(table.concat({}, ', '))", "\n";
    table_concat_single => "print(table.concat({'only'}, ', '))", "only\n";
    table_concat_numbers => "print(table.concat({10, 20, 30}, '+'))", "10+20+30\n";
}

test_cases! { expect_failure_contains;
    table_concat_error_non_string => "table.concat({1, true, 3}, ', ')", "table contains non-strings";
}

// -- table.insert --

test_cases! { expect_output;
    table_insert_append => "local t = {1, 2, 3}; table.insert(t, 4); print(t[1], t[2], t[3], t[4])", "1\t2\t3\t4\n";
    table_insert_at_position =>
        "local t = {1, 2, 3}; table.insert(t, 2, 99); print(t[1], t[2], t[3], t[4])", "1\t99\t2\t3\n";
    table_insert_at_start =>
        "local t = {1, 2, 3}; table.insert(t, 1, 0); print(t[1], t[2], t[3], t[4])", "0\t1\t2\t3\n";
}

test_cases! { expect_failure_contains;
    table_insert_wrong_args => "table.insert({})", "wrong number of arguments to 'insert'";
}

// -- table.remove --

test_cases! { expect_output;
    table_remove_last => "local t = {1, 2, 3}; local v = table.remove(t); print(v, #t, t[1], t[2])", "3\t2\t1\t2\n";
    table_remove_at_position =>
        "local t = {1, 2, 3}; local v = table.remove(t, 2); print(v, #t, t[1], t[2])", "2\t2\t1\t3\n";
    // table.remove on empty table returns nothing.
    table_remove_empty => "local t = {}; print(table.remove(t))", "\n";
    table_remove_return_value => "local t = {'a', 'b', 'c'}; print(table.remove(t, 1))", "a\n";

    // -- table.sort --
    table_sort_numbers =>
        "local t = {3, 1, 4, 1, 5, 9, 2, 6}; table.sort(t); print(table.concat(t, ', '))", "1, 1, 2, 3, 4, 5, 6, 9\n";
    table_sort_strings =>
        "local t = {'banana', 'apple', 'cherry'}; table.sort(t); print(table.concat(t, ', '))", "apple, banana, cherry\n";
    table_sort_custom_comparator =>
        "local t = {3, 1, 4, 1, 5}; table.sort(t, function(a, b) return a > b end); print(table.concat(t, ', '))", "5, 4, 3, 1, 1\n";
    table_sort_custom_comparator_grouped_duplicates => r#"
        local t = {29, 11, 24, 14, 20, 33, 12, 22, 31, 13}
        table.sort(t, function(a, b)
            local am = a % 10
            local bm = b % 10
            if am == bm then
                return a < b
            end
            return am < bm
        end)
        print(table.concat(t, ", "))
        "#, "20, 11, 31, 12, 22, 13, 33, 14, 24, 29\n";
    table_sort_empty => "local t = {}; table.sort(t); print(#t)", "0\n";
    table_sort_single => "local t = {42}; table.sort(t); print(t[1])", "42\n";
    table_sort_already_sorted =>
        "local t = {1, 2, 3, 4, 5}; table.sort(t); print(table.concat(t, ', '))", "1, 2, 3, 4, 5\n";
    table_sort_reverse_sorted =>
        "local t = {5, 4, 3, 2, 1}; table.sort(t); print(table.concat(t, ', '))", "1, 2, 3, 4, 5\n";

    // -- table.maxn --
    table_maxn_basic => "print(table.maxn({1, 2, 3}))", "3\n";
    table_maxn_empty => "print(table.maxn({}))", "0\n";
    table_maxn_float_keys => "local t = {}; t[1] = 'a'; t[3.5] = 'b'; t[100] = 'c'; print(table.maxn(t))", "100\n";

    // -- table.getn --
    table_getn_basic => "print(table.getn({10, 20, 30}))", "3\n";
}

// -- table.setn --

test_cases! { expect_failure_contains;
    table_setn_error => "table.setn({}, 5)", "'setn' is obsolete";
}

// -- table.foreach / foreachi --

test_cases! { expect_output;
    table_foreachi_basic =>
        "local r = '' table.foreachi({10, 20, 30}, function(i, v) r = r .. i .. '=' .. v .. ' ' end) print(r)", "1=10 2=20 3=30 \n";
    table_foreachi_early_return =>
        "local v = table.foreachi({10, 20, 30}, function(i, v) if v == 20 then return 'found' end end) print(v)", "found\n";
    // foreach iterates all keys -- order is not guaranteed for hash part,
    // so test with only integer keys where order matches foreachi.
    table_foreach_basic =>
        "local sum = 0 table.foreach({10, 20, 30}, function(k, v) sum = sum + v end) print(sum)", "60\n";
    table_foreach_early_return =>
        "local v = table.foreach({a=1, b=2}, function(k, v) if v == 1 then return k end end) print(type(v))", "string\n";

    // math library tests
    math_global_type => "print(type(math))", "table\n";
    math_global_has_functions =>
        "print(type(math.sin), type(math.cos), type(math.random))", "function\tfunction\tfunction\n";

    // -- constants --
    math_pi => "print(math.pi)", "3.1415926535898\n";
    math_huge => "print(math.huge)", "inf\n";
    math_huge_comparisons => "print(math.huge > 10e30, -math.huge < -10e30)", "true\ttrue\n";

    // -- abs, floor, ceil --
    math_abs_positive => "print(math.abs(5))", "5\n";
    math_abs_negative => "print(math.abs(-10))", "10\n";
    math_floor_basic => "print(math.floor(4.5))", "4\n";
    math_ceil_basic => "print(math.ceil(4.5))", "5\n";
    math_floor_negative => "print(math.floor(-2.3))", "-3\n";
    math_ceil_negative => "print(math.ceil(-2.3))", "-2\n";

    // -- trig --
    math_sin_zero => "print(math.sin(0))", "0\n";
    math_cos_zero => "print(math.cos(0))", "1\n";
    math_tan_identity => "local x = math.pi/4; print(math.abs(math.tan(x) - 1) < 1e-10)", "true\n";
    math_asin_acos_atan =>
        "local eq = function(a,b) return math.abs(a-b) < 1e-10 end; print(eq(math.asin(1), math.pi/2), eq(math.acos(0), math.pi/2), eq(math.atan(1), math.pi/4))", "true\ttrue\ttrue\n";
    math_atan2_basic => "print(math.abs(math.atan2(1, 0) - math.pi/2) < 1e-10)", "true\n";

    // -- hyperbolic --
    math_sinh_cosh_tanh_identity =>
        "local x = 3.5; print(math.abs(math.tanh(x) - math.sinh(x)/math.cosh(x)) < 1e-10)", "true\n";

    // -- exp, log, log10, sqrt, pow --
    math_exp_zero => "print(math.exp(0))", "1\n";
    math_log_one => "print(math.log(1))", "0\n";
    math_log10_identity => "print(math.abs(math.log10(2) - math.log(2)/math.log(10)) < 1e-10)", "true\n";
    math_sqrt_basic => "print(math.sqrt(16))", "4\n";
    math_pow_basic => "print(math.pow(2, 10))", "1024\n";

    // -- deg, rad --
    math_deg_rad =>
        "local eq = function(a,b) return math.abs(a-b) < 1e-10 end; print(eq(math.deg(math.pi/2), 90), eq(math.rad(90), math.pi/2))", "true\ttrue\n";

    // -- fmod, mod alias --
    math_fmod_basic => "print(math.fmod(10, 3))", "1\n";
    math_mod_alias => "print(math.mod(10, 3))", "1\n";

    // -- modf --
    math_modf_positive => "local a, b = math.modf(3.5); print(a, b)", "3\t0.5\n";
    math_modf_negative => "local a, b = math.modf(-3.5); print(a, b)", "-3\t-0.5\n";

    // -- frexp, ldexp --
    math_frexp_basic => "local v, e = math.frexp(8); print(v, e)", "0.5\t4\n";
    math_frexp_ldexp_roundtrip =>
        "local v, e = math.frexp(math.pi); print(math.abs(math.ldexp(v, e) - math.pi) < 1e-10)", "true\n";
    math_ldexp_basic => "print(math.ldexp(0.5, 4))", "8\n";

    // -- min, max --
    math_min_basic => "print(math.min(3, 1, 4, 1, 5))", "1\n";
    math_max_basic => "print(math.max(3, 1, 4, 1, 5))", "5\n";
    math_min_single => "print(math.min(42))", "42\n";
    math_max_single => "print(math.max(42))", "42\n";
    math_min_negative => "print(math.min(-5, -2, -8))", "-8\n";

    // -- random --
    math_random_no_args_range => "math.randomseed(42); local r = math.random(); print(r >= 0 and r < 1)", "true\n";
    math_random_one_arg_range =>
        "math.randomseed(42); local ok = true; for i=1,100 do local r = math.random(5); if r < 1 or r > 5 then ok = false end end; print(ok)", "true\n";
    math_random_two_arg_range =>
        "math.randomseed(42); local ok = true; for i=1,100 do local r = math.random(-10, 10); if r < -10 or r > 10 then ok = false end end; print(ok)", "true\n";
    math_randomseed_deterministic =>
        "math.randomseed(123); local a = math.random(); math.randomseed(123); local b = math.random(); print(a == b)", "true\n";

    // -- pythagorean identity (integration test from PUC-Rio suite) --
    math_pythagorean_identity =>
        "local eq = function(a,b) return math.abs(a-b) < 1e-10 end; print(eq(math.sin(-9.8)^2 + math.cos(-9.8)^2, 1))", "true\n";
}

// -- error cases --

test_cases! { expect_failure_contains;
    math_abs_no_args => "math.abs()", "number expected";
    math_random_empty_interval => "math.random(0)", "interval is empty";
    math_random_wrong_args => "math.random(1, 2, 3)", "wrong number of arguments";
}

// OS library

test_cases! { expect_trimmed;
    os_global_is_table => "print(type(os))", "table";
}

#[test]
fn os_functions_exist() {
    let stdout = output(
        "print(type(os.clock), type(os.date), type(os.difftime), type(os.execute), \
         type(os.exit), type(os.getenv), type(os.remove), type(os.rename), \
         type(os.setlocale), type(os.time), type(os.tmpname))",
    );
    let parts: Vec<&str> = stdout.trim().split('\t').collect();
    assert_eq!(parts.len(), 11);
    for p in &parts {
        assert_eq!(*p, "function", "expected function, got: {p}");
    }
}

test_cases! { expect_trimmed;
    os_clock_returns_number => "print(type(os.clock()))", "number";
    os_clock_nonnegative => "assert(os.clock() >= 0) print('ok')", "ok";
    os_time_returns_number => "print(type(os.time()))", "number";
    // After 2024-01-01 00:00:00 UTC (1704067200).
    os_time_reasonable_value => "assert(os.time() > 1704067200) print('ok')", "ok";
    os_time_with_table => "local t = os.time({year=2000, month=1, day=1, hour=0, min=0, sec=0}) \
         print(type(t))", "number";
}

test_cases! { expect_failure_contains;
    os_time_table_missing_required_field => "os.time({year=2000, month=1})", "missing in date table";
}

test_cases! { expect_trimmed;
    // Default format is "%c", returns a non-empty string.
    os_date_default_format => "local d = os.date() assert(#d > 0) print('ok')", "ok";
    os_date_star_t_returns_table => "print(type(os.date('*t')))", "table";
    os_date_star_t_fields => "local d = os.date('!*t', 0) \
         print(d.year, d.month, d.day, d.hour, d.min, d.sec)", "1970\t1\t1\t0\t0\t0";
    // 1970-01-01 is a Thursday: wday=5 (1=Sunday), yday=1.
    os_date_star_t_wday_yday => "local d = os.date('!*t', 0) print(d.wday, d.yday)", "5\t1";
    // "!" prefix forces UTC.
    os_date_utc_format => "print(os.date('!%Y-%m-%d', 0))", "1970-01-01";
    os_date_strftime_format => "print(os.date('!%H:%M:%S', 3661))", "01:01:01";
}

#[test]
fn os_date_time_roundtrip() {
    // os.time(os.date("*t")) should approximately equal os.time().
    let (stdout, _, code) = run_rilua(
        "local t1 = os.time() \
         local d = os.date('*t', t1) \
         local t2 = os.time(d) \
         assert(t1 == t2, 'roundtrip: ' .. t1 .. ' ~= ' .. t2) \
         print('ok')",
    );
    assert_eq!(code, 0, "stderr should be empty");
    assert_eq!(stdout.trim(), "ok");
}

test_cases! { expect_trimmed;
    os_difftime_basic => "print(os.difftime(100, 50))", "50";
    os_difftime_default_t2 => "print(os.difftime(100))", "100";
    // No args: returns non-zero if shell available.
    os_execute_no_args => "assert(os.execute() ~= 0) print('ok')", "ok";
}

#[test]
fn os_execute_true_command() {
    let command = if cfg!(windows) { "exit 0" } else { "true" };
    let (stdout, _, code) = run_rilua(&format!("print(os.execute('{command}'))"));
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), "0");
}

#[test]
fn os_execute_false_command() {
    let command = if cfg!(windows) { "exit 1" } else { "false" };
    let (stdout, _, code) = run_rilua(&format!(
        "local r = os.execute('{command}') assert(r ~= 0) print('ok')"
    ));
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), "ok");
}

test_cases! { expect_trimmed;
    // PATH is always set on POSIX systems.
    os_getenv_path => "assert(os.getenv('PATH') ~= nil) print('ok')", "ok";
    os_getenv_nonexistent => "print(type(os.getenv('RILUA_NONEXISTENT_VAR_12345')))", "nil";
    os_remove_nonexistent => "local ok, err, code = os.remove('/tmp/rilua_nonexistent_test_file') \
         print(type(ok), type(err), type(code))", "nil\tstring\tnumber";
    os_rename_nonexistent => "local ok, err, code = os.rename('/tmp/rilua_nonexistent_1', '/tmp/rilua_nonexistent_2') \
         print(type(ok), type(err), type(code))", "nil\tstring\tnumber";
    os_tmpname_returns_string => "local name = os.tmpname() \
         print(type(name)) \
         os.remove(name)", "string";
}

#[test]
fn os_tmpname_is_absolute() {
    let stdout = output(
        "local name = os.tmpname() \
         print(name) \
         os.remove(name)",
    );
    assert!(std::path::Path::new(stdout.trim()).is_absolute());
}

test_cases! { expect_trimmed;
    // Query current locale (nil first arg).
    os_setlocale_query => "print(type(os.setlocale(nil)))", "string";
    os_setlocale_c => "print(os.setlocale('C'))", "C";
    os_setlocale_invalid => "print(os.setlocale('invalid_locale_xyz'))", "nil";
    os_setlocale_category => "print(os.setlocale('C', 'numeric'))", "C";
    os_remove_and_rename_file => "local name = os.tmpname() \
         os.execute('echo hello > ' .. name) \
         local name2 = name .. '.renamed' \
         assert(os.rename(name, name2)) \
         assert(os.remove(name2)) \
         print('ok')", "ok";

    // I/O library tests
    io_global_is_table => "print(type(io))", "table";
}

#[test]
fn io_functions_exist() {
    let stdout = output(
        "print(type(io.close), type(io.flush), type(io.input), type(io.lines), \
         type(io.open), type(io.output), type(io.popen), type(io.read), \
         type(io.tmpfile), type(io.type), type(io.write))",
    );
    let parts: Vec<&str> = stdout.trim().split('\t').collect();
    assert_eq!(parts.len(), 11);
    for p in &parts {
        assert_eq!(*p, "function", "expected function, got: {p}");
    }
}

test_cases! { expect_trimmed;
    io_type_stdin => "print(io.type(io.stdin))", "file";
    io_type_stdout => "print(io.type(io.stdout))", "file";
    io_type_stderr => "print(io.type(io.stderr))", "file";
    io_type_not_file => "print(io.type('not a file'))", "nil";
    io_type_nil => "print(io.type(42))", "nil";
}

#[test]
fn io_tostring_stdin() {
    let stdout = output("print(tostring(io.stdin))");
    assert!(
        stdout.trim().starts_with("file (0x"),
        "got: {}",
        stdout.trim()
    );
}

test_cases! { expect_trimmed;
    io_open_read_close => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('hello world\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*l')) \
         f:close() \
         os.remove(name)", "hello world";
}

#[test]
fn io_open_nonexistent() {
    let stdout = output(
        "local f, msg = io.open('/tmp/__rilua_nonexistent__', 'r') \
         print(f) \
         print(type(msg))",
    );
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines[0], "nil");
    assert_eq!(lines[1], "string");
}

test_cases! { expect_output;
    io_write_string => "io.write('hello') io.write(' world\\n')", "hello world\n";
    io_write_number => "io.write(42)", "42";
}

#[test]
fn io_read_line() {
    let stdout = output(
        "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('line1\\nline2\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*l')) \
         print(f:read('*l')) \
         f:close() \
         os.remove(name)",
    );
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines[0], "line1");
    assert_eq!(lines[1], "line2");
}

test_cases! { expect_trimmed;
    // "abc\ndef\n" = 8 bytes
    io_read_all => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('abc\\ndef\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         local s = f:read('*a') \
         print(#s) \
         f:close() \
         os.remove(name)", "8";
}

#[test]
fn io_read_number() {
    let stdout = output(
        "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('3.14 42\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*n')) \
         print(f:read('*n')) \
         f:close() \
         os.remove(name)",
    );
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines[0], "3.14");
    assert_eq!(lines[1], "42");
}

#[test]
fn io_read_n_bytes() {
    let stdout = output(
        "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('hello world') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read(5)) \
         print(f:read(6)) \
         f:close() \
         os.remove(name)",
    );
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines[0], "hello");
    assert_eq!(lines[1], " world");
}

test_cases! { expect_trimmed;
    io_lines_file => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('a\\nb\\nc\\n') \
         f:close() \
         local result = {} \
         for line in io.lines(name) do \
             result[#result + 1] = line \
         end \
         print(table.concat(result, ','))", "a,b,c";
    io_file_lines => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('x\\ny\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         local result = {} \
         for line in f:lines() do \
             result[#result + 1] = line \
         end \
         f:close() \
         print(table.concat(result, ',')) \
         os.remove(name)", "x,y";
    io_seek => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('hello world') \
         f:close() \
         local f = io.open(name, 'r') \
         f:seek('set', 6) \
         print(f:read('*l')) \
         f:close() \
         os.remove(name)", "world";
    io_seek_returns_position => "local f = io.tmpfile() \
         f:write('hello') \
         print(f:seek('cur')) \
         f:close()", "5";
    io_setvbuf_modes => "local f = io.tmpfile() \
         assert(f:setvbuf('no')) \
         assert(f:setvbuf('line')) \
         assert(f:setvbuf('full')) \
         f:close() \
         print('ok')", "ok";
    io_tmpfile => "local f = io.tmpfile() \
         f:write('test data\\n') \
         f:seek('set') \
         print(f:read('*l')) \
         f:close()", "test data";
    io_popen_echo => "local f = io.popen('echo hello') \
         print(f:read('*l')) \
         f:close()", "hello";
}

#[test]
fn io_input_output_get() {
    let stdout = output(
        "print(io.type(io.input())) \
         print(io.type(io.output()))",
    );
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(lines[0], "file");
    assert_eq!(lines[1], "file");
}

test_cases! { expect_trimmed;
    io_input_set => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('from file\\n') \
         f:close() \
         io.input(name) \
         print(io.read()) \
         io.close(io.input()) \
         os.remove(name)", "from file";
    io_type_closed_file => "local f = io.tmpfile() \
         f:close() \
         print(io.type(f))", "closed file";
    io_close_returns_true => "local f = io.tmpfile() \
         local r = f:close() \
         print(r)", "true";
}

test_cases! { expect_output;
    io_flush_default => "io.write('hello') io.flush() io.write(' world\\n')", "hello world\n";
}

test_cases! { expect_trimmed;
    io_read_eof_returns_nil => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*l')) \
         f:close() \
         os.remove(name)", "nil";
    io_read_all_empty => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:close() \
         local f = io.open(name, 'r') \
         local s = f:read('*a') \
         print(#s) \
         f:close() \
         os.remove(name)", "0";
}

// package library tests

test_cases! { expect_output;
    package_table_exists => "print(type(package))", "table\n";
    package_loaded_is_table => "print(type(package.loaded))", "table\n";
    package_preload_is_table => "print(type(package.preload))", "table\n";
    package_loaders_is_table => "print(type(package.loaders))", "table\n";
    package_loaders_count => "local count = 0 \
         for i = 1, 100 do \
           if package.loaders[i] then count = count + 1 else break end \
         end \
         print(count)", "4\n";
    package_path_is_string => "print(type(package.path))", "string\n";
    package_cpath_is_string => "print(type(package.cpath))", "string\n";
}

#[test]
fn package_config_value() {
    let stdout = output("print(package.config)");
    assert_eq!(
        stdout,
        format!("{}\n;\n?\n!\n-\n\n", std::path::MAIN_SEPARATOR)
    );
}

test_cases! { expect_output;
    require_returns_string_lib => "print(require('string') == string)", "true\n";
    require_returns_math_lib => "print(require('math') == math)", "true\n";
    require_returns_table_lib => "print(require('table') == table)", "true\n";
    require_returns_os_lib => "print(require('os') == os)", "true\n";
    require_returns_io_lib => "print(require('io') == io)", "true\n";
    require_returns_package_lib => "print(require('package') == package)", "true\n";
    require_caching => "local a = require('string') \
         local b = require('string') \
         print(a == b)", "true\n";
}

test_cases! { expect_failure_contains;
    require_not_found_error => "require('nonexistent_module_xyz')", "module 'nonexistent_module_xyz' not found";
}

#[test]
fn require_not_found_error_has_search_details() {
    let stderr = failure("require('nonexistent_module_xyz')");
    assert!(stderr.contains("no field package.preload"));
    assert!(stderr.contains("no file"));
}

test_cases! { expect_output;
    package_preload_custom_loader => "package.preload['mymod'] = function(name) \
           local t = {} \
           t.greeting = 'hello from ' .. name \
           return t \
         end \
         local m = require('mymod') \
         print(m.greeting)", "hello from mymod\n";
    package_preload_module_cached => "local count = 0 \
         package.preload['counter'] = function() \
           count = count + 1 \
           return count \
         end \
         local a = require('counter') \
         local b = require('counter') \
         print(a, b, a == b)", "1\t1\ttrue\n";
    require_function_is_global => "print(type(require))", "function\n";
    module_function_is_global => "print(type(module))", "function\n";
    package_loadlib_returns_nil => "local f, err, kind = package.loadlib('foo', 'bar') \
         print(f, kind)", "nil\tabsent\n";
    package_seeall_enables_globals => "local t = {} \
         package.seeall(t) \
         print(t.type('hello'))", "string\n";
    // Create a temp Lua file, load via preload + dofile, and require it.
    require_lua_file => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('local M = {} M.value = 42 return M') \
         f:close() \
         package.preload['tmpmod'] = function() \
           return dofile(name) \
         end \
         local m = require('tmpmod') \
         print(m.value) \
         os.remove(name)", "42\n";
}

fn run_with_module(name: &str, source: &str, script: &str) -> (String, String, i32) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(format!("{name}.lua")), source).unwrap();
    let pattern = dir
        .path()
        .join("?.lua")
        .to_string_lossy()
        .replace('\\', "/");
    run_rilua(&format!("package.path = {pattern:?}\n{script}"))
}

#[test]
fn require_lua_file_from_path() {
    let (stdout, stderr, code) = run_with_module(
        "testmod",
        "local M = {} M.x = 99 return M",
        "local m = require('testmod'); print(m.x)",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "99\n");
}

test_cases! { expect_output;
    package_loaded_prepopulated => "print(package.loaded.string == string, \
         package.loaded.math == math, \
         package.loaded.table == table, \
         package.loaded.os == os, \
         package.loaded.io == io, \
         package.loaded.package == package)", "true\ttrue\ttrue\ttrue\ttrue\ttrue\n";
}

#[test]
fn module_creates_global() {
    let (stdout, stderr, code) = run_with_module(
        "mylib",
        "module('mylib'); function greet() return 'hi' end",
        "require('mylib'); print(mylib.greet())",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "hi\n");
}

#[test]
fn module_sets_name_fields() {
    let (stdout, stderr, code) = run_with_module(
        "mymod",
        "module('mymod')",
        "require('mymod'); print(mymod._NAME); print(type(mymod._M)); print(mymod._PACKAGE)",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "mymod\ntable\n\n");
}

test_cases! { expect_output;
    require_returns_true_when_no_return_value => "package.preload['noreturn'] = function() end \
         local r = require('noreturn') \
         print(r)", "true\n";

    // Coroutine library tests
    coroutine_table_exists => "print(type(coroutine))", "table\n";
    coroutine_create_returns_thread => "local co = coroutine.create(function() end) print(type(co))", "thread\n";
    coroutine_simple_resume_return => "local co = coroutine.create(function() return 42 end) \
         local ok, val = coroutine.resume(co) \
         print(ok, val)", "true\t42\n";
    coroutine_resume_with_args => "local co = coroutine.create(function(a, b) return a + b end) \
         local ok, val = coroutine.resume(co, 10, 20) \
         print(ok, val)", "true\t30\n";
    coroutine_yield_basic => "local co = coroutine.create(function() \
           coroutine.yield(1) \
           coroutine.yield(2) \
           return 3 \
         end) \
         local ok1, v1 = coroutine.resume(co) \
         local ok2, v2 = coroutine.resume(co) \
         local ok3, v3 = coroutine.resume(co) \
         print(ok1, v1) \
         print(ok2, v2) \
         print(ok3, v3)", "true\t1\ntrue\t2\ntrue\t3\n";
    coroutine_yield_multiple_values => "local co = coroutine.create(function() \
           coroutine.yield(10, 20, 30) \
         end) \
         local ok, a, b, c = coroutine.resume(co) \
         print(ok, a, b, c)", "true\t10\t20\t30\n";
    coroutine_resume_passes_values_to_yield => "local co = coroutine.create(function() \
           local x = coroutine.yield() \
           return x * 2 \
         end) \
         coroutine.resume(co) \
         local ok, val = coroutine.resume(co, 21) \
         print(ok, val)", "true\t42\n";
    coroutine_status_initial => "local co = coroutine.create(function() end) \
         print(coroutine.status(co))", "suspended\n";
    coroutine_status_dead => "local co = coroutine.create(function() end) \
         coroutine.resume(co) \
         print(coroutine.status(co))", "dead\n";
    coroutine_status_suspended => "local co = coroutine.create(function() coroutine.yield() end) \
         coroutine.resume(co) \
         print(coroutine.status(co))", "suspended\n";
    coroutine_status_running => "local co \
         co = coroutine.create(function() print(coroutine.status(co)) end) \
         coroutine.resume(co)", "running\n";
    coroutine_resume_dead_fails => "local co = coroutine.create(function() end) \
         coroutine.resume(co) \
         local ok, msg = coroutine.resume(co) \
         print(ok, msg)", "false\tcannot resume dead coroutine\n";
    coroutine_error_in_body => "local co = coroutine.create(function() error('oops') end) \
         local ok, msg = coroutine.resume(co) \
         print(ok) \
         print(type(msg))", "false\nstring\n";
    coroutine_wrap_basic => "local f = coroutine.wrap(function() \
           coroutine.yield(1) \
           coroutine.yield(2) \
           return 3 \
         end) \
         print(f()) \
         print(f()) \
         print(f())", "1\n2\n3\n";
    coroutine_wrap_with_args => "local f = coroutine.wrap(function(a) \
           return a + 1 \
         end) \
         print(f(10))", "11\n";
}

test_cases! { expect_failure_contains;
    coroutine_wrap_error_propagates => "local f = coroutine.wrap(function() error('wrapped error') end) \
         f()", "wrapped error";
}

test_cases! { expect_output;
    // nil prints as empty line
    coroutine_running_main_thread => "print(coroutine.running())", "\n";
    coroutine_running_inside_coroutine => "local co \
         co = coroutine.create(function() \
           print(coroutine.running() == co) \
         end) \
         coroutine.resume(co)", "true\n";
    coroutine_yield_no_values => "local co = coroutine.create(function() \
           coroutine.yield() \
           return 'done' \
         end) \
         local ok1 = coroutine.resume(co) \
         local ok2, val = coroutine.resume(co) \
         print(ok1, ok2, val)", "true\ttrue\tdone\n";
    coroutine_return_multiple_values => "local co = coroutine.create(function() return 1, 2, 3 end) \
         local ok, a, b, c = coroutine.resume(co) \
         print(ok, a, b, c)", "true\t1\t2\t3\n";
    coroutine_no_return_value => "local co = coroutine.create(function() end) \
         local ok = coroutine.resume(co) \
         print(ok)", "true\n";
    coroutine_producer_consumer => "local producer = coroutine.create(function() \
           for i = 1, 3 do coroutine.yield(i) end \
         end) \
         local results = {} \
         while true do \
           local ok, val = coroutine.resume(producer) \
           if not ok or val == nil then break end \
           results[#results + 1] = val \
         end \
         print(table.concat(results, ','))", "1,2,3\n";
    // pcall catches the yield boundary error, coroutine returns normally
    coroutine_yield_across_pcall_boundary => "local co = coroutine.create(function() \
           pcall(function() coroutine.yield() end) \
         end) \
         local ok, msg = coroutine.resume(co) \
         print(ok) \
         print(coroutine.status(co))", "true\ndead\n";
    coroutine_require_loaded => "print(type(package.loaded.coroutine))", "table\n";
    coroutine_functions_exist => "print(type(coroutine.create)) \
         print(type(coroutine.resume)) \
         print(type(coroutine.yield)) \
         print(type(coroutine.wrap)) \
         print(type(coroutine.status)) \
         print(type(coroutine.running))", "function\nfunction\nfunction\nfunction\nfunction\nfunction\n";

    // Debug library tests
    debug_table_exists => "print(type(debug))", "table\n";
    debug_functions_exist => "local names = {'debug','getfenv','gethook','getinfo','getlocal',\
         'getmetatable','getregistry','getupvalue','setfenv','sethook',\
         'setlocal','setmetatable','setupvalue','traceback'} \
         for _, n in ipairs(names) do print(type(debug[n])) end", "function\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\nfunction\n";
    debug_getregistry_returns_table => "print(type(debug.getregistry()))", "table\n";
    debug_getmetatable_returns_raw_metatable => "local t = {} \
         local mt = {__metatable = 'hidden'} \
         setmetatable(t, mt) \
         print(getmetatable(t)) \
         print(debug.getmetatable(t) == mt)", "hidden\ntrue\n";
    debug_getmetatable_nil_when_none => "print(debug.getmetatable({}))", "nil\n";
    debug_setmetatable_on_table => "local t = {} \
         local mt = {__tostring = function() return 'custom' end} \
         debug.setmetatable(t, mt) \
         print(tostring(t))", "custom\n";
    // Setting a type metatable on numbers: arithmetic between two numbers
    // uses the fast path and doesn't invoke metamethods (PUC-Rio behavior).
    // But __tostring will work because tostring always checks metatables.
    debug_setmetatable_on_number => "debug.setmetatable(0, {__tostring = function(n) return 'num:' .. n end}) \
         print(tostring(42)) \
         debug.setmetatable(0, nil)", "num:42\n";
    debug_getfenv_returns_env => "local function f() end \
         print(debug.getfenv(f) == _G)", "true\n";
    debug_setfenv_changes_env => "local function f() return x end \
         local env = {x = 42} \
         setmetatable(env, {__index = _G}) \
         debug.setfenv(f, env) \
         print(f())", "42\n";
    debug_getinfo_what_s => "local info = debug.getinfo(1, 'S') \
         print(info.what) \
         print(type(info.source)) \
         print(type(info.short_src))", "main\nstring\nstring\n";
    debug_getinfo_level_0 => "local info = debug.getinfo(1, 'S') \
         print(info.what)", "main\n";
    // "Lua" because line_defined != 0
    debug_getinfo_function_arg => "local function foo() end \
         local info = debug.getinfo(foo, 'S') \
         print(info.what) \
         print(info.linedefined)", "Lua\n1\n";
    debug_getinfo_c_function => "local info = debug.getinfo(print, 'S') \
         print(info.what) \
         print(info.source)", "C\n=[C]\n";
    debug_getinfo_what_u => "local x = 1 \
         local function f() return x end \
         local info = debug.getinfo(f, 'u') \
         print(info.nups)", "1\n";
    // RustClosure carries its registered name
    debug_getinfo_what_n => "local info = debug.getinfo(print, 'n') \
         print(info.name)", "print\n";
    debug_getinfo_invalid_level => "print(debug.getinfo(100))", "nil\n";
    debug_getinfo_what_l => "local info = debug.getinfo(1, 'l') \
         print(type(info.currentline))", "number\n";
    debug_getinfo_what_f => "local function foo() end \
         local info = debug.getinfo(foo, 'f') \
         print(info.func == foo)", "true\n";
    debug_getlocal_name_and_value => "local x = 42 \
         local name, val = debug.getlocal(1, 1) \
         print(name, val)", "x\t42\n";
    debug_getlocal_out_of_range => "local x = 1 \
         print(debug.getlocal(1, 99))", "nil\n";
    debug_setlocal_changes_value => "local x = 10 \
         local function f() \
           local y = 20 \
           debug.setlocal(1, 1, 99) \
           print(y) \
         end \
         f()", "99\n";
    debug_getupvalue_name_and_value => "local x = 42 \
         local function f() return x end \
         local name, val = debug.getupvalue(f, 1) \
         print(name, val)", "x\t42\n";
    // returns nothing, print prints empty line
    debug_getupvalue_out_of_range => "local function f() end \
         print(debug.getupvalue(f, 99))", "\n";
    debug_setupvalue_changes_value => "local x = 10 \
         local function f() return x end \
         debug.setupvalue(f, 1, 99) \
         print(f())", "99\n";
    debug_gethook_returns_nil_stub => "local a, b, c = debug.gethook() \
         print(a, b, c)", "nil\t\t0\n";
    debug_traceback_returns_string => "print(type(debug.traceback()))", "string\n";
    debug_traceback_has_stack_traceback_header => "local tb = debug.traceback() \
         print(tb:find('stack traceback:') ~= nil)", "true\n";
    debug_traceback_with_message => "local tb = debug.traceback('hello') \
         print(tb:sub(1, 5))", "hello\n";
    // Numbers are treated as string messages in PUC-Rio (lua_isstring returns
    // true for numbers). The number is used as a message prefix.
    debug_traceback_number_as_message => "local tb = debug.traceback(42) \
         print(tb:sub(1, 2))", "42\n";
    // nil is non-string/non-number: returned as-is (PUC-Rio behavior)
    debug_traceback_nil_returns_nil => "print(debug.traceback(nil))", "nil\n";
    debug_require_loaded => "print(type(package.loaded.debug))", "table\n";
    // Level 1 from getinfo inside pcall points to pcall (C), level 2 is main
    debug_getinfo_in_pcall => "local ok, info = pcall(debug.getinfo, 2, 'S') \
         print(ok) \
         print(info.what)", "true\nmain\n";
    debug_getinfo_survives_gc_during_dumped_chunk_execution => r#"
        collectgarbage("setpause", 190)
        collectgarbage("setstepmul", 180)
        for i = 1, 20000 do
            local t = {i, i + 1, i + 2}
            local s = "str" .. i
        end

        local src = [[
            local g = {
                x = function()
                    local caller = debug.getinfo(2)
                    print(caller.name, caller.namewhat)
                    local current = debug.getinfo(1)
                    print(current.name, current.namewhat)
                    return "xixi"
                end
            }

            local f = function()
                return 1 + 1 and (not 1 or g.x())
            end

            print(f())

            local info = debug.getinfo(f)
            print(info.what, info.namewhat, info.name == nil, info.func == f)
        ]]

        local chunk = assert(loadstring(src, "@mini"))
        local dumped = string.dump(chunk)
        chunk = assert(loadstring(dumped))
        chunk()
        "#, "f\tlocal\nx\tfield\nxixi\nLua\t\ttrue\ttrue\n";

    // string.dump / binary chunk round-trip tests (Phase 9b)
    string_dump_roundtrip => r"
        local f = function() return 42 end
        local s = string.dump(f)
        local g = loadstring(s)
        print(g())
        ", "42\n";
    // Upvalues are reset in the loaded copy (PUC-Rio behavior).
    // The upvalue x is lost in the dump; accessing it returns nil.
    string_dump_upvalues => r"
        local x = 10
        local f = function() return x end
        local s = string.dump(f)
        local g = loadstring(s)
        local ok, err = pcall(g)
        -- The loaded function has no upvalue binding, so x is nil
        -- Actually in Lua 5.1, the upvalue gets reset to nil
        print(type(g()))
        ", "nil\n";
    string_dump_nested => r#"
        local f = function()
            local inner = function() return "nested" end
            return inner()
        end
        local s = string.dump(f)
        local g = loadstring(s)
        print(g())
        "#, "nested\n";
    string_dump_vararg => r##"
        local f = function(...) return select("#", ...) end
        local s = string.dump(f)
        local g = loadstring(s)
        print(g(1, 2, 3))
        "##, "3\n";
}

#[test]
fn string_dump_error_nonfunc() {
    let (stdout, stderr, code) = run_rilua(
        r"
        local ok, err = pcall(string.dump, 42)
        print(ok)
        print(err)
        ",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("false"), "should fail: {stdout}");
}

#[test]
fn string_dump_error_rust_closure() {
    let (stdout, stderr, code) = run_rilua(
        r"
        local ok, err = pcall(string.dump, print)
        print(ok)
        print(err)
        ",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("false"), "should fail: {stdout}");
    assert!(
        stdout.contains("unable to dump"),
        "should mention unable to dump: {stdout}"
    );
}

test_cases! { expect_output;
    string_dump_with_constants => r#"
        local f = function()
            local a = nil
            local b = true
            local c = false
            local d = 3.14
            local e = "hello"
            return a, b, c, d, e
        end
        local s = string.dump(f)
        local g = loadstring(s)
        print(g())
        "#, "nil\ttrue\tfalse\t3.14\thello\n";
    // Verify dump output starts with \27Lua signature.
    // \27 = 27, L = 76, u = 117, a = 97
    string_dump_signature_check => r"
        local f = function() end
        local s = string.dump(f)
        print(string.byte(s, 1), string.byte(s, 2), string.byte(s, 3), string.byte(s, 4))
        ", "27\t76\t117\t97\n";
    // Load a binary chunk produced by string.dump.
    loadstring_binary_chunk => r#"
        local code = "return 1 + 2"
        local f1 = assert(loadstring(code))
        local dumped = string.dump(f1)
        local f2 = assert(loadstring(dumped))
        print(f2())
        "#, "3\n";
}

#[test]
fn binary_loadfile() {
    // Write a dump to a temp file, then loadfile it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("binary.luac");
    let path_str = path.to_str().expect("temp path should be valid utf-8");

    // First: produce binary with rilua
    let (_stdout, stderr, code) = run_rilua(&format!(
        r#"
        local f = assert(loadstring("return 'from binary'"))
        local s = string.dump(f)
        local fh = assert(io.open([==[{path_str}]==], "wb"))
        fh:write(s)
        fh:close()
        "#
    ));
    assert_eq!(code, 0, "dump stderr: {stderr}");

    // Then: load the binary file
    let (stdout, stderr, code) = run_rilua(&format!(
        r#"
        local f = assert(loadfile([==[{path_str}]==]))
        print(f())
        "#
    ));
    assert_eq!(code, 0, "load stderr: {stderr}");
    assert_eq!(stdout, "from binary\n");
}

// Error message formatting tests (Phase 9c)

test_cases! { expect_output_contains;
    // Define local inside the pcall callback so it stays as a local, not an upvalue.
    error_msg_call_local =>
        "local ok, msg = pcall(function() local x = 1; x() end); print(msg)", "attempt to call local 'x' (a number value)";
}

#[test]
fn error_msg_call_global() {
    let (stdout, stderr, code) =
        run_rilua("local ok, msg = pcall(function() foo() end); print(msg)");
    assert_eq!(code, 0);
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(
        stdout.contains("attempt to call global 'foo' (a nil value)"),
        "got: {stdout}"
    );
}

fn assert_missing_global_name(source: &str, name: &str) {
    let script = format!(
        "local chunk = assert(loadstring({source:?}, '@diagnostic-name')); \
         local ok, message = pcall(chunk); assert(not ok); print(message)"
    );
    let (stdout, stderr, code) = run_rilua(&script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        stdout.trim().split_once(": attempt").map(|(_, msg)| msg),
        Some(format!(" to index global '{name}' (a nil value)").as_str()),
        "got: {stdout}"
    );
}

test_cases! { assert_missing_global_name;
    error_msg_name_supplied_future_loop_repro =>
        "MissingForGeneratorRepro.field(); for index, value in ipairs({}) do end", "MissingForGeneratorRepro";
    error_msg_name_future_loop =>
        "C_DefinitelyAbsentForProbe.LogErrorMessage('x'); for i,h in ipairs({}) do h() end", "C_DefinitelyAbsentForProbe";
    error_msg_name_future_loop_in_closure =>
        "local handlers = {}; local function f() C_DefinitelyAbsentForProbe.LogErrorMessage('x'); for i,h in ipairs(handlers) do h() end end; f()", "C_DefinitelyAbsentForProbe";
    error_msg_name_future_loop_after_formatted_locals =>
        "local handlers = {}; local function f(message) local stack, locals = 'stack', 'locals'; local formatted = string.format('Lua Error: %s', message); if true then C_DefinitelyAbsentForProbe.LogErrorMessage(formatted) end; if #handlers > 0 then for i,h in ipairs(handlers) do pcall(h,message,stack,locals) end end end; f('x')", "C_DefinitelyAbsentForProbe";
    error_msg_name_future_numeric_loop => "MissingGlobal.field(); for i = 1, 2 do end", "MissingGlobal";
    error_msg_name_control_no_loop =>
        "C_DefinitelyAbsentForProbe.LogErrorMessage('x')", "C_DefinitelyAbsentForProbe";
    error_msg_name_control_preceding_loop =>
        "for k,v in pairs({}) do end; C_DefinitelyAbsentForProbe.LogErrorMessage('x')", "C_DefinitelyAbsentForProbe";
    error_msg_name_control_preceding_loop_with_local =>
        "local t = {}; for k,v in pairs(t) do end; C_DefinitelyAbsentForProbe.LogErrorMessage('x')", "C_DefinitelyAbsentForProbe";
    error_msg_name_control_preceding_loop_in_closure =>
        "local f = function() for k,v in pairs({}) do end; C_DefinitelyAbsentForProbe.LogErrorMessage('x') end; f()", "C_DefinitelyAbsentForProbe";
}

test_cases! { expect_output_contains;
    error_msg_arith_local =>
        "local ok, msg = pcall(function() local x = 'hello'; return x + 1 end); print(msg)", "attempt to perform arithmetic on local 'x' (a string value)";
    error_msg_index_local =>
        "local ok, msg = pcall(function() local x = nil; return x.y end); print(msg)", "attempt to index local 'x' (a nil value)";
    error_msg_concat_local =>
        "local ok, msg = pcall(function() local x = {}; return 'a' .. x end); print(msg)", "attempt to concatenate local 'x' (a table value)";
    error_msg_len_local =>
        "local ok, msg = pcall(function() local x = true; return #x end); print(msg)", "attempt to get length of local 'x' (a boolean value)";
    error_msg_call_upvalue =>
        "local x = 1; local ok, msg = pcall(function() return (function() x() end)() end); print(msg)", "attempt to call upvalue 'x' (a number value)";
    error_msg_call_field =>
        "local t = {x = 1}; local ok, msg = pcall(function() t.x() end); print(msg)", "attempt to call field 'x' (a number value)";
    error_msg_compare_types =>
        "local ok, msg = pcall(function() return {} < 1 end); print(msg)", "attempt to compare";
}

#[test]
fn traceback_in_stderr() {
    let stderr = failure("error('boom')");
    assert!(stderr.contains("stack traceback:"), "got: {stderr}");
    assert!(stderr.contains("[C]: in function 'error'"), "got: {stderr}");
    assert!(stderr.contains("in main chunk"), "got: {stderr}");
}

#[test]
fn traceback_nested_functions() {
    let stderr = failure(
        "function a() error('nested') end; function b() a() end; function c() b() end; c()",
    );
    assert!(stderr.contains("stack traceback:"), "got: {stderr}");
    assert!(stderr.contains("in function 'a'"), "got: {stderr}");
    assert!(stderr.contains("in function 'b'"), "got: {stderr}");
    assert!(stderr.contains("in function 'c'"), "got: {stderr}");
}

#[test]
fn traceback_type_error() {
    let stderr = failure("function foo() local x = nil; return x + 1 end; foo()");
    assert!(stderr.contains("stack traceback:"), "got: {stderr}");
    assert!(
        stderr.contains("attempt to perform arithmetic on local 'x' (a nil value)"),
        "got: {stderr}"
    );
    assert!(stderr.contains("in function 'foo'"), "got: {stderr}");
}

// -- Bug #18 regression: while-true-if-break loop --

test_cases! { expect_output;
    // Bug #18: while true do ... if cond then break end end
    // The false-branch JMP of the comparison was patched to itself
    // (self-loop), causing an infinite loop.
    while_true_if_break_comparison => "local i = 0 \
         while true do \
           i = i + 1 \
           if i > 3 then break end \
         end \
         print(i)", "4\n";
    while_true_if_break_equality => "local j = 0 \
         while true do \
           j = j + 1 \
           if j == 5 then break end \
         end \
         print(j)", "5\n";
    while_true_if_break_nested => "local a, b = 0, 0 \
         while true do \
           a = a + 1 \
           local inner = 0 \
           while true do \
             inner = inner + 1 \
             if inner > 2 then break end \
           end \
           b = b + inner \
           if a > 2 then break end \
         end \
         print(a, b)", "3\t9\n";
    while_true_if_break_complex_condition => "local k = 0 \
         while true do \
           k = k + 1 \
           if k > 2 and k < 10 then break end \
         end \
         print(k)", "3\n";

    // -- Bug #17 regression: parenthesized multi-return truncation --
    // Bug #17: (f()) should return exactly 1 value
    paren_truncates_call_return => "function f() return 1, 2, 3 end \
         local a, b, c = (f()) \
         assert(a == 1 and b == nil and c == nil) \
         print(a, b, c)", "1\tnil\tnil\n";
    paren_truncates_in_table_ctor => "function f() return 1, 2, 3 end \
         local t = {(f())} \
         print(#t, t[1], t[2])", "1\t1\tnil\n";
    paren_truncates_in_call_args => "function f() return 1, 2, 3 end \
         local function count(...) return select('#', ...) end \
         print(count(f()), count((f())))", "3\t1\n";
    paren_truncates_vararg => "local function vtest(...) return (...) end \
         print(vtest(10, 20, 30))", "10\n";
}

#[test]
fn paren_call_as_statement_is_syntax_error() {
    // (f()) as a statement should be a syntax error, matching PUC-Rio
    let stderr = failure("(print(1))");
    assert!(
        stderr.contains("'=' expected") || stderr.contains("syntax error"),
        "got: {stderr}"
    );
}

// Bug #19: Repeat-until upvalue scoping

#[test]
fn repeat_until_upvalue_scoping() {
    // Bug #19: closures in repeat body must capture their own copy of
    // locals when the until condition is checked. Requires CLOSE codegen
    // when the scope block has captured upvalues.
    let (_, stderr, code) = run_rilua(
        r"
local results = {}
local i = 0
repeat
  i = i + 1
  local x = i
  results[i] = function() return x end
until i >= 3
assert(results[1]() == 1)
assert(results[2]() == 2)
assert(results[3]() == 3)
",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
}

#[test]
fn tailcall_rust_zero_results() {
    // Bug #21: when a Rust function (like print) returns 0 values via
    // TAILCALL, the result should be nil, not a stale stack value.
    let (stdout, stderr, code) = run_rilua(
        r#"
function wrapper(f, ...) return f(...) end
local a = wrapper(print, "+")
assert(a == nil, "expected nil, got: " .. tostring(a))
print("PASSED")
"#,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("PASSED"), "stdout: {stdout}");
}

#[test]
fn vararg_local_assign_target_register() {
    // VARARG instruction A field must target the correct register.
    // Previously the A field was left as 0, overwriting fixed parameters.
    let (stdout, stderr, code) = run_rilua(
        r#"
function f(n, a, ...)
  local b, c, d = ...
  assert(a == 5, "a=" .. tostring(a))
  assert(b == 4, "b=" .. tostring(b))
  assert(c == 3, "c=" .. tostring(c))
  assert(d == 2, "d=" .. tostring(d))
  print("PASSED")
end
f(0, 5, 4, 3, 2, 1)
"#,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("PASSED"), "stdout: {stdout}");
}

#[test]
fn vararg_global_assign_multiple_targets() {
    let (stdout, stderr, code) = run_rilua(
        r#"
function f(...)
  _, db = ...
  assert(_ == "addon", "_=" .. tostring(_))
  assert(db.value == 7, "db.value=" .. tostring(db and db.value))
  print("PASSED")
end
f("addon", { value = 7 })
"#,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("PASSED"), "stdout: {stdout}");
}

#[test]
fn select_boundary_cases() {
    // select(1) with no extra args should return 0 results (not error).
    // select(-1, 3, 5, 7) should return 7.
    let (stdout, stderr, code) = run_rilua(
        r#"
a = {select(1)}
assert(next(a) == nil)
a = {select(-1, 3, 5, 7)}
assert(a[1] == 7 and a[2] == nil)
a = {select(-2, 3, 5, 7)}
assert(a[1] == 5 and a[2] == 7 and a[3] == nil)
print("PASSED")
"#,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("PASSED"), "stdout: {stdout}");
}

#[test]
fn coroutine_cross_thread_upvalues() {
    // Bug #20: closures called from within a coroutine must be able to
    // read upvalues from the creating thread's stack. The swap model
    // must close ALL open upvalues before switching stacks.
    let code_str = r#"
local t = {"a", "b"}
local function gen(c, n)
  if n == 0 then coroutine.yield(c) return end
  for _, a in pairs(t) do
    gen(c..a, n-1)
  end
end
local results = {}
for s in coroutine.wrap(function() gen("", 2) end) do
  table.insert(results, s)
end
assert(table.getn(results) == 4)
assert(results[1] == "aa")
assert(results[2] == "ab")
assert(results[3] == "ba")
assert(results[4] == "bb")
print("PASSED")
"#;
    let (stdout, stderr, code) = run_rilua(code_str);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(stdout.contains("PASSED"), "stdout: {stdout}");
}

// Semicolons: Lua 5.1 rejects standalone semicolons

#[test]
fn semicolons_rejected_as_empty_statements() {
    // Lua 5.1: ';' alone is not a valid statement (it is in 5.2+).
    let (_, stderr, code) = run_rilua(";");
    assert_ne!(code, 0, "';' should be rejected");
    assert!(stderr.contains("unexpected symbol"), "stderr: {stderr}");
}

#[test]
fn double_semicolons_rejected() {
    // 'a=1;;' should error on the second ';'
    let (_, stderr, code) = run_rilua("a=1;;");
    assert_ne!(code, 0, "'a=1;;' should be rejected");
    assert!(stderr.contains("unexpected symbol"), "stderr: {stderr}");
}

#[test]
fn return_double_semicolon_rejected() {
    // 'return;;' should error: only one ';' is allowed after return
    let (_, stderr, code) = run_rilua("return;;");
    assert_ne!(code, 0, "'return;;' should be rejected");
    assert!(stderr.contains("'<eof>' expected"), "stderr: {stderr}");
}

// Error message formatting: tokens quoted with '...' in near context

test_cases! { expect_output_contains;
    // '<eof>' should be quoted as "'<eof>'" in error messages
    eof_token_quoted_in_error_messages => r#"print(loadstring("repeat until 1; a"))"#, "near '<eof>'";
}

// Ambiguous syntax: function call on new line

#[test]
fn ambiguous_syntax_function_call_new_line() {
    // PUC-Rio rejects function calls where '(' starts on a different
    // line than the expression being called.
    let (_, stderr, code) = run_rilua("a=math.sin\n(3)");
    assert_ne!(code, 0, "ambiguous syntax should be rejected");
    assert!(stderr.contains("ambiguous syntax"), "stderr: {stderr}");
}

// Bug #24: `not` applied to `and`/`or` expressions must negate correctly.
// PUC-Rio's codenot() calls removevalues() to convert TESTSET -> TEST
// after swapping the true/false jump lists.
#[test]
fn not_and_or_negation_basic() {
    // not (nil and true) should be true: nil and true => nil, not nil => true
    let (stdout, stderr, code) = run_rilua("print(not (nil and true))");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "true");
}

#[test]
fn not_and_or_negation_complex() {
    // The expression from PUC-Rio constructs.lua (i=352):
    //   (1 < 2) == not (F() and (1 < 2))
    // F() returns nil, so: nil and (1<2) => nil, not nil => true, (1<2) => true
    // true == true => true
    let code_str = r#"
        function F() return nil end
        local a = (1 < 2) == not (F() and (1 < 2))
        assert(a == true, "expected true, got " .. tostring(a))
        print("ok")
    "#;
    let (stdout, stderr, code) = run_rilua(code_str);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "ok");
}

#[test]
fn not_or_expression() {
    // not (true or false) should be false
    let (stdout, stderr, code) = run_rilua("print(not (true or false))");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "false");
}

#[test]
fn not_and_false_expression() {
    // not (false and true) should be true: false and true => false, not false => true
    let (stdout, stderr, code) = run_rilua("print(not (false and true))");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "true");
}

#[test]
fn arith_and_comp_const_lhs_with_large_constant_pool_preserves_registers() {
    // Regression (PR #47): when a function's constant pool exceeds 256 entries,
    // `const <op> expr` allocates a higher temp register for the LHS constant
    // than the RHS expression (`b > c`). `code_arith` and `code_comp` must free
    // `e1` before `e2` (matching PUC-Rio lcode.c) so temporary registers do not collide.
    let mut src = String::from("local t = {}\n");
    for i in 0..300 {
        src.push_str(&format!("t[{i}] = \"c_{i}\"\n"));
    }
    src.push_str(
        r#"
local v = 5
local bits = {}
local pows = {}
for k = 0, 7 do
    local p = 2 ^ (7 - k)
    pows[k + 1] = p
    bits[k + 1] = math.floor(v / (2 ^ (7 - k))) % 2
end
local cmp = {}
for k = 0, 3 do
    local x = (10 + k)
    cmp[k + 1] = (12 > x) and "gt" or ((12 == x) and "eq" or "lt")
end
print(table.concat(pows, ","))
print(table.concat(bits, ""))
print(table.concat(cmp, ","))
"#,
    );
    let (stdout, stderr, code) = run_rilua(&src);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(
        lines,
        vec!["128,64,32,16,8,4,2,1", "00000101", "gt,gt,eq,lt"]
    );
}
