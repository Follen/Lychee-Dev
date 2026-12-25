//! Standard library: modular implementation of Lua 5.1.1's built-in libraries.

pub mod base;
pub mod coroutine;
pub mod debug;
pub mod io;
pub mod math;
pub mod os;
pub mod package;
pub mod string;
pub mod table;
pub mod taint;
pub mod testlib;

use std::ops::{BitOr, BitOrAssign};

use crate::error::{LuaError, LuaResult};
use crate::vm::closure::{Closure, RustClosure, RustFn};
use crate::vm::debug_info;
use crate::vm::gc::arena::GcRef;
use crate::vm::state::LuaState;
use crate::vm::table::Table;
use crate::vm::value::{Userdata, Val};

use crate::vm::execute::coerce_to_number;

/// A protected Rust-to-Lua call must restore the caller's frame after an error.
#[derive(Clone, Copy)]
struct ProtectedFrame {
    ci: usize,
    n_ccalls: u16,
    call_depth: u16,
}

impl ProtectedFrame {
    fn save(state: &LuaState) -> Self {
        Self {
            ci: state.ci,
            n_ccalls: state.n_ccalls,
            call_depth: state.call_depth,
        }
    }

    fn restore(self, state: &mut LuaState) {
        state.ci = self.ci;
        state.base = state.call_stack[self.ci].base;
        state.n_ccalls = self.n_ccalls;
        state.call_depth = self.call_depth;
        if state.ci < crate::vm::state::MAXCALLS {
            state.ci_overflow = false;
        }
    }

    fn restore_reader(self, state: &mut LuaState, top: usize) {
        state.close_upvalues(top);
        self.restore(state);
        state.top = top;
    }
}

fn take_error_object(state: &mut LuaState, error: &LuaError) -> Val {
    state
        .error_object
        .take()
        .unwrap_or_else(|| Val::Str(state.gc.intern_string(error.to_string().as_bytes())))
}

impl LuaState {
    fn push_result(&mut self, value: Val) -> LuaResult<u32> {
        self.push(value);
        Ok(1)
    }

    fn replace_args_with(&mut self, value: Val) -> LuaResult<u32> {
        self.stack_set(self.base, value);
        self.top = self.base + 1;
        Ok(1)
    }
}

/// Number of arguments passed to the current function.
#[inline]
fn nargs(state: &LuaState) -> usize {
    state.top.saturating_sub(state.base)
}

/// Gets argument at position `n` (0-indexed from first arg).
///
/// Returns `Val::Nil` if `n` is past the actual argument count.
#[inline]
fn arg(state: &LuaState, n: usize) -> Val {
    let idx = state.base + n;
    if idx < state.top {
        state.stack_get(idx)
    } else {
        Val::Nil
    }
}

/// Returns "bad argument" error.
fn bad_argument(name: &str, n: usize, msg: &str) -> LuaError {
    crate::runtime_error(format!("bad argument #{n} to '{name}' ({msg})"))
}

/// Check minimum argument count.
fn check_args(name: &str, state: &LuaState, min: usize) -> LuaResult<()> {
    if nargs(state) < min {
        Err(bad_argument(name, min, "value expected"))
    } else {
        Ok(())
    }
}

/// Extracts a number argument, coercing strings like `luaL_checknumber`.
fn check_number(state: &LuaState, name: &str, n: usize) -> LuaResult<f64> {
    coerce_to_number(arg(state, n), &state.gc)
        .ok_or_else(|| bad_argument(name, n + 1, "number expected"))
}

/// Extracts a string argument as bytes.
fn check_string(state: &LuaState, name: &str, n: usize) -> LuaResult<Vec<u8>> {
    let val = arg(state, n);
    match val {
        Val::Str(r) => state
            .gc
            .string_arena
            .get(r)
            .map(|s| s.data().to_vec())
            .ok_or_else(|| bad_argument(name, n + 1, "string expected")),
        Val::Num(_) => Ok(format!("{val}").into_bytes()),
        _ => Err(bad_argument(name, n + 1, "string expected")),
    }
}

/// Extracts an optional string argument. Returns `None` for nil/absent.
fn opt_string(state: &LuaState, name: &str, n: usize) -> LuaResult<Option<Vec<u8>>> {
    if nargs(state) <= n || matches!(arg(state, n), Val::Nil) {
        Ok(None)
    } else {
        check_string(state, name, n).map(Some)
    }
}

// StdLib bitflags for selective library loading

/// Bitflag set for selecting which standard libraries to load.
///
/// Combines with `|` for ergonomic selective loading:
///
/// ```rust
/// use lychee_lua_vm::{Lua, StdLib};
///
/// let lua = Lua::new_with(StdLib::BASE | StdLib::STRING | StdLib::TABLE).unwrap();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdLib(u16);

impl StdLib {
    /// Base library: `print`, `type`, `tostring`, `error`, `pcall`, etc.
    pub const BASE: Self = Self(1 << 0);
    /// String library: `string.format`, `string.find`, etc.
    pub const STRING: Self = Self(1 << 1);
    /// Table library: `table.insert`, `table.sort`, etc.
    pub const TABLE: Self = Self(1 << 2);
    /// Math library: `math.sin`, `math.random`, etc.
    pub const MATH: Self = Self(1 << 3);
    /// I/O library: `io.open`, `io.read`, etc.
    pub const IO: Self = Self(1 << 4);
    /// OS library: `os.time`, `os.clock`, etc.
    pub const OS: Self = Self(1 << 5);
    /// Debug library: `debug.getinfo`, `debug.traceback`, etc.
    pub const DEBUG: Self = Self(1 << 6);
    /// Package library: `require`, `module`, `package.path`, etc.
    pub const PACKAGE: Self = Self(1 << 7);
    /// Coroutine library: `coroutine.create`, `coroutine.resume`, etc.
    pub const COROUTINE: Self = Self(1 << 8);
    /// Test library: internal VM introspection (`T` global table).
    /// Not included in ALL; must be explicitly requested.
    pub const TEST: Self = Self(1 << 9);
    /// No libraries.
    pub const NONE: Self = Self(0);
    /// All standard libraries (excludes TEST).
    pub const ALL: Self = Self(
        Self::BASE.0
            | Self::STRING.0
            | Self::TABLE.0
            | Self::MATH.0
            | Self::IO.0
            | Self::OS.0
            | Self::DEBUG.0
            | Self::PACKAGE.0
            | Self::COROUTINE.0,
    );

    /// Returns true if `self` contains all flags in `other`.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for StdLib {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for StdLib {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Registers all standard library functions into the global table.
///
/// Equivalent to `open_libs_selective(state, StdLib::ALL)`.
pub fn open_libs(state: &mut LuaState) -> LuaResult<()> {
    open_libs_selective(state, StdLib::ALL)
}

/// Registers selected standard libraries into the global table.
///
/// Only loads libraries whose flags are set in `libs`. The package library
/// is always loaded last (when requested) because it populates
/// `package.loaded` with the other library tables.
pub fn open_libs_selective(state: &mut LuaState, libs: StdLib) -> LuaResult<()> {
    if libs.contains(StdLib::BASE) {
        open_base_lib(state)?;
    }
    if libs.contains(StdLib::STRING) {
        open_string_lib(state)?;
    }
    if libs.contains(StdLib::TABLE) {
        open_table_lib(state)?;
    }
    if libs.contains(StdLib::MATH) {
        open_math_lib(state)?;
    }
    if libs.contains(StdLib::OS) {
        open_os_lib(state)?;
    }
    if libs.contains(StdLib::IO) {
        io::open_io_lib(state)?;
    }
    if libs.contains(StdLib::COROUTINE) {
        open_coroutine_lib(state)?;
    }
    if libs.contains(StdLib::DEBUG) {
        open_debug_lib(state)?;
    }
    if libs.contains(StdLib::BASE) || libs.contains(StdLib::DEBUG) {
        taint::register_taint_api(state)?;
    }
    // Package must be last: populates package.loaded with other libs.
    if libs.contains(StdLib::PACKAGE) {
        package::open_package_lib(state)?;
    }
    // Test library is not in ALL; must be explicitly requested.
    if libs.contains(StdLib::TEST) {
        open_test_lib(state)?;
    }
    Ok(())
}

/// Registers the base library: global functions, `_G`, `_VERSION`.
///
/// Follows PUC-Rio's `luaopen_base` pattern from `lbaselib.c`.
fn open_base_lib(state: &mut LuaState) -> LuaResult<()> {
    register_functions(
        state,
        state.global,
        &[
            ("print", base::lua_print),
            ("tostring", base::lua_tostring),
            ("tonumber", base::lua_tonumber),
            ("assert", base::lua_assert),
            ("error", base::lua_error),
            ("pcall", base::lua_pcall),
            ("xpcall", base::lua_xpcall),
            ("setmetatable", base::lua_setmetatable),
            ("getmetatable", base::lua_getmetatable),
            ("rawget", base::lua_rawget),
            ("rawset", base::lua_rawset),
            ("rawequal", base::lua_rawequal),
            ("select", base::lua_select),
            ("unpack", base::lua_unpack),
            ("next", base::lua_next),
            ("ipairs", base::lua_ipairs),
            ("loadstring", base::lua_loadstring),
            ("loadfile", base::lua_loadfile),
            ("dofile", base::lua_dofile),
            ("load", base::lua_load),
            ("collectgarbage", base::lua_collectgarbage),
            ("setfenv", base::lua_setfenv),
            ("getfenv", base::lua_getfenv),
            ("newproxy", base::lua_newproxy),
            ("gcinfo", base::lua_gcinfo),
        ],
    )?;
    register_table_fn_leaf(state, state.global, "type", base::lua_type)?;
    register_table_fn_leaf(state, state.global, "pairs", base::lua_pairs)?;

    // Global values: _G (self-referential) and _VERSION.
    register_global_val(state, "_G", Val::Table(state.global))?;
    let version_str = state.gc.intern_string_static(b"Lua 5.1");
    register_global_val(state, "_VERSION", Val::Str(version_str))?;

    Ok(())
}

/// Registers the table library as `table` global.
///
/// Follows PUC-Rio's `luaopen_table` pattern from `ltablib.c`.
fn open_table_lib(state: &mut LuaState) -> LuaResult<()> {
    let table_table = library_table(
        state,
        &[
            ("concat", table::tab_concat),
            ("foreach", table::tab_foreach),
            ("foreachi", table::tab_foreachi),
            ("getn", table::tab_getn),
            ("insert", table::tab_insert),
            ("maxn", table::tab_maxn),
            ("remove", table::tab_remove),
            ("setn", table::tab_setn),
            ("sort", table::tab_sort),
        ],
    )?;
    register_global_val(state, "table", Val::Table(table_table))?;
    Ok(())
}

/// Registers the math library as `math` global.
///
/// Follows PUC-Rio's `luaopen_math` pattern from `lmathlib.c`:
/// 28 functions + `math.pi` + `math.huge` + `math.mod` alias.
fn open_math_lib(state: &mut LuaState) -> LuaResult<()> {
    let math_table = library_table(
        state,
        &[
            ("abs", math::math_abs),
            ("acos", math::math_acos),
            ("asin", math::math_asin),
            ("atan", math::math_atan),
            ("atan2", math::math_atan2),
            ("ceil", math::math_ceil),
            ("cos", math::math_cos),
            ("cosh", math::math_cosh),
            ("deg", math::math_deg),
            ("exp", math::math_exp),
            ("floor", math::math_floor),
            ("fmod", math::math_fmod),
            ("frexp", math::math_frexp),
            ("ldexp", math::math_ldexp),
            ("log", math::math_log),
            ("log10", math::math_log10),
            ("max", math::math_max),
            ("min", math::math_min),
            ("modf", math::math_modf),
            ("pow", math::math_pow),
            ("rad", math::math_rad),
            ("random", math::math_random),
            ("randomseed", math::math_randomseed),
            ("sin", math::math_sin),
            ("sinh", math::math_sinh),
            ("sqrt", math::math_sqrt),
            ("tan", math::math_tan),
            ("tanh", math::math_tanh),
            ("mod", math::math_fmod),
        ],
    )?;

    // Constants: math.pi and math.huge.
    let pi_key = state.gc.intern_string_static(b"pi");
    let huge_key = state.gc.intern_string_static(b"huge");
    let mt = state
        .gc
        .tables
        .get_mut(math_table)
        .ok_or_else(|| crate::runtime_error("math table not found"))?;
    mt.raw_set(
        Val::Str(pi_key),
        Val::Num(std::f64::consts::PI),
        &state.gc.string_arena,
    )?;
    mt.raw_set(
        Val::Str(huge_key),
        Val::Num(f64::INFINITY),
        &state.gc.string_arena,
    )?;

    register_global_val(state, "math", Val::Table(math_table))?;
    Ok(())
}

/// Registers the OS library as `os` global.
///
/// Follows PUC-Rio's `luaopen_os` pattern from `loslib.c`:
/// 11 functions.
fn open_os_lib(state: &mut LuaState) -> LuaResult<()> {
    let os_table = library_table(
        state,
        &[
            ("clock", os::os_clock),
            ("date", os::os_date),
            ("difftime", os::os_difftime),
            ("execute", os::os_execute),
            ("exit", os::os_exit),
            ("getenv", os::os_getenv),
            ("remove", os::os_remove),
            ("rename", os::os_rename),
            ("setlocale", os::os_setlocale),
            ("time", os::os_time),
            ("tmpname", os::os_tmpname),
        ],
    )?;

    register_global_val(state, "os", Val::Table(os_table))?;
    Ok(())
}

/// Registers the string library as `string` global and sets up the string
/// type metatable so that `("hello"):upper()` method syntax works.
///
/// Follows PUC-Rio's `luaopen_string` + `createmetatable` pattern from
/// `lstrlib.c`.
fn open_string_lib(state: &mut LuaState) -> LuaResult<()> {
    // Create the string library table and populate it with functions.
    let string_table = library_table(
        state,
        &[
            ("len", string::str_len),
            ("byte", string::str_byte),
            ("char", string::str_char),
            ("sub", string::str_sub),
            ("rep", string::str_rep),
            ("reverse", string::str_reverse),
            ("lower", string::str_lower),
            ("upper", string::str_upper),
            ("format", string::str_format),
            ("find", string::str_find),
            ("match", string::str_match),
            ("gmatch", string::str_gmatch),
            ("gsub", string::str_gsub),
            ("dump", string::str_dump),
        ],
    )?;
    register_table_fn_leaf(state, string_table, "sub", string::str_sub_leaf)?;
    // LUA_COMPAT_GFIND: string.gfind = string.gmatch (same closure object).
    // PUC-Rio copies the value via lua_getfield/lua_setfield so gfind == gmatch.
    let gmatch_key = state.gc.intern_string_static(b"gmatch");
    let gfind_key = state.gc.intern_string_static(b"gfind");
    let gmatch_val = state.gc.tables.get(string_table).map_or(Val::Nil, |t| {
        t.get(Val::Str(gmatch_key), &state.gc.string_arena)
    });
    if let Some(t) = state.gc.tables.get_mut(string_table) {
        t.raw_set(Val::Str(gfind_key), gmatch_val, &state.gc.string_arena)?;
    }

    // Register as global "string".
    register_global_val(state, "string", Val::Table(string_table))?;

    // Create a metatable for the string type: { __index = string_table }.
    // This enables method syntax: ("hello"):upper() resolves via __index.
    let mt = state.gc.alloc_table(Table::new());
    let index_key = state.gc.intern_string_static(b"__index");
    let mt_table = state
        .gc
        .tables
        .get_mut(mt)
        .ok_or_else(|| crate::runtime_error("string metatable not found"))?;
    mt_table.raw_set(
        Val::Str(index_key),
        Val::Table(string_table),
        &state.gc.string_arena,
    )?;

    // Set the string type metatable (type tag 3 = String).
    state.gc.type_metatables[3] = Some(mt);

    Ok(())
}

/// Registers the coroutine library as `coroutine` global.
///
/// Follows PUC-Rio's `luaopen_base` coroutine registration from `lbaselib.c`.
fn open_coroutine_lib(state: &mut LuaState) -> LuaResult<()> {
    let co_table = library_table(
        state,
        &[
            ("create", coroutine::co_create),
            ("resume", coroutine::co_resume),
            ("yield", coroutine::co_yield),
            ("wrap", coroutine::co_wrap),
            ("status", coroutine::co_status),
            ("running", coroutine::co_running),
        ],
    )?;

    register_global_val(state, "coroutine", Val::Table(co_table))?;
    Ok(())
}

/// Registers the test library as `T` global table.
///
/// Provides internal VM introspection functions used by PUC-Rio's test suite.
/// Not included in `StdLib::ALL`; must be explicitly loaded via `StdLib::TEST`.
fn open_test_lib(state: &mut LuaState) -> LuaResult<()> {
    let t_table = library_table(
        state,
        &[
            ("querytab", testlib::t_querytab),
            ("hash", testlib::t_hash),
            ("int2fb", testlib::t_int2fb),
            ("log2", testlib::t_log2),
            ("listcode", testlib::t_listcode),
            ("setyhook", testlib::t_setyhook),
            ("resume", testlib::t_resume),
            ("d2s", testlib::t_d2s),
            ("s2d", testlib::t_s2d),
            ("testC", testlib::t_testc),
            ("newuserdata", testlib::t_newuserdata),
            ("udataval", testlib::t_udataval),
            ("pushuserdata", testlib::t_pushuserdata),
            ("ref", testlib::t_ref),
            ("unref", testlib::t_unref),
            ("getref", testlib::t_getref),
            ("upvalue", testlib::t_upvalue),
            ("checkmemory", testlib::t_checkmemory),
            ("gsub", testlib::t_gsub),
            ("doonnewstack", testlib::t_doonnewstack),
            ("newstate", testlib::t_newstate),
            ("closestate", testlib::t_closestate),
            ("doremote", testlib::t_doremote),
            ("loadlib", testlib::t_loadlib),
            ("totalmem", testlib::t_totalmem),
        ],
    )?;

    register_global_val(state, "T", Val::Table(t_table))?;
    Ok(())
}

/// Registers an arbitrary value in the global table.
fn register_global_val(state: &mut LuaState, name: &str, val: Val) -> LuaResult<()> {
    let key_ref = state.gc.intern_string(name.as_bytes());
    let key = Val::Str(key_ref);
    let global = state.global;
    let table = state
        .gc
        .tables
        .get_mut(global)
        .ok_or_else(|| crate::runtime_error("global table not found"))?;
    table.raw_set(key, val, &state.gc.string_arena)?;
    Ok(())
}

/// Registers the debug library as `debug` global.
///
/// Follows PUC-Rio's `luaopen_debug` pattern from `ldblib.c`.
fn open_debug_lib(state: &mut LuaState) -> LuaResult<()> {
    let debug_table = library_table(
        state,
        &[
            ("debug", debug::db_debug),
            ("getfenv", debug::db_getfenv),
            ("gethook", debug::db_gethook),
            ("getinfo", debug::db_getinfo),
            ("getlocal", debug::db_getlocal),
            ("getregistry", debug::db_getregistry),
            ("getmetatable", debug::db_getmetatable),
            ("getupvalue", debug::db_getupvalue),
            ("setfenv", debug::db_setfenv),
            ("sethook", debug::db_sethook),
            ("setlocal", debug::db_setlocal),
            ("setmetatable", debug::db_setmetatable),
            ("setupvalue", debug::db_setupvalue),
            ("traceback", debug::db_traceback),
        ],
    )?;

    register_global_val(state, "debug", Val::Table(debug_table))?;
    Ok(())
}

fn register_functions(
    state: &mut LuaState,
    table: GcRef<Table>,
    functions: &[(&str, RustFn)],
) -> LuaResult<()> {
    for &(name, function) in functions {
        register_table_fn(state, table, name, function)?;
    }
    Ok(())
}

fn library_table(state: &mut LuaState, functions: &[(&str, RustFn)]) -> LuaResult<GcRef<Table>> {
    let table = state.gc.alloc_table(Table::with_sizes(0, functions.len()));
    register_functions(state, table, functions)?;
    Ok(table)
}

/// Creates a `RustClosure` and sets it in an arbitrary table.
fn register_table_fn(
    state: &mut LuaState,
    table_ref: GcRef<Table>,
    name: &str,
    func: RustFn,
) -> LuaResult<()> {
    register_table_fn_with_leaf(state, table_ref, name, func, false)
}

/// Creates a leaf-eligible `RustClosure` and sets it in an arbitrary table.
fn register_table_fn_leaf(
    state: &mut LuaState,
    table_ref: GcRef<Table>,
    name: &str,
    func: RustFn,
) -> LuaResult<()> {
    register_table_fn_with_leaf(state, table_ref, name, func, true)
}

fn register_table_fn_with_leaf(
    state: &mut LuaState,
    table_ref: GcRef<Table>,
    name: &str,
    func: RustFn,
    leaf: bool,
) -> LuaResult<()> {
    let closure = Closure::Rust(if leaf {
        RustClosure::new_leaf(func, name)
    } else {
        RustClosure::new(func, name)
    });
    let closure_ref = state.gc.alloc_closure(closure);

    let key_ref = state.gc.intern_string(name.as_bytes());
    let key = Val::Str(key_ref);
    let val = Val::Function(closure_ref);

    let table = state
        .gc
        .tables
        .get_mut(table_ref)
        .ok_or_else(|| crate::runtime_error("table not found for function registration"))?;
    table.raw_set(key, val, &state.gc.string_arena)?;

    Ok(())
}

// Registry helpers for named metatables (used by I/O library, etc.)

/// Creates or fetches a named metatable from the registry.
///
/// If the registry already has a table at `name`, returns it. Otherwise
/// creates a new table, stores it in the registry at `name`, and returns it.
///
/// Matches PUC-Rio's `luaL_newmetatable` from `lauxlib.c`.
pub fn new_metatable(state: &mut LuaState, name: &str) -> LuaResult<GcRef<Table>> {
    // Check if the name is already in the registry.
    if let Some(existing) = get_registry_metatable(state, name) {
        return Ok(existing);
    }

    // Create a new table and store it in the registry.
    let mt = state.gc.alloc_table(Table::new());
    let key_ref = state.gc.intern_string(name.as_bytes());
    let registry = state.registry;
    let reg_table = state
        .gc
        .tables
        .get_mut(registry)
        .ok_or_else(|| crate::runtime_error("registry not found"))?;
    reg_table.raw_set(Val::Str(key_ref), Val::Table(mt), &state.gc.string_arena)?;
    // A named metatable can be created after this cycle has marked the registry.
    state.gc.barrier_back(registry);
    Ok(mt)
}

/// Looks up a named metatable in the registry.
///
/// Returns `Some(table_ref)` if found, `None` otherwise. Uses `intern_string`
/// to find the key (idempotent -- returns the existing interned string).
///
/// Matches PUC-Rio's `luaL_getmetatable` macro from `lauxlib.h`.
pub fn get_registry_metatable(state: &mut LuaState, name: &str) -> Option<GcRef<Table>> {
    let key_ref = state.gc.intern_string(name.as_bytes());
    let registry = state.gc.tables.get(state.registry)?;
    let val = registry.get_str(key_ref, &state.gc.string_arena);
    match val {
        Val::Table(r) => Some(r),
        _ => None,
    }
}

/// Formats a "bad argument" error with function name resolution.
///
/// Takes a 1-based argument number and an error message. Resolves the
/// function name from the current call frame via `getfuncname`. Handles
/// method calls by decrementing `narg` and using "calling 'name' on bad self"
/// for self-argument errors.
///
/// Matches PUC-Rio's `luaL_argerror` from `lauxlib.c`.
pub fn arg_error(state: &LuaState, narg: usize, msg: &str) -> LuaError {
    let name_info = debug_info::getfuncname(state, state.ci, &state.gc.string_arena);

    let message = match name_info {
        Some(("method", ref name)) => {
            let adjusted = narg.saturating_sub(1);
            if adjusted == 0 {
                format!("calling '{name}' on bad self ({msg})")
            } else {
                format!("bad argument #{adjusted} to '{name}' ({msg})")
            }
        }
        Some((_, ref name)) => {
            format!("bad argument #{narg} to '{name}' ({msg})")
        }
        None => {
            format!("bad argument #{narg} to '?' ({msg})")
        }
    };

    crate::runtime_error(message)
}

/// Formats a type mismatch error with "no value" for missing arguments.
///
/// Takes a 0-based argument index and the expected type name. Checks whether
/// the argument slot exists on the stack: if not, reports "no value" instead
/// of "nil". Wraps the inner message via `arg_error`.
///
/// Matches PUC-Rio's `luaL_typerror` from `lauxlib.c`.
pub fn type_error(state: &LuaState, arg_idx: usize, expected: &str) -> LuaError {
    let actual = if state.base + arg_idx < state.top {
        state.stack_get(state.base + arg_idx).type_name()
    } else {
        "no value"
    };

    let msg = format!("{expected} expected, got {actual}");
    arg_error(state, arg_idx + 1, &msg)
}

/// Validates that the argument at `arg_num` (0-based) is a userdata with
/// the named metatable from the registry.
///
/// Returns the userdata `GcRef` on success. On failure, produces an error
/// with `arg_error` formatting including "no value" for missing arguments.
///
/// Matches PUC-Rio's `luaL_checkudata` from `lauxlib.c`.
pub fn check_userdata(
    state: &mut LuaState,
    arg_num: usize,
    name: &str,
) -> LuaResult<GcRef<Userdata>> {
    let val = if state.base + arg_num < state.top {
        state.stack_get(state.base + arg_num)
    } else {
        return Err(type_error(state, arg_num, name));
    };

    let Val::Userdata(ud_ref) = val else {
        return Err(type_error(state, arg_num, name));
    };

    let expected_mt = get_registry_metatable(state, name);
    let actual_mt = state.gc.userdata.get(ud_ref).and_then(Userdata::metatable);

    match (expected_mt, actual_mt) {
        (Some(expected), Some(actual)) if expected == actual => Ok(ud_ref),
        _ => Err(type_error(state, arg_num, name)),
    }
}
