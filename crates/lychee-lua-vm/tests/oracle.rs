//! Oracle comparison tests: verify PUC-Rio Lua 5.1.1 reference binary
//! integration and establish baseline for future rilua comparisons.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::items_after_statements
)]

#[macro_use]
#[path = "helpers/cases.rs"]
mod cases;

#[path = "helpers/chunk.rs"]
mod chunk;
#[allow(dead_code, unreachable_pub)]
mod helpers;

use helpers::oracle::{
    self, assert_matches_reference, assert_matches_reference_stderr, assert_reference_output,
};

#[test]
fn reference_binary_exists() {
    if !oracle::reference_available() {
        eprintln!("skipping: reference Lua binary not available");
        return;
    }
    let bin = oracle::reference_bin();
    assert!(
        bin.exists(),
        "reference binary should exist at {}",
        bin.display()
    );
}

#[test]
fn reference_print_hello() {
    let Some(result) = oracle::run_reference("print('hello')") else {
        eprintln!("skipping: reference Lua binary not available");
        return;
    };
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout, "hello\n");
    assert!(result.stderr.is_empty());
}

test_cases! { assert_reference_output;
    reference_arithmetic => "print(1 + 2)", "3\n";
    reference_string_concat => "print('foo' .. 'bar')", "foobar\n";
    reference_multiple_values => "print(1, 2, 3)", "1\t2\t3\n";
    reference_tostring_coercion => "print(tostring(42))", "42\n";
    reference_type_function => "print(type(nil))", "nil\n";
}

#[test]
fn reference_syntax_error() {
    let Some(result) = oracle::run_reference("if then") else {
        eprintln!("skipping: reference Lua binary not available");
        return;
    };
    assert_ne!(
        result.exit_code, 0,
        "syntax error should produce non-zero exit"
    );
    assert!(
        result.stderr.contains("'then'") || result.stderr.contains("syntax"),
        "stderr should mention the syntax error: {}",
        result.stderr
    );
}

#[test]
fn reference_runtime_error() {
    let Some(result) = oracle::run_reference("error('boom')") else {
        eprintln!("skipping: reference Lua binary not available");
        return;
    };
    assert_ne!(
        result.exit_code, 0,
        "runtime error should produce non-zero exit"
    );
    assert!(
        result.stderr.contains("boom"),
        "stderr should contain error message: {}",
        result.stderr
    );
}

#[test]
fn reference_version_string() {
    let Some(result) = oracle::run_reference("print(_VERSION)") else {
        eprintln!("skipping: reference Lua binary not available");
        return;
    };
    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout, "Lua 5.1\n");
}

// Oracle comparison tests: rilua vs PUC-Rio

test_cases! { assert_matches_reference;
    oracle_print_hello => "print('hello')";
    oracle_arithmetic => "print(1 + 2)";
    oracle_multiple_values => "print(1, 2, 3)";
    oracle_print_nil => "print(nil)";
    oracle_print_bool => "print(true, false)";
    oracle_print_no_args => "print()";
    oracle_variable_assignment => "x = 42 print(x)";
    oracle_print_negative => "print(-5)";
    oracle_print_float => "print(3.14)";

    // Oracle comparison tests
    oracle_type_function => "print(type(1), type('s'), type(nil), type(true), type({}), type(print))";
    oracle_tostring => "print(tostring(42), tostring(nil), tostring(true))";
    oracle_tonumber => "print(tonumber('42'), tonumber('ff', 16))";
    oracle_pcall_success => "print(pcall(function() return 1, 2, 3 end))";
    oracle_pcall_error => "print(pcall(function() error('boom') end))";
    oracle_xpcall => "print(xpcall(function() error('boom') end, function(e) return 'caught: ' .. e end))";
    oracle_select_count => "print(select('#', 1, 2, 3))";
    oracle_select_range => "print(select(2, 'a', 'b', 'c'))";
    oracle_unpack => "print(unpack({10, 20, 30}))";
    oracle_rawequal => "print(rawequal(1, 1), rawequal(1, 2))";
    oracle_assert_success => "print(assert(42, 'msg'))";
    oracle_metamethod_add => "local t = setmetatable({}, {__add = function(a,b) return 42 end}); print(t + 1)";
    oracle_metamethod_index => "local t = setmetatable({}, {__index = function(t,k) return k end}); print(t.hello)";
    oracle_metamethod_call =>
        "local t = setmetatable({}, {__call = function(self, a, b) return a + b end}); print(t(3, 4))";
}

#[test]
fn oracle_metamethod_len_table_ignores() {
    // In Lua 5.1.1, __len is NOT called for tables (only for userdata).
    oracle::assert_matches_reference(
        "local t = setmetatable({1, 2, 3}, {__len = function(self) return 99 end}); print(#t)",
    );
}

test_cases! { assert_matches_reference;
    oracle_metamethod_unm => "local t = setmetatable({}, {__unm = function(self) return 'negated' end}); print(-t)";
    oracle_metamethod_concat =>
        "local t = setmetatable({}, {__concat = function(a,b) return 'joined' end}); print(t .. 'x')";
    oracle_nested_pcall => "print(pcall(function() return pcall(function() error('inner') end) end))";
    oracle_error_non_string => "print(pcall(function() error(42) end))";
    oracle_pcall_no_error => "print(pcall(print, 'hello'))";

    // Oracle comparison tests
    oracle_version => "print(_VERSION)";
    oracle_g_type => "print(type(_G))";
    oracle_g_self_ref => "print(_G == _G)";
}

#[test]
fn oracle_next_basic() {
    // next on single-element table.
    oracle::assert_matches_reference("local k, v = next({x=1}) print(k, v)");
}

test_cases! { assert_matches_reference;
    oracle_next_empty => "print(next({}))";
    oracle_ipairs => "for i, v in ipairs({10, 20, 30}) do print(i, v) end";
    oracle_ipairs_stops_at_nil =>
        "local t = {1, 2, nil, 4} local c = 0 for i, v in ipairs(t) do c = c + 1 end print(c)";
    oracle_pairs_sum => "local s = 0 for k, v in pairs({a=1, b=2, c=3}) do s = s + v end print(s)";
    oracle_loadstring_success => "local f = loadstring('return 1+2') print(f())";
    oracle_loadstring_nil_on_error => "local f, err = loadstring('if then') print(f, type(err))";
    oracle_collectgarbage_step => "print(collectgarbage('step'))";
    oracle_getfenv_zero => "print(getfenv(0) == _G)";
    oracle_setfenv_function => "local f = function() return x end local env = {x = 42} setfenv(f, env) print(f())";
    oracle_load_function =>
        "local i = 0 local chunks = {'ret', 'urn ', '42'} local f = load(function() i = i + 1 return chunks[i] end) print(f())";

    // String library oracle tests
    oracle_string_len => "print(string.len('hello'))";
    oracle_string_len_empty => "print(string.len(''))";
    oracle_string_byte => "print(string.byte('A'))";
    oracle_string_byte_range => "print(string.byte('abc', 1, 3))";
    oracle_string_char => "print(string.char(72, 101, 108, 108, 111))";
    oracle_string_sub => "print(string.sub('hello', 2, 4))";
    oracle_string_sub_negative => "print(string.sub('hello', -3))";
    oracle_string_rep => "print(string.rep('ab', 3))";
    oracle_string_rep_zero => "print(string.rep('xy', 0))";
    oracle_string_reverse => "print(string.reverse('hello'))";
    oracle_string_lower => "print(string.lower('Hello World'))";
    oracle_string_upper => "print(string.upper('Hello World'))";
    oracle_string_format_d => "print(string.format('%d %s', 42, 'hi'))";
    oracle_string_format_x => "print(string.format('%x', 255))";
    oracle_string_format_f => "print(string.format('%f', 3.14))";
    oracle_string_format_g => "print(string.format('%g', 100000))";
    oracle_string_format_g_sci => "print(string.format('%g', 1e10))";
    oracle_string_format_q => r#"print(string.format('%q', 'hello "world"'))"#;
    oracle_string_format_percent => "print(string.format('100%%'))";
    oracle_string_find_plain => "print(string.find('hello world', 'world'))";
    oracle_string_find_pattern => "print(string.find('hello123', '%d+'))";
    oracle_string_find_not_found => "print(string.find('hello', 'xyz'))";
    oracle_string_find_captures => "print(string.find('hello world', '(w%a+)'))";
    oracle_string_find_anchor => "print(string.find('hello', '^hel'))";
    oracle_string_match_captures => "print(string.match('2024-01-15', '(%d+)-(%d+)-(%d+)'))";
    oracle_string_match_no_capture => "print(string.match('hello', '%a+'))";
    oracle_string_match_empty_capture => "print(string.match('hello', '()h'))";
    oracle_string_gmatch =>
        "local t = {} for w in string.gmatch('hello world foo', '%a+') do t[#t+1] = w end print(t[1], t[2], t[3])";
    oracle_string_gsub_basic => "print(string.gsub('hello', 'l', 'L'))";
    oracle_string_gsub_limit => "print(string.gsub('hello', 'l', 'L', 1))";
    oracle_string_gsub_pattern => "print(string.gsub('abc123', '%d', '*'))";
    oracle_string_gsub_function => "print(string.gsub('abc', '%a', function(c) return string.upper(c) end))";
    oracle_string_gsub_table => "local t = {a='A', b='B'} print(string.gsub('aXb', '%a', t))";
    oracle_string_method_upper => "print(('hello'):upper())";
    oracle_string_method_len => "print(('abc'):len())";
    oracle_string_method_sub => "print(('hello'):sub(1, 3))";
    oracle_string_method_find => "print(('hello world'):find('world'))";
    oracle_string_method_gsub => "print(('aaa'):gsub('a', 'b'))";
    oracle_string_type => "print(type(string))";
    oracle_string_format_leading_zero => "print(string.format('%05d', 42))";
    oracle_string_format_left_align => "print(string.format('%-10s|', 'hi'))";
    oracle_string_find_plain_flag => "print(string.find('hello%world', '%', 1, true))";

    // Table library oracle tests
    oracle_table_concat_basic => "print(table.concat({1, 2, 3}, ', '))";
    oracle_table_concat_default_sep => "print(table.concat({'a', 'b', 'c'}))";
    oracle_table_concat_range => "print(table.concat({'a', 'b', 'c', 'd'}, '-', 2, 3))";
    oracle_table_concat_empty => "print(table.concat({}, ', '))";
    oracle_table_insert_append => "local t = {1, 2, 3}; table.insert(t, 4); print(t[1], t[2], t[3], t[4])";
    oracle_table_insert_at_position => "local t = {1, 2, 3}; table.insert(t, 2, 99); print(t[1], t[2], t[3], t[4])";
    oracle_table_remove_last => "local t = {1, 2, 3}; local v = table.remove(t); print(v, #t)";
    oracle_table_remove_at_position => "local t = {1, 2, 3}; local v = table.remove(t, 1); print(v, t[1], t[2])";
    oracle_table_sort_numbers => "local t = {3, 1, 4, 1, 5, 9, 2, 6}; table.sort(t); print(table.concat(t, ', '))";
    oracle_table_sort_strings => "local t = {'banana', 'apple', 'cherry'}; table.sort(t); print(table.concat(t, ', '))";
    oracle_table_sort_custom =>
        "local t = {3, 1, 4}; table.sort(t, function(a, b) return a > b end); print(table.concat(t, ', '))";
    oracle_table_maxn => "print(table.maxn({1, 2, 3}))";
    oracle_table_maxn_empty => "print(table.maxn({}))";
    oracle_table_maxn_float_keys => "local t = {}; t[1] = 'a'; t[3.5] = 'b'; t[100] = 'c'; print(table.maxn(t))";
    oracle_table_getn => "print(table.getn({10, 20, 30}))";
    oracle_table_foreachi =>
        "local r = '' table.foreachi({10, 20, 30}, function(i, v) r = r .. i .. '=' .. v .. ' ' end) print(r)";
    oracle_table_foreachi_early_return =>
        "local v = table.foreachi({10, 20, 30}, function(i, v) if v == 20 then return 'found' end end) print(v)";
    oracle_table_sort_empty => "local t = {}; table.sort(t); print(#t)";
    oracle_table_sort_single => "local t = {42}; table.sort(t); print(t[1])";
    oracle_table_insert_remove_sequence =>
        "local t = {1, 2, 3}; table.insert(t, 2, 99); table.remove(t, 3); print(table.concat(t, ', '))";

    // Math library oracle tests
    oracle_math_pi => "print(math.pi)";
    oracle_math_huge => "print(math.huge)";
    oracle_math_huge_negative => "print(-math.huge)";
    oracle_math_abs => "print(math.abs(-10), math.abs(5), math.abs(0))";
    oracle_math_floor => "print(math.floor(4.5), math.floor(-2.3), math.floor(3))";
    oracle_math_ceil => "print(math.ceil(4.5), math.ceil(-2.3), math.ceil(3))";
    oracle_math_sin_cos => "print(math.sin(0), math.cos(0), math.sin(math.pi/2))";
    oracle_math_tan => "print(math.sin(0), math.tan(0))";
    oracle_math_asin_acos_atan => "print(math.asin(0), math.acos(1), math.atan(0))";
    oracle_math_atan2 => "print(math.atan2(1, 0), math.atan2(0, 1))";
    oracle_math_sinh_cosh_tanh => "print(math.sinh(0), math.cosh(0), math.tanh(0))";
    oracle_math_exp_log => "print(math.exp(0), math.exp(1), math.log(1))";
    oracle_math_log10 => "print(math.log10(1), math.log10(10), math.log10(100))";
    oracle_math_sqrt => "print(math.sqrt(0), math.sqrt(1), math.sqrt(4), math.sqrt(16))";
    oracle_math_pow => "print(math.pow(2, 0), math.pow(2, 10), math.pow(3, 3))";
    oracle_math_deg_rad => "print(math.deg(math.pi), math.rad(180))";
    oracle_math_fmod => "print(math.fmod(10, 3), math.fmod(7, 2))";
    oracle_math_mod_alias => "print(math.mod(10, 3))";
    oracle_math_modf => "print(math.modf(3.5))";
    oracle_math_modf_negative => "print(math.modf(-3.5))";
    oracle_math_frexp => "print(math.frexp(8))";
    oracle_math_frexp_pi => "local v, e = math.frexp(math.pi); print(v, e)";
    oracle_math_ldexp => "print(math.ldexp(0.5, 4))";
    oracle_math_frexp_ldexp_roundtrip => "local v, e = math.frexp(math.pi); print(math.ldexp(v, e))";
    oracle_math_min => "print(math.min(3, 1, 4, 1, 5))";
    oracle_math_max => "print(math.max(3, 1, 4, 1, 5))";
    oracle_math_min_single => "print(math.min(42))";
    oracle_math_max_negative => "print(math.max(-5, -2, -8))";
    oracle_math_pythagorean =>
        "function eq(a,b) return math.abs(a-b) < 1e-10 end; print(eq(math.sin(-9.8)^2 + math.cos(-9.8)^2, 1))";
    oracle_math_tanh_identity =>
        "function eq(a,b) return math.abs(a-b) < 1e-10 end; print(eq(math.tanh(3.5), math.sinh(3.5)/math.cosh(3.5)))";
    oracle_math_type => "print(type(math))";
    oracle_math_function_types => "print(type(math.sin), type(math.random))";

    // OS library oracle tests
    oracle_os_type => "print(type(os))";
    oracle_os_function_types => "print(type(os.clock), type(os.date), type(os.difftime))";
    oracle_os_function_types_2 => "print(type(os.execute), type(os.exit), type(os.getenv))";
    oracle_os_function_types_3 => "print(type(os.remove), type(os.rename), type(os.setlocale))";
    oracle_os_function_types_4 => "print(type(os.time), type(os.tmpname))";
    oracle_os_clock_type => "print(type(os.clock()))";
    oracle_os_time_type => "print(type(os.time()))";
    oracle_os_difftime => "print(os.difftime(100, 50))";
    oracle_os_difftime_default => "print(os.difftime(100))";
    oracle_os_date_utc_epoch => "print(os.date('!%Y-%m-%d %H:%M:%S', 0))";
    oracle_os_date_utc_star_t => "local d = os.date('!*t', 0) \
         print(d.year, d.month, d.day, d.hour, d.min, d.sec, d.wday, d.yday)";
    oracle_os_date_utc_format => "print(os.date('!%H:%M:%S', 3661))";
}

#[test]
fn oracle_os_date_utc_known_timestamp() {
    // 2001-09-09 01:46:40 UTC (1 billion seconds)
    oracle::assert_matches_reference("print(os.date('!%Y-%m-%d %H:%M:%S', 1000000000))");
}

test_cases! { assert_matches_reference;
    oracle_os_date_star_t_roundtrip => "local t = os.time({year=2000, month=6, day=15, hour=12}) \
         local d = os.date('*t', t) \
         local t2 = os.time(d) \
         print(t == t2)";
    oracle_os_time_table => "print(type(os.time({year=2000, month=1, day=1})))";
    oracle_os_time_table_missing_field => "local ok, err = pcall(os.time, {year=2000, month=1}) print(ok, err)";
    oracle_os_getenv_path => "print(os.getenv('PATH') ~= nil)";
    oracle_os_getenv_nonexistent => "print(os.getenv('RILUA_NONEXISTENT_12345'))";
    oracle_os_execute_no_args => "print(os.execute() ~= 0)";
}

#[test]
fn oracle_os_execute_true() {
    let command = if cfg!(windows) { "exit 0" } else { "true" };
    oracle::assert_matches_reference(&format!("print(os.execute('{command}'))"));
}

test_cases! { assert_matches_reference;
    oracle_os_remove_nonexistent => "local a, b, c = os.remove('/tmp/rilua_nonexistent_xyz') \
         print(type(a), type(b), type(c))";
    oracle_os_rename_nonexistent => "local a, b, c = os.rename('/tmp/rilua_no_1', '/tmp/rilua_no_2') \
         print(type(a), type(b), type(c))";
    oracle_os_setlocale_c => "print(os.setlocale('C'))";
    oracle_os_setlocale_query => "print(type(os.setlocale(nil)))";
    oracle_os_setlocale_invalid => "print(os.setlocale('invalid_locale_xyz'))";
    oracle_os_setlocale_category => "print(os.setlocale('C', 'numeric'))";
    oracle_os_tmpname_type => "local n = os.tmpname() print(type(n)) os.remove(n)";

    // Userdata / newproxy
    oracle_newproxy_type => "print(type(newproxy()))";
    oracle_newproxy_true_type => "print(type(newproxy(true)))";
    oracle_newproxy_false_type => "print(type(newproxy(false)))";
    oracle_newproxy_metatable => "local p = newproxy(true) print(type(getmetatable(p)))";
    oracle_newproxy_no_metatable => "print(getmetatable(newproxy()))";

    // I/O library
    oracle_io_type => "print(type(io))";
    oracle_io_type_stdin => "print(io.type(io.stdin))";
    oracle_io_type_stdout => "print(io.type(io.stdout))";
    oracle_io_type_stderr => "print(io.type(io.stderr))";
    oracle_io_type_table => "print(io.type({}))";
    oracle_io_type_nil => "print(io.type(nil))";
    oracle_io_type_number => "print(io.type(42))";
    oracle_io_function_types => "print(type(io.close), type(io.flush), type(io.input), type(io.lines))";
    oracle_io_function_types_2 => "print(type(io.open), type(io.output), type(io.popen))";
    oracle_io_function_types_3 => "print(type(io.read), type(io.tmpfile), type(io.type), type(io.write))";
    oracle_io_write => "io.write('hello world\\n')";
    oracle_io_write_number => "io.write(42) io.write('\\n')";
    oracle_io_write_multi => "io.write('a', 'b', 'c', '\\n')";
    oracle_io_tmpfile_type => "print(io.type(io.tmpfile()))";
    oracle_io_open_nonexistent => "local f, msg, code = io.open('/tmp/__rilua_oracle_no__', 'r') \
         print(f, type(msg), type(code))";
    oracle_io_file_read_write => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('hello\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*l')) \
         f:close() \
         os.remove(name)";
    oracle_io_file_read_all => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('abc\\ndef\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         local s = f:read('*a') \
         print(#s) \
         f:close() \
         os.remove(name)";
    oracle_io_file_read_number => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('3.14 42\\n') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read('*n'), f:read('*n')) \
         f:close() \
         os.remove(name)";
    oracle_io_file_read_bytes => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('hello world') \
         f:close() \
         local f = io.open(name, 'r') \
         print(f:read(5), f:read(6)) \
         f:close() \
         os.remove(name)";
    oracle_io_lines => "local name = os.tmpname() \
         local f = io.open(name, 'w') \
         f:write('a\\nb\\nc\\n') \
         f:close() \
         for line in io.lines(name) do print(line) end";
    oracle_io_popen_echo => "local f = io.popen('echo hello') \
         print(f:read('*l')) \
         f:close()";
    oracle_io_seek => "local f = io.tmpfile() \
         f:write('hello') \
         print(f:seek('cur')) \
         f:seek('set', 0) \
         print(f:read('*a')) \
         f:close()";
    oracle_io_type_closed => "local f = io.tmpfile() \
         f:close() \
         print(io.type(f))";
    oracle_io_input_output_type => "print(io.type(io.input()), io.type(io.output()))";

    // Package library oracle tests
    oracle_package_loaded_type => "print(type(package.loaded))";
    oracle_package_preload_type => "print(type(package.preload))";
    oracle_package_loaders_type => "print(type(package.loaders))";
    oracle_require_string_identity => "print(require('string') == string)";
    oracle_require_math_identity => "print(require('math') == math)";
    oracle_require_table_identity => "print(require('table') == table)";
    oracle_package_config_lines => "local lines = {} \
         for line in package.config:gmatch('[^\\n]+') do \
           lines[#lines + 1] = line \
         end \
         print(#lines) \
         print(lines[1]) \
         print(lines[2]) \
         print(lines[3])";
}

#[test]
fn oracle_require_not_found_message() {
    // Match error behavior: both should fail with similar message format.
    oracle::assert_matches_reference(
        "local ok, err = pcall(require, 'nonexistent_xyz_module') \
         print(ok) \
         print(err:find('not found') ~= nil)",
    );
}

test_cases! { assert_matches_reference;
    oracle_require_caching => "local a = require('string') \
         local b = require('string') \
         print(a == b)";
}

#[test]
fn oracle_package_loadlib_returns_three_values() {
    // PUC-Rio returns (nil, errormsg, "open") because it has dlopen.
    // rilua returns (nil, errormsg, "absent") because it lacks C loading.
    // Only test that 3 values are returned and first is nil.
    oracle::assert_matches_reference(
        "local f, err, kind = package.loadlib('foo', 'bar') \
         print(type(f), type(err), type(kind))",
    );
}

test_cases! { assert_matches_reference;
    oracle_require_type => "print(type(require))";
    oracle_module_type => "print(type(module))";

    // Coroutine library oracle tests
    oracle_coroutine_table_type => "print(type(coroutine))";
    oracle_coroutine_create_type => "print(type(coroutine.create))";
    oracle_coroutine_resume_return => "local co = coroutine.create(function() return 42 end) \
         print(coroutine.resume(co))";
    oracle_coroutine_yield_values => "local co = coroutine.create(function() coroutine.yield(1,2,3) end) \
         print(coroutine.resume(co))";
    oracle_coroutine_dead_resume => "local co = coroutine.create(function() end) \
         coroutine.resume(co) \
         print(coroutine.resume(co))";
    oracle_coroutine_status_cycle => "local co = coroutine.create(function() coroutine.yield() end) \
         print(coroutine.status(co)) \
         coroutine.resume(co) \
         print(coroutine.status(co)) \
         coroutine.resume(co) \
         print(coroutine.status(co))";
    oracle_coroutine_running_main => "print(coroutine.running())";
    oracle_coroutine_wrap_basic => "local f = coroutine.wrap(function() \
           coroutine.yield(10) \
           coroutine.yield(20) \
           return 30 \
         end) \
         print(f()) print(f()) print(f())";
    oracle_coroutine_resume_passes_args => "local co = coroutine.create(function(a,b) return a+b end) \
         print(coroutine.resume(co, 10, 20))";
    oracle_coroutine_resume_to_yield => "local co = coroutine.create(function() \
           local x = coroutine.yield() \
           return x * 2 \
         end) \
         coroutine.resume(co) \
         print(coroutine.resume(co, 21))";
    oracle_coroutine_multiple_return => "local co = coroutine.create(function() return 1,2,3 end) \
         print(coroutine.resume(co))";
    oracle_coroutine_error_in_body => "local co = coroutine.create(function() error('oops') end) \
         local ok, msg = coroutine.resume(co) \
         print(ok, type(msg))";
    oracle_coroutine_require_loaded => "print(require('coroutine') == coroutine)";

    // Debug library oracle tests
    oracle_debug_table_type => "print(type(debug))";
    oracle_debug_getregistry_type => "print(type(debug.getregistry()))";
    oracle_debug_getmetatable_raw => "local t = {} \
         local mt = {__metatable = 'hidden'} \
         setmetatable(t, mt) \
         print(getmetatable(t)) \
         print(debug.getmetatable(t) == mt)";
    oracle_debug_getmetatable_nil => "print(debug.getmetatable({}))";
    oracle_debug_setmetatable_returns_true => "local t = {} \
         print(debug.setmetatable(t, {}))";
    oracle_debug_getinfo_what_s => "local info = debug.getinfo(1, 'S') \
         print(info.what)";
    oracle_debug_getinfo_c_function => "local info = debug.getinfo(print, 'S') \
         print(info.what, info.source)";
    oracle_debug_getinfo_invalid_level => "print(debug.getinfo(100))";
    oracle_debug_getinfo_nups => "local x = 1 \
         local function f() return x end \
         print(debug.getinfo(f, 'u').nups)";
    oracle_debug_getlocal_basic => "local x = 42 \
         local name, val = debug.getlocal(1, 1) \
         print(name, val)";
    oracle_debug_getlocal_out_of_range => "local x = 1 \
         print(debug.getlocal(1, 99))";
    oracle_debug_getupvalue_basic => "local x = 42 \
         local function f() return x end \
         print(debug.getupvalue(f, 1))";
    oracle_debug_getupvalue_out_of_range => "local function f() end \
         print(debug.getupvalue(f, 99))";
    oracle_debug_gethook_stub => "local a, b, c = debug.gethook() \
         print(a, b, c)";
    oracle_debug_traceback_type => "print(type(debug.traceback()))";
}

#[test]
fn oracle_debug_traceback_non_string() {
    // Numbers are treated as string messages in both. Our CLI has one fewer
    // C frame at the bottom (no lua_pcall wrapper), so compare just the
    // message prefix, not the full traceback.
    let rilua = oracle::run_rilua("print(debug.traceback(42))");
    assert!(
        rilua.stdout.starts_with("42\nstack traceback:"),
        "rilua output should start with '42\\nstack traceback:': {:?}",
        rilua.stdout,
    );
}

test_cases! { assert_matches_reference;
    oracle_debug_traceback_nil => "print(debug.traceback(nil))";
    oracle_debug_require_loaded => "print(require('debug') == debug)";
    oracle_debug_getinfo_func_field => "local function foo() end \
         local info = debug.getinfo(foo, 'f') \
         print(info.func == foo)";
    oracle_debug_setmetatable_number => "debug.setmetatable(0, {__tostring = function(n) return 'num:' .. n end}) \
         print(tostring(42)) \
         debug.setmetatable(0, nil)";

    // string.dump / binary chunk oracle tests (Phase 9b)
    oracle_string_dump_roundtrip => "local f = loadstring('return 42'); print(loadstring(string.dump(f))())";
    oracle_string_dump_constants =>
        r#"local f = loadstring("return nil, true, false, 3.14, 'hello'"); print(loadstring(string.dump(f))())"#;
    oracle_string_dump_nested =>
        r#"local f = function() local g = function() return "inner" end; return g() end; print(loadstring(string.dump(f))())"#;
}

#[test]
fn oracle_string_dump_error_nonfunc() {
    // Both should return false + error message; exact wording may differ.
    let rilua = oracle::run_rilua("print(pcall(string.dump, 42))");
    assert!(
        rilua.stdout.starts_with("false"),
        "rilua should fail: {}",
        rilua.stdout
    );
    if let Some(reference) = oracle::run_reference("print(pcall(string.dump, 42))") {
        assert!(
            reference.stdout.starts_with("false"),
            "reference should fail: {}",
            reference.stdout
        );
    }
}

#[test]
fn oracle_string_dump_error_cfunc() {
    // Both should return false + "unable to dump" error; exact wording may differ.
    let rilua = oracle::run_rilua("print(pcall(string.dump, print))");
    assert!(
        rilua.stdout.starts_with("false"),
        "rilua should fail: {}",
        rilua.stdout
    );
    if let Some(reference) = oracle::run_reference("print(pcall(string.dump, print))") {
        assert!(
            reference.stdout.starts_with("false"),
            "reference should fail: {}",
            reference.stdout
        );
    }
}

test_cases! { assert_matches_reference;
    oracle_string_dump_type_check => "local f = function() end; print(type(string.dump(f)))";
    oracle_string_dump_signature =>
        "local f = function() end; local s = string.dump(f); print(string.byte(s,1), string.byte(s,2), string.byte(s,3), string.byte(s,4))";
    oracle_dump_load_exec =>
        r#"local f = loadstring("local x = 10; for i=1,3 do x = x + i end; return x"); local g = loadstring(string.dump(f)); print(g())"#;
    oracle_dump_vararg =>
        r"local f = function(...) return select('#', ...) end; print(loadstring(string.dump(f))(1,2,3))";
    oracle_dump_upvalue_reset =>
        "local x = 10; local f = function() return x end; local g = loadstring(string.dump(f)); print(type(g()))";

    // Error message formatting (Phase 9c)
    oracle_error_msg_call_local => "local x = 1; local ok, msg = pcall(function() x() end); print(msg)";
    oracle_error_msg_call_global => "local ok, msg = pcall(function() foo() end); print(msg)";
    oracle_error_msg_arith_local => "local x = 'hello'; local ok, msg = pcall(function() return x + 1 end); print(msg)";
    oracle_error_msg_index_local => "local x = nil; local ok, msg = pcall(function() return x.y end); print(msg)";
    oracle_error_msg_concat_local => "local x = {}; local ok, msg = pcall(function() return 'a' .. x end); print(msg)";
    oracle_error_msg_len_local => "local x = true; local ok, msg = pcall(function() return #x end); print(msg)";
    oracle_error_msg_call_upvalue =>
        "local x = 1; local ok, msg = pcall(function() return (function() x() end)() end); print(msg)";
    oracle_error_msg_call_field => "local t = {x = 1}; local ok, msg = pcall(function() t.x() end); print(msg)";
}

test_cases! { assert_matches_reference_stderr;
    oracle_traceback_error => "error('boom')";
    oracle_traceback_nested => "function a() error('nested') end; function b() a() end; function c() b() end; c()";
    oracle_traceback_type_error => "function foo() local x = nil; return x + 1 end; foo()";
}

test_cases! { assert_matches_reference;
    oracle_traceback_debug_traceback => "function foo() return debug.traceback('msg', 1) end; print(foo())";
    oracle_traceback_debug_traceback_no_args => "function foo() return debug.traceback() end; print(foo())";
    oracle_error_msg_compare => "local ok, msg = pcall(function() return {} < 1 end); print(msg)";
}
