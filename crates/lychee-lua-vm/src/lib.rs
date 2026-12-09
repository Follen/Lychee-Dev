// Copyright (c) 2023-2026 Daniel S. Reichenbach and WoW Emulation Contributors
//! Lychee Lua VM — Lua 5.1.1 implemented in Rust.
//!
//! A from-scratch implementation targeting behavioral equivalence with
//! the PUC-Rio reference interpreter. Designed for embedding in Rust
//! applications, with a focus on the World of Warcraft addon variant.
//!
//! # Architecture
//!
//! Pipeline: Source -> Lexer -> Parser -> AST -> Compiler -> Proto -> VM
//!
//! # Usage
//!
//! ```rust
//! use lychee_lua_vm::{Lua, LuaApiMut};
//!
//! let mut lua = Lua::new().unwrap();
//! lua.exec("print(1 + 2)").unwrap();
//!
//! lua.set_global("x", 42.0).unwrap();
//! let x: f64 = lua.global("x").unwrap();
//! assert_eq!(x, 42.0);
//! ```

pub mod api;
pub mod compiler;
pub mod conversion;
pub mod error;
pub mod handles;
pub(crate) mod platform;
pub mod stdlib;
pub mod table_security;
pub mod vm;

// Re-exports for public API.
pub use api::{LuaApi, LuaApiMut};
pub use conversion::{FromLua, FromLuaMulti, IntoLua, IntoLuaMulti};
pub use error::{LuaError, LuaResult, RuntimeError, runtime_error};
pub use handles::{AnyUserData, Function, Table, Thread};
pub use stdlib::StdLib;
pub use vm::closure::RustFn;
pub use vm::proto::ProtoRef;
pub use vm::state::ThreadStatus;
pub use vm::value::Val;

use vm::callinfo::LUA_MULTRET;
use vm::closure::{Closure, LuaClosure};
use vm::execute::{CallResult, execute};
use vm::proto::Proto;
use vm::state::{Gc, LuaState};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Source revision of the upstream rilua interpreter.
pub const UPSTREAM_REVISION: &str = "dfb33a0df6e0e3d085c461e1506bec27ac0f642e";

/// A thread-safe cancellation flag for one Lua interpreter and its coroutines.
#[derive(Clone, Debug)]
pub struct CancelHandle(Arc<AtomicBool>);

impl CancelHandle {
    fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    /// Interrupt execution at the next VM dispatch. Cancellation persists until reset.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Allow the interpreter to execute again.
    pub fn reset(&self) {
        self.0.store(false, Ordering::Relaxed);
    }

    /// Return whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// Lua struct: high-level embedding API
// ---------------------------------------------------------------------------

/// A Lua interpreter instance.
///
/// Owns the full VM state including value stack, call stack, GC heap,
/// and global table. All interaction with Lua values goes through this
/// struct.
pub struct Lua {
    state: LuaState,
}

impl LuaApi for Lua {
    fn state(&self) -> &LuaState {
        &self.state
    }
}

impl LuaApiMut for Lua {
    fn state_mut(&mut self) -> &mut LuaState {
        &mut self.state
    }
}

// SAFETY: With the `send` feature enabled, all fields of `LuaState` are
// `Send`-safe:
// - `ProtoRef` is `Arc<Proto>` (Send + Sync)
// - `UserDataBox` is `Box<dyn Any + Send>` (Send)
// - `GcRef<T>` is two `u32` indices + PhantomData (Send)
// - `Gc` contains `Arena<T>` (Vec of owned data) and `StringTable` (HashMap)
// - `IoFile` has `unsafe impl Send` (FILE* can be transferred between threads)
// - All other fields are primitives, `Vec<Val>`, `Vec<CallInfo>`, etc.
//
// `Lua` requires `&mut self` for all operations, preventing concurrent access.
// This impl enables embedding rilua in frameworks (e.g., bevy_mod_scripting)
// that store script contexts behind a Mutex.
#[cfg(feature = "send")]
#[allow(unsafe_code)]
unsafe impl Send for Lua {}

impl Lua {
    /// Return a handle that can interrupt this VM from another thread.
    pub fn cancel_handle(&self) -> CancelHandle {
        self.state.cancel.clone()
    }

    /// Interrupt this VM and its coroutines until cleared.
    pub fn interrupt(&self) {
        self.state.cancel.cancel();
    }

    /// Clear a previous interrupt request.
    pub fn clear_interrupt(&self) {
        self.state.cancel.reset();
    }

    /// Set the maximum cumulative VM dispatch count. `None` removes the limit.
    /// The count is preserved. Reset it to start a fresh budget.
    pub fn set_instruction_budget(&mut self, max_instructions: Option<u64>) {
        self.state.instruction_limit = max_instructions;
    }

    /// Return the number of instructions dispatched since the last reset.
    pub fn instruction_count(&self) -> u64 {
        self.state.instruction_count
    }

    /// Start counting from zero while retaining the configured limit.
    pub fn reset_instruction_count(&mut self) {
        self.state.instruction_count = 0;
    }

    /// Creates a new Lua state with all standard libraries loaded.
    pub fn new() -> LuaResult<Self> {
        let mut lua = Self {
            state: LuaState::new(),
        };
        stdlib::open_libs(&mut lua.state)?;
        Ok(lua)
    }

    /// Creates a new Lua state with no libraries loaded.
    ///
    /// The state has a global table and registry but no standard
    /// functions (`print`, `type`, etc.) are available.
    pub fn new_empty() -> Self {
        Self {
            state: LuaState::new(),
        }
    }

    /// Creates a new Lua state with selected standard libraries.
    ///
    /// ```rust
    /// use lychee_lua_vm::{Lua, StdLib};
    ///
    /// let lua = Lua::new_with(StdLib::BASE | StdLib::STRING).unwrap();
    /// ```
    pub fn new_with(libs: StdLib) -> LuaResult<Self> {
        let mut lua = Self {
            state: LuaState::new(),
        };
        stdlib::open_libs_selective(&mut lua.state, libs)?;
        Ok(lua)
    }

    // -----------------------------------------------------------------------
    // Execution
    // -----------------------------------------------------------------------

    /// Compiles and executes a Lua source string.
    ///
    /// The chunk name is set to `"=(string)"`.
    pub fn exec(&mut self, source: &str) -> LuaResult<()> {
        self.exec_bytes(source.as_bytes(), "=(string)")
    }

    /// Compiles and executes Lua source bytes with a given chunk name.
    ///
    /// Source is `&[u8]` because Lua files may contain arbitrary byte
    /// sequences (e.g. `\0`, `\255` in string literals).
    pub fn exec_bytes(&mut self, source: &[u8], name: &str) -> LuaResult<()> {
        let proto = compile_or_undump(source, name)?;
        self.run_proto(proto)
    }

    /// Reads a file and executes its contents as a Lua chunk.
    ///
    /// The chunk name is set to `@<path>` following PUC-Rio convention.
    pub fn exec_file(&mut self, path: &str) -> LuaResult<()> {
        let source = std::fs::read(path).map_err(|e| {
            LuaError::Runtime(RuntimeError {
                message: format!("cannot open {path}: {e}"),
                level: 0,
                traceback: vec![],
            })
        })?;
        let name = format!("@{path}");
        self.exec_bytes(&source, &name)
    }

    // -----------------------------------------------------------------------
    // Calling loaded functions
    // -----------------------------------------------------------------------

    /// Calls a loaded `Function` handle with arguments and returns results.
    ///
    /// Sets up the stack: push function, push args, precall, execute,
    /// collect results. Used by the REPL to execute loaded chunks and
    /// print results, and by `-l` to call `require`.
    pub fn call_function(&mut self, func: &Function, args: &[Val]) -> LuaResult<Vec<Val>> {
        // Push the function at the current top.
        let func_idx = self.state.top;
        self.state.ensure_stack(func_idx + 1 + args.len());
        self.state.stack_set(func_idx, Val::Function(func.0));
        self.state.top = func_idx + 1;

        // Push arguments.
        for arg in args {
            let top = self.state.top;
            self.state.stack_set(top, *arg);
            self.state.top = top + 1;
        }

        // Save the base index so we know where results land.
        let save_base = self.state.base;
        let save_ci = self.state.ci;
        self.state.base = func_idx + 1;

        // Call with LUA_MULTRET to get all results.
        let result = match self.state.precall(func_idx, LUA_MULTRET) {
            Ok(CallResult::Lua) => execute(&mut self.state),
            Ok(CallResult::Rust) => Ok(()),
            Err(err) => Err(err),
        };

        if let Err(err) = result {
            self.state.close_upvalues(func_idx);
            self.state.top = func_idx;
            self.state.base = save_base;
            self.state.ci = save_ci;
            if self.state.ci < vm::state::MAXCALLS {
                self.state.ci_overflow = false;
            }
            return Err(err);
        }

        // Collect results: they're at func_idx..self.state.top.
        let results: Vec<Val> = (func_idx..self.state.top)
            .map(|i| self.state.stack_get(i))
            .collect();

        // Restore state.
        self.state.top = func_idx;
        self.state.base = save_base;

        Ok(results)
    }

    /// Calls a loaded `Function` handle, appending a stack traceback on error.
    ///
    /// Identical to `call_function` but on runtime error, generates a
    /// `debug.traceback`-style stack trace and appends it to the error
    /// message. Used by the CLI to match PUC-Rio's `docall` pattern
    /// where a C traceback function is the `lua_pcall` error handler.
    ///
    /// Because rilua uses `Result`-based errors (no `longjmp`), the call
    /// stack is still intact after an error, so we generate the traceback
    /// after the fact instead of through an error handler function.
    pub fn call_function_traced(&mut self, func: &Function, args: &[Val]) -> LuaResult<Vec<Val>> {
        // Push the function at the current top.
        let func_idx = self.state.top;
        self.state.ensure_stack(func_idx + 1 + args.len());
        self.state.stack_set(func_idx, Val::Function(func.0));
        self.state.top = func_idx + 1;

        // Push arguments.
        for arg in args {
            let top = self.state.top;
            self.state.stack_set(top, *arg);
            self.state.top = top + 1;
        }

        // Save the base index so we know where results land.
        let save_base = self.state.base;
        let save_ci = self.state.ci;
        self.state.base = func_idx + 1;

        // Call with LUA_MULTRET to get all results.
        let result = match self.state.precall(func_idx, LUA_MULTRET) {
            Ok(CallResult::Lua) => execute(&mut self.state),
            Ok(CallResult::Rust) => Ok(()),
            Err(e) => Err(e),
        };

        match result {
            Ok(()) => {
                // Collect results: they're at func_idx..self.state.top.
                let results: Vec<Val> = (func_idx..self.state.top)
                    .map(|i| self.state.stack_get(i))
                    .collect();

                // Restore state.
                self.state.top = func_idx;
                self.state.base = save_base;

                Ok(results)
            }
            Err(e) => {
                // Generate traceback while the call stack is still intact.
                let msg = e.to_string();
                let traceback = stdlib::debug::generate_traceback(&self.state, &msg, 0);

                // Close captures before discarding the failed call's stack slots.
                self.state.close_upvalues(func_idx);
                self.state.top = func_idx;
                self.state.base = save_base;
                self.state.ci = save_ci;

                Err(LuaError::Runtime(RuntimeError {
                    message: traceback,
                    level: 0,
                    traceback: vec![],
                }))
            }
        }
    }

    // -----------------------------------------------------------------------
    // File loading
    // -----------------------------------------------------------------------

    /// Reads a file (or stdin if `None`) and compiles it, returning a
    /// function handle.
    ///
    /// The chunk name is set to `@path` for files, or `=stdin` for stdin.
    /// Handles the shebang line (`#!`) that may appear in executable
    /// Lua scripts.
    pub fn load_file(&mut self, path: Option<&str>) -> LuaResult<Function> {
        let (source, name) = if let Some(p) = path {
            let bytes = std::fs::read(p).map_err(|e| {
                LuaError::Runtime(RuntimeError {
                    message: format!("cannot open {p}: {e}"),
                    level: 0,
                    traceback: vec![],
                })
            })?;
            let name = format!("@{p}");
            (bytes, name)
        } else {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes).map_err(|e| {
                LuaError::Runtime(RuntimeError {
                    message: format!("cannot read stdin: {e}"),
                    level: 0,
                    traceback: vec![],
                })
            })?;
            (bytes, "=stdin".to_string())
        };
        self.load_bytes(&source, &name)
    }

    /// Returns the next key-value pair after `key` in the table.
    ///
    /// Pass `Val::Nil` to start iteration. Returns `None` when the
    /// table is exhausted. This mirrors PUC-Rio's `lua_next`.
    pub fn table_next(&self, table: &Table, key: Val) -> LuaResult<Option<(Val, Val)>> {
        crate::table_security::check_table_access(
            &self.state,
            table.0,
            Some(key),
            crate::table_security::TableAccess::Iterate,
        )?;
        let t = self.state.gc.tables.get(table.0).ok_or_else(|| {
            LuaError::Runtime(RuntimeError {
                message: "table has been collected".into(),
                level: 0,
                traceback: vec![],
            })
        })?;
        t.next(key, &self.state.gc.string_arena)
    }

    /// Returns the byte content of a `Val::Str`.
    ///
    /// Returns `None` if the value is not a string or the string has
    /// been collected.
    pub fn val_as_bytes(&self, val: Val) -> Option<&[u8]> {
        if let Val::Str(str_ref) = val {
            self.state
                .gc
                .string_arena
                .get(str_ref)
                .map(vm::string::LuaString::data)
        } else {
            None
        }
    }

    /// Borrows a typed value from a userdata handle.
    ///
    /// Returns `None` if the stored type is not `T` or the userdata has
    /// been collected.
    pub fn borrow_userdata<T: std::any::Any>(&self, ud: &AnyUserData) -> Option<&T> {
        ud.borrow::<T>(&self.state)
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    /// Patches string constants, creates a main closure, and executes it.
    fn run_proto(&mut self, proto: ProtoRef) -> LuaResult<()> {
        let mut proto = ProtoRef::try_unwrap(proto).unwrap_or_else(|rc| (*rc).clone());
        prepare_loaded_proto(&mut self.state, &mut proto);
        let proto = ProtoRef::new(proto);

        let num_upvalues = proto.num_upvalues as usize;
        let mut lua_cl = LuaClosure::new(proto, self.state.global);
        // Binary-loaded protos may have upvalues; create fresh nil slots.
        for _ in 0..num_upvalues {
            let uv = vm::closure::Upvalue::new_closed(Val::Nil);
            let uv_ref = self.state.gc.alloc_upvalue(uv);
            lua_cl.upvalues.push(uv_ref);
        }
        let closure_ref = self.state.gc.alloc_closure(Closure::Lua(lua_cl));

        self.call_function(&Function(closure_ref), &[])?;

        Ok(())
    }

    /// Reads a value from the global table by name.
    ///
    /// Uses `intern_string` (idempotent) to get the key reference, then
    /// does a direct table lookup.
    #[allow(dead_code)]
    fn get_global_val(&mut self, name: &str) -> Val {
        let key_ref = self.state.gc.intern_string(name.as_bytes());
        let Some(global_table) = self.state.gc.tables.get(self.state.global) else {
            return Val::Nil;
        };
        global_table.get_str(key_ref, &self.state.gc.string_arena)
    }

    /// Sets a value in the global table by name.
    #[allow(dead_code)]
    fn set_global_val(&mut self, name: &str, val: Val) -> LuaResult<()> {
        let key_ref = self.state.gc.intern_string(name.as_bytes());
        let key = Val::Str(key_ref);
        let global = self.state.global;
        crate::table_security::check_table_access(
            &self.state,
            global,
            Some(key),
            crate::table_security::TableAccess::IndexedAssignment,
        )?;
        let table = self.state.gc.tables.get_mut(global).ok_or_else(|| {
            LuaError::Runtime(RuntimeError {
                message: "global table not found".into(),
                level: 0,
                traceback: vec![],
            })
        })?;
        table.raw_set(key, val, &self.state.gc.string_arena)
    }
}

// ---------------------------------------------------------------------------
// Backward-compatible free functions
// ---------------------------------------------------------------------------

/// Executes Lua source bytes as `"=(string)"`.
///
/// Compiles the source, registers the standard library, and runs the
/// resulting chunk. Equivalent to `exec_with_name(source, "=(string)")`.
pub fn exec(source: &[u8]) -> LuaResult<()> {
    exec_with_name(source, "=(string)")
}

/// Executes Lua source bytes with the given chunk name.
///
/// Source is accepted as `&[u8]` because Lua files may contain arbitrary
/// byte sequences (e.g. `\0`, `\255` in string literals).
///
/// Pipeline: compile -> patch string constants -> create state ->
/// register stdlib -> create main closure -> precall -> execute.
pub fn exec_with_name(source: &[u8], name: &str) -> LuaResult<()> {
    let mut lua = Lua::new()?;
    lua.exec_bytes(source, name)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Resolves string constant placeholders in a Proto using the GC.
///
/// During compilation, string constants are stored as `Val::Nil` with
/// Compiles source code or loads a precompiled binary chunk.
///
/// Detects the `\x1bLua` signature and dispatches to `undump` for binary
/// chunks or `compile` for source text. Both return an unpatched Proto
/// (strings in `string_pool`, `Val::Nil` placeholders).
pub(crate) fn compile_or_undump(source: &[u8], name: &str) -> LuaResult<ProtoRef> {
    // Skip shebang line before checking for binary signature.
    // PUC-Rio's luaL_loadfile reads past the leading '#' line, then
    // checks if the remaining content starts with LUA_SIGNATURE.
    let data = if source.first() == Some(&b'#') {
        // Find end of first line.
        match source.iter().position(|&b| b == b'\n') {
            Some(pos) => &source[pos + 1..],
            None => &[], // Only a shebang line, no content.
        }
    } else {
        source
    };
    if data.starts_with(vm::dump::LUA_SIGNATURE) {
        vm::undump::undump(data, name)
    } else {
        // Pass the original source (with shebang) to the compiler.
        // The lexer handles shebang stripping internally.
        compiler::compile(source, name)
    }
}

/// their raw bytes recorded in `proto.string_pool`. This function
/// interns each string via the GC and replaces the placeholder with
/// the real `Val::Str` value. Recurses into child protos.
pub(crate) fn patch_string_constants(proto: &mut Proto, gc: &mut Gc) {
    gc.strings
        .reserve(count_string_constants(proto), &gc.string_arena);
    patch_string_constants_inner(proto, gc);
}

fn patch_string_constants_inner(proto: &mut Proto, gc: &mut Gc) {
    for entry in proto.string_pool.drain(..) {
        let str_ref = gc.intern_string_vec_hashed(entry.bytes, entry.hash);
        proto.constants[entry.index as usize] = Val::Str(str_ref);
    }
    for child in &mut proto.protos {
        patch_string_constants_inner(ProtoRef::make_mut(child), gc);
    }
}

fn count_string_constants(proto: &Proto) -> usize {
    proto.string_pool.len()
        + proto
            .protos
            .iter()
            .map(|child| count_string_constants(child))
            .sum::<usize>()
}

pub(crate) fn prepare_loaded_proto(state: &mut LuaState, proto: &mut Proto) {
    patch_string_constants(proto, &mut state.gc);
    patch_global_slot_opcodes(state, proto);
}

fn patch_global_slot_opcodes(state: &LuaState, proto: &mut Proto) {
    let Some(runtime) = state.global_slots.as_ref() else {
        return;
    };

    for pc in 0..proto.code.len() {
        let mut instr = vm::instructions::Instruction::from_raw(proto.code[pc]);
        let op = instr.opcode();
        let slot_op = match op {
            vm::instructions::OpCode::GetGlobal => vm::instructions::OpCode::GetGlobalSlot,
            vm::instructions::OpCode::SetGlobal => vm::instructions::OpCode::SetGlobalSlot,
            vm::instructions::OpCode::GetGlobalSlot | vm::instructions::OpCode::SetGlobalSlot => op,
            _ => continue,
        };
        let bx = instr.bx() as usize;
        let Some(slot_idx) = resolve_slot_index(runtime, proto, op, bx) else {
            continue;
        };
        populate_slot_debug_name(state, proto, slot_idx as usize);
        instr.set_opcode(slot_op);
        instr.set_bx(slot_idx);
        proto.code[pc] = instr.raw();
    }

    for child in &mut proto.protos {
        patch_global_slot_opcodes(state, ProtoRef::make_mut(child));
    }
}

fn resolve_slot_index(
    runtime: &vm::state::GlobalSlotRuntime,
    proto: &Proto,
    op: vm::instructions::OpCode,
    bx: usize,
) -> Option<u32> {
    match op {
        vm::instructions::OpCode::GetGlobal | vm::instructions::OpCode::SetGlobal => {
            let key_ref = match proto.constants.get(bx) {
                Some(Val::Str(r)) => *r,
                _ => return None,
            };
            let slot_idx = *runtime.key_to_slot.get(&key_ref)?;
            if matches!(op, vm::instructions::OpCode::SetGlobal) && slot_idx == 0 {
                return None;
            }
            Some(slot_idx)
        }
        vm::instructions::OpCode::GetGlobalSlot | vm::instructions::OpCode::SetGlobalSlot => {
            Some(bx as u32)
        }
        _ => None,
    }
}

fn populate_slot_debug_name(state: &LuaState, proto: &mut Proto, slot_idx: usize) {
    if proto.global_slot_names.len() <= slot_idx {
        proto.global_slot_names.resize_with(slot_idx + 1, || None);
    }
    if proto.global_slot_names[slot_idx].is_some() {
        return;
    }
    let Some(runtime) = state.global_slots.as_ref() else {
        return;
    };
    let Some(key_ref) = runtime.name_keys.get(slot_idx).copied() else {
        return;
    };
    let Some(name) = state.gc.string_arena.get(key_ref) else {
        return;
    };
    proto.global_slot_names[slot_idx] = Some(name.data().to_vec());
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_new_creates_working_state() {
        let lua = Lua::new();
        assert!(lua.is_ok());
    }

    #[test]
    fn lua_new_empty_has_no_libs() {
        let mut lua = Lua::new_empty();
        // `print` should not be defined.
        let val: LuaResult<Val> = lua.global("print");
        assert!(val.is_ok());
        assert_eq!(val.ok(), Some(Val::Nil));
    }

    #[test]
    fn lua_new_with_selective() {
        let lua = Lua::new_with(StdLib::BASE | StdLib::STRING);
        assert!(lua.is_ok());
    }

    #[test]
    fn lua_exec_string() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let result = lua.exec("local x = 1 + 2");
        assert!(result.is_ok());
    }

    #[test]
    fn lua_exec_syntax_error() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let result = lua.exec("if then end");
        assert!(result.is_err());
    }

    #[test]
    fn loadstring_default_chunk_name_uses_source_snippet() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let result = lua.exec(
            r#"
            local f, err = loadstring("if then end")
            assert(f == nil)
            assert(string.find(err, [[^%[string "if then end"%]:1:]], 1))
        "#,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn loadstring_explicit_chunk_name_uses_given_name_on_syntax_error() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let result = lua.exec(
            r#"
            local f, err = loadstring("if then end", "named_chunk")
            assert(f == nil)
            assert(string.find(err, [[^%[string "named_chunk"%]:1:]], 1))
        "#,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn lua_set_and_get_global_f64() {
        let mut lua = Lua::new_empty();
        lua.set_global("x", 42.0f64).ok();
        let val: LuaResult<f64> = lua.global("x");
        assert_eq!(val.ok(), Some(42.0));
    }

    #[test]
    fn lua_set_and_get_global_string() {
        let mut lua = Lua::new_empty();
        lua.set_global("name", "hello").ok();
        let val: LuaResult<String> = lua.global("name");
        assert_eq!(val.ok(), Some("hello".to_string()));
    }

    #[test]
    fn lua_set_and_get_global_bool() {
        let mut lua = Lua::new_empty();
        lua.set_global("flag", true).ok();
        let val: LuaResult<bool> = lua.global("flag");
        assert_eq!(val.ok(), Some(true));
    }

    #[test]
    fn lua_set_and_get_global_nil() {
        let mut lua = Lua::new_empty();
        lua.set_global("x", 42.0f64).ok();
        lua.set_global::<Option<f64>>("x", None).ok();
        let val: LuaResult<Option<f64>> = lua.global("x");
        assert_eq!(val.ok(), Some(None));
    }

    #[test]
    fn lua_create_table() {
        let mut lua = Lua::new_empty();
        let t = lua.create_table();
        t.raw_set(&mut lua.state, Val::Num(1.0), Val::Num(10.0))
            .ok();
        let v = t.raw_get(&lua.state, Val::Num(1.0));
        assert_eq!(v.ok(), Some(Val::Num(10.0)));
    }

    #[test]
    fn lua_register_function() {
        let mut lua = Lua::new_empty();
        let result = lua.register_function("myfn", |state| {
            state.push(Val::Num(99.0));
            Ok(1)
        });
        assert!(result.is_ok());
        let val: LuaResult<Val> = lua.global("myfn");
        assert!(matches!(val.ok(), Some(Val::Function(_))));
    }

    #[test]
    fn lua_gc_methods() {
        let mut lua = Lua::new_empty();
        let count = lua.gc_count();
        assert!(count > 0);

        lua.gc_stop();
        assert_eq!(lua.state.gc.gc_state.gc_threshold, usize::MAX);

        lua.gc_restart();
        assert_eq!(
            lua.state.gc.gc_state.gc_threshold,
            lua.state.gc.gc_state.total_bytes
        );

        let old_pause = lua.gc_set_pause(300);
        assert_eq!(old_pause, 200); // default
        assert_eq!(lua.state.gc.gc_state.gc_pause, 300);

        let old_mul = lua.gc_set_step_multiplier(400);
        assert_eq!(old_mul, 200); // default
        assert_eq!(lua.state.gc.gc_state.gc_stepmul, 400);
    }

    #[test]
    fn lua_gc_collect() {
        let mut lua = Lua::new_empty();
        let result = lua.gc_collect();
        assert!(result.is_ok());
    }

    #[test]
    fn lua_load_and_check() {
        let mut lua = Lua::new_empty();
        let func = lua.load("return 42");
        assert!(func.is_ok());
        assert!(matches!(func.ok(), Some(Function(_))));
    }

    #[test]
    fn lua_call_function_returns_results() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let func = lua.load("return 1, 2, 3").ok();
        assert!(func.is_some());
        let func = func.unwrap_or_else(|| unreachable!());
        let results = lua.call_function(&func, &[]);
        assert!(results.is_ok());
        let results = results.unwrap_or_default();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0], Val::Num(1.0));
        assert_eq!(results[1], Val::Num(2.0));
        assert_eq!(results[2], Val::Num(3.0));
    }

    #[test]
    fn lua_call_function_with_args() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let func = lua.load("return select('#', ...)").ok();
        assert!(func.is_some());
        let func = func.unwrap_or_else(|| unreachable!());
        let results = lua.call_function(&func, &[Val::Num(10.0), Val::Num(20.0)]);
        assert!(results.is_ok());
        let results = results.unwrap_or_default();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], Val::Num(2.0));
    }

    #[test]
    fn lua_call_function_no_results() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let func = lua.load("local x = 1").ok();
        assert!(func.is_some());
        let func = func.unwrap_or_else(|| unreachable!());
        let results = lua.call_function(&func, &[]);
        assert!(results.is_ok());
        let results = results.unwrap_or_default();
        assert!(results.is_empty());
    }

    #[test]
    fn named_nil_global_calls_reports_direct_call_name() -> LuaResult<()> {
        let mut lua = Lua::new()?;
        lua.state_mut().set_named_nil_global_calls(true);
        let result = lua.exec("MissingGlobal()");

        assert_eq!(
            result.map_err(|err| err.to_string()),
            Err("(string):1: attempt to call global 'MissingGlobal' (a nil value)".to_owned())
        );
        Ok(())
    }

    #[test]
    fn named_nil_global_calls_preserves_inner_pcall_two_results() -> LuaResult<()> {
        let mut lua = Lua::new()?;
        lua.state_mut().set_named_nil_global_calls(true);
        lua.exec(
            r#"
            rawset(_G, "missing_global_function", nil)
            local function call_missing_global()
                missing_global_function(0)
            end
            local function check(ok, err, ...)
                assert(select('#', ok, err, ...) == 2)
                assert(ok == false)
                assert(type(err) == "string")
                local suffix = "attempt to call global 'missing_global_function' (a nil value)"
                assert(string.sub(err, -#suffix) == suffix, err)
            end
            check(pcall(call_missing_global))
            "#,
        )
    }

    #[test]
    fn global_nil_call_error_matches_retail() {
        let mut lua = Lua::new().expect("failed to create Lua state");
        let err = lua
            .exec("MissingGlobal()")
            .expect_err("calling a missing global should fail");

        assert_eq!(err.to_string(), "(string):1: attempt to call a nil value");
    }

    fn new_lua_with_syntactic_global_lookup_probe() -> Lua {
        Lua::new().expect("failed to create Lua state")
    }

    #[test]
    fn syntactic_global_lookup_distinguishes_global_and_explicit_table_access() {
        let mut lua = new_lua_with_syntactic_global_lookup_probe();
        lua.exec(
            r#"
            local observed = {}
            setmetatable(_G, {
                __index = function(_, key)
                    if key == "BareMissing" then
                        observed.bare = debug.isglobalindex()
                    elseif key == "DotMissing" then
                        observed.dot = debug.isglobalindex()
                    elseif key == "BracketMissing" then
                        observed.bracket = debug.isglobalindex()
                    elseif key == "NestedDynamicOuter" then
                        observed.dynamicOuter = debug.isglobalindex()
                        local _ = _G.NestedDynamicInner
                        observed.dynamicOuterAfter = debug.isglobalindex()
                    elseif key == "NestedDynamicInner" then
                        observed.dynamicInner = debug.isglobalindex()
                    elseif key == "NestedDirectOuter" then
                        observed.directOuter = debug.isglobalindex()
                        local _ = NestedDirectInner
                        observed.directOuterAfter = debug.isglobalindex()
                    elseif key == "NestedDirectInner" then
                        observed.directInner = debug.isglobalindex()
                    end
                end,
            })

            local _ = BareMissing
            local _ = _G.DotMissing
            local _ = _G["BracketMissing"]
            local _ = NestedDynamicOuter
            local _ = NestedDirectOuter

            assert(observed.bare == true)
            assert(observed.dot == false)
            assert(observed.bracket == false)
            assert(observed.dynamicOuter == true)
            assert(observed.dynamicInner == false)
            assert(observed.dynamicOuterAfter == true)
            assert(observed.directOuter == true)
            assert(observed.directInner == true)
            assert(observed.directOuterAfter == true)
            assert(debug.isglobalindex() == false)
            "#,
        )
        .expect("lookup provenance should distinguish opcode origins");
    }

    #[test]
    fn syntactic_global_lookup_restores_after_index_error() {
        let mut lua = new_lua_with_syntactic_global_lookup_probe();
        lua.exec(
            r#"
            setmetatable(_G, {
                __index = function(_, key)
                    if key == "ErrorMissing" then
                        assert(debug.isglobalindex() == true)
                        error("index failure")
                    end
                end,
            })

            local ok, message = pcall(function()
                return ErrorMissing
            end)
            assert(ok == false)
            assert(string.find(message, "index failure", 1, true) ~= nil)
            assert(debug.isglobalindex() == false)
            "#,
        )
        .expect("lookup provenance should restore after an index error");
    }

    #[test]
    fn syntactic_global_lookup_isolated_across_coroutine_swap() {
        let mut lua = new_lua_with_syntactic_global_lookup_probe();
        lua.exec(
            r#"
            local observed = {}
            setmetatable(_G, {
                __index = function(_, key)
                    if key == "CoroutineOuter" then
                        observed.outerBefore = debug.isglobalindex()
                        local coroutineHandle = coroutine.create(function()
                            observed.coroutineStart = debug.isglobalindex()
                            local _ = CoroutineMissing
                            observed.coroutineAfter = debug.isglobalindex()
                        end)
                        local resumed, resumeError = coroutine.resume(coroutineHandle)
                        assert(resumed, tostring(resumeError))
                        observed.outerAfter = debug.isglobalindex()
                    elseif key == "CoroutineMissing" then
                        observed.coroutineInside = debug.isglobalindex()
                    end
                end,
            })

            local _ = CoroutineOuter
            assert(observed.outerBefore == true)
            assert(observed.coroutineStart == false)
            assert(observed.coroutineInside == true)
            assert(observed.coroutineAfter == false)
            assert(observed.outerAfter == true)
            assert(debug.isglobalindex() == false)
            "#,
        )
        .expect("lookup provenance should remain isolated across coroutine state swaps");
    }

    #[test]
    fn lua_call_function_recovers_after_rust_callback_error() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        lua.register_function("fail_from_rust", |_| {
            Err(LuaError::Runtime(RuntimeError {
                message: "rust callback failed".to_string(),
                level: 0,
                traceback: vec![],
            }))
        })
        .expect("register rust callback");

        let failing = lua
            .load("fail_from_rust()")
            .expect("compile failing function");
        let first_error = lua
            .call_function(&failing, &[])
            .expect_err("call should fail");
        assert!(first_error.to_string().contains("rust callback failed"));
        assert_eq!(
            lua.state.ci, 0,
            "failed Rust callbacks must unwind call frames"
        );

        let succeeding = lua.load("return 42").expect("compile succeeding function");
        let results = lua
            .call_function(&succeeding, &[])
            .expect("subsequent call should not see stale Rust frame");
        assert_eq!(results, vec![Val::Num(42.0)]);
    }

    #[test]
    fn lua_create_string() {
        let mut lua = Lua::new_empty();
        let val = lua.create_string(b"hello");
        assert!(matches!(val, Val::Str(_)));
        // Create same string again: should return same reference.
        let val2 = lua.create_string(b"hello");
        assert_eq!(val, val2);
    }

    #[test]
    fn lua_intern_static() {
        let mut lua = Lua::new_empty();
        let val = lua.intern_static(b"hello");
        assert!(matches!(val, Val::Str(_)));

        let val2 = lua.intern_static(b"hello");
        assert_eq!(val, val2);
    }

    #[test]
    fn lua_table_raw_set_via_api() {
        let mut lua = Lua::new_empty();
        let t = lua.create_table();
        let result = lua.table_raw_set(&t, Val::Num(1.0), Val::Num(42.0));
        assert!(result.is_ok());
        let v = t.raw_get(&lua.state, Val::Num(1.0));
        assert_eq!(v.ok(), Some(Val::Num(42.0)));
    }

    #[test]
    fn lua_load_file_nonexistent() {
        let mut lua = Lua::new_empty();
        let result = lua.load_file(Some("/nonexistent/path/to/file.lua"));
        assert!(result.is_err());
    }

    // -- Userdata API --

    #[test]
    fn lua_create_userdata() {
        let mut lua = Lua::new_empty();
        let ud = lua.create_userdata(42i64);
        let val = ud.borrow::<i64>(&lua.state);
        assert_eq!(val, Some(&42i64));
    }

    #[test]
    fn lua_create_userdata_type_mismatch() {
        let mut lua = Lua::new_empty();
        let ud = lua.create_userdata(42i64);
        assert!(ud.borrow::<String>(&lua.state).is_none());
    }

    #[test]
    fn lua_create_typed_userdata_with_metatable() {
        let mut lua = Lua::new_empty();
        let ud = lua.create_typed_userdata(100u32, "MyType");
        assert!(ud.is_ok());
        let ud = ud.unwrap_or_else(|_| unreachable!());
        // Metatable should be set.
        let mt = ud.metatable(&lua.state);
        assert!(mt.is_some());
    }

    #[test]
    fn lua_userdata_metatable_caching() {
        let mut lua = Lua::new_empty();
        let mt1 = lua.create_userdata_metatable("CachedType");
        assert!(mt1.is_ok());
        let mt1 = mt1.unwrap_or_else(|_| unreachable!());

        let mt2 = lua.create_userdata_metatable("CachedType");
        assert!(mt2.is_ok());
        let mt2 = mt2.unwrap_or_else(|_| unreachable!());

        // Same name returns same metatable.
        assert_eq!(mt1.gc_ref(), mt2.gc_ref());
    }

    #[test]
    fn lua_create_userdata_set_global() {
        let mut lua = Lua::new().ok().unwrap_or_else(Lua::new_empty);
        let ud = lua.create_userdata(99i64);

        // Set as global via IntoLua.
        let val: Val = ud.into_lua(&mut lua).unwrap_or(Val::Nil);
        lua.set_global_val("myud", val).ok();

        // Retrieve it.
        let got = lua.get_global_val("myud");
        assert!(matches!(got, Val::Userdata(_)));
    }

    #[test]
    fn backward_compat_exec() {
        let result = exec(b"local x = 1 + 2");
        assert!(result.is_ok());
    }

    #[test]
    fn backward_compat_exec_with_name() {
        let result = exec_with_name(b"local x = 1 + 2", "=test");
        assert!(result.is_ok());
    }

    // -- Interrupt flag --

    #[test]
    fn interrupt_flag_set_and_check() {
        let mut lua = Lua::new_empty();
        lua.interrupt();
        assert!(lua.cancel_handle().is_cancelled());
        assert!(lua.exec("return").is_err());
    }

    #[test]
    fn interrupt_flag_clear() {
        let mut lua = Lua::new_empty();
        lua.interrupt();
        lua.clear_interrupt();
        assert!(!lua.cancel_handle().is_cancelled());
        lua.exec("return").unwrap();
    }

    fn lua_with_prepared_global_slot_reader() -> (Lua, Function) {
        let mut lua = Lua::new().expect("fresh Lua state");
        lua.set_global_val("myvar", Val::Num(10.0))
            .expect("seed global");

        let root_global = lua.state.global;
        let g_key = lua.state.gc.intern_string_static(b"_G");
        let target_key = lua.state.gc.intern_string(b"myvar");
        lua.state.install_global_slots(
            vec![Val::Table(root_global), Val::Num(10.0)].into_boxed_slice(),
            vec![g_key, target_key].into_boxed_slice(),
            None,
        );

        let reader = lua.load("return myvar").expect("prepare slot reader");
        (lua, reader)
    }

    fn read_prepared_global(lua: &mut Lua, reader: &Function) -> Val {
        lua.call_function(reader, &[])
            .expect("run prepared slot reader")
            .into_iter()
            .next()
            .unwrap_or(Val::Nil)
    }

    #[test]
    fn prepared_global_slot_read_sees_bare_reassignment() {
        let (mut lua, reader) = lua_with_prepared_global_slot_reader();

        lua.exec("myvar = 20").expect("bare reassignment");

        assert_eq!(read_prepared_global(&mut lua, &reader), Val::Num(20.0));
    }

    #[test]
    fn prepared_global_slot_read_sees_root_table_reassignment() {
        let (mut lua, reader) = lua_with_prepared_global_slot_reader();

        lua.exec("_G.myvar = 20").expect("root table reassignment");

        assert_eq!(read_prepared_global(&mut lua, &reader), Val::Num(20.0));
    }

    #[test]
    fn prepared_global_slot_read_sees_rawset_reassignment() {
        let (mut lua, reader) = lua_with_prepared_global_slot_reader();

        lua.exec("rawset(_G, 'myvar', 20)")
            .expect("rawset reassignment");

        assert_eq!(read_prepared_global(&mut lua, &reader), Val::Num(20.0));
    }

    #[test]
    fn prepared_global_slot_read_does_not_resurrect_snapshot_after_nil() {
        let (mut lua, reader) = lua_with_prepared_global_slot_reader();

        lua.exec("myvar = nil").expect("nil reassignment");

        assert_eq!(read_prepared_global(&mut lua, &reader), Val::Nil);
    }

    #[test]
    fn prepared_global_slot_read_preserves_custom_environment() {
        let (mut lua, reader) = lua_with_prepared_global_slot_reader();
        let custom_env = lua.create_table();
        let target_key = lua.state.gc.intern_string(b"myvar");
        lua.table_raw_set(&custom_env, Val::Str(target_key), Val::Num(77.0))
            .expect("seed custom environment");
        lua.set_fenv(&reader, &custom_env)
            .expect("set reader environment");

        assert_eq!(read_prepared_global(&mut lua, &reader), Val::Num(77.0));
    }

    #[test]
    fn prepared_global_slot_read_propagates_root_slot_taint() {
        let (mut lua, _) = lua_with_prepared_global_slot_reader();
        lua.exec(
            r#"
            debug.settaintmode(true)
            debug.setstacktaint("TestAddon")
            myvar = 20
            debug.setstacktaint(nil)
            "#,
        )
        .expect("write tainted global");
        let reader = lua
            .load("local value = myvar; return value, debug.getstacktaint()")
            .expect("prepare taint reader");

        let values = lua
            .call_function(&reader, &[])
            .expect("run prepared taint reader");

        assert_eq!(values.first(), Some(&Val::Num(20.0)));
        assert_eq!(
            values.get(1).and_then(|value| lua.val_as_bytes(*value)),
            Some(b"TestAddon".as_slice())
        );
    }

    #[test]
    fn prepare_loaded_proto_rewrites_whitelisted_getglobal_to_slot_opcode() {
        let mut state = LuaState::new();
        let g_key = state.gc.intern_string_static(b"_G");
        let target_key = state.gc.intern_string(b"myvar");
        state.install_global_slots(
            vec![Val::Table(state.global), Val::Num(99.0)].into_boxed_slice(),
            vec![g_key, target_key].into_boxed_slice(),
            None,
        );

        let proto = compile_or_undump(b"return myvar", "=(test)").expect("compile chunk");
        let mut proto = ProtoRef::try_unwrap(proto).unwrap_or_else(|rc| (*rc).clone());
        prepare_loaded_proto(&mut state, &mut proto);

        let ops: Vec<_> = proto
            .code
            .iter()
            .map(|raw| vm::instructions::Instruction::from_raw(*raw).opcode())
            .collect();
        assert!(ops.contains(&vm::instructions::OpCode::GetGlobalSlot));
        assert_eq!(
            proto
                .global_slot_names
                .get(1)
                .and_then(|name| name.as_ref()),
            Some(&b"myvar".to_vec())
        );
    }

    #[test]
    fn prepare_loaded_proto_keeps_unknown_getglobal_unpatched() {
        let mut state = LuaState::new();
        let g_key = state.gc.intern_string_static(b"_G");
        let target_key = state.gc.intern_string(b"myvar");
        state.install_global_slots(
            vec![Val::Table(state.global), Val::Num(99.0)].into_boxed_slice(),
            vec![g_key, target_key].into_boxed_slice(),
            None,
        );

        let proto = compile_or_undump(b"return unknown_name", "=(test)").expect("compile chunk");
        let mut proto = ProtoRef::try_unwrap(proto).unwrap_or_else(|rc| (*rc).clone());
        prepare_loaded_proto(&mut state, &mut proto);

        let ops: Vec<_> = proto
            .code
            .iter()
            .map(|raw| vm::instructions::Instruction::from_raw(*raw).opcode())
            .collect();
        assert!(ops.contains(&vm::instructions::OpCode::GetGlobal));
        assert!(!ops.contains(&vm::instructions::OpCode::GetGlobalSlot));
        assert!(proto.global_slot_names.is_empty());
    }

    /// Compile-time assertion that `Lua` is `Send` when the `send`
    /// feature is enabled.
    #[cfg(feature = "send")]
    #[test]
    fn lua_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Lua>();
    }
}
