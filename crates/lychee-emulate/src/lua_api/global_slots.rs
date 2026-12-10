// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/global_slots.rs, GPL-3.0-only).
//! Global slot ABI. Slot zero holds the global table, followed by
//! [`HOT_GLOBALS`] and [`HOT_NAMESPACES`] in whitelist order.

use crate::lua_api::hot_literals::{HOT_GLOBALS, HOT_NAMESPACES, WHITELIST_VERSION};
use lychee_lua_vm::Val;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::string::LuaString;

/// Registry key for the `_G_live` shadow table installed by
/// `freeze_globals_with_live_shadow`. Mirrors the constant declared
/// in `env_init::freeze_globals` (kept private there).
const G_LIVE_REGISTRY_KEY: &[u8] = b"__rilua_g_live";
/// Total slot count in the current ABI. Ties directly to
/// [`WHITELIST_VERSION`] so bumping the version + the whitelist
/// entries is a single coordinated change.
pub const SLOT_COUNT: usize = 1 + HOT_GLOBALS.len() + HOT_NAMESPACES.len();

/// Slot index for `_G` itself. Always 0 by ABI.
pub const SLOT_G: usize = 0;

/// First slot reserved for [`HOT_GLOBALS`] entries. Slot
/// `GLOBALS_BASE + i` is `HOT_GLOBALS[i]`.
pub const GLOBALS_BASE: usize = 1;

/// First slot reserved for [`HOT_NAMESPACES`] entries. Slot
/// `NAMESPACES_BASE + i` is `HOT_NAMESPACES[i]`.
pub const NAMESPACES_BASE: usize = GLOBALS_BASE + HOT_GLOBALS.len();

pub fn tracks_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    HOT_GLOBALS.contains(&bytes) || HOT_NAMESPACES.contains(&bytes)
}

/// Global values and interned lookup keys pinned by the VM at bootstrap.
#[derive(Clone)]
pub struct GlobalSlotTable {
    values: Box<[Val]>,
    /// Pre-interned key per slot. Slot 0 stores the real `_G` key so
    /// rilua's slot opcode can still fall back through custom closure
    /// environments; the wow-ui-sim read path short-circuits on `idx == 0`.
    name_keys: Box<[GcRef<LuaString>]>,
    /// Pre-interned `"__rilua_g_live"` registry key. Cached once so the
    /// read path never calls `intern_string_static` (which needs `&mut`).
    g_live_key: GcRef<LuaString>,
    /// Whitelist version the slot indexes were computed against.
    /// Sub-item 4 wires this into the bytecode cache key so stale
    /// cached ops can't interpret against a newer version.
    version: u32,
}

impl GlobalSlotTable {
    /// Current slot count. Always equals [`SLOT_COUNT`] for the
    /// version this table was built against.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Whitelist version the slot indexes were computed against.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Read the frozen value without consulting the live shadow table.
    pub fn raw(&self, idx: usize) -> Val {
        self.values[idx]
    }
}

/// Snapshot the current globals in whitelist order and install the slots in the VM.
pub fn install(state: &mut LuaState) -> GlobalSlotTable {
    let mut values: Vec<Val> = Vec::with_capacity(SLOT_COUNT);
    let mut name_keys: Vec<GcRef<LuaString>> = Vec::with_capacity(SLOT_COUNT);

    // Pre-intern the `_G_live` registry key so the read path can look
    // up the shadow without needing `&mut state`.
    let g_live_key = state.gc.intern_string_static(G_LIVE_REGISTRY_KEY);

    let g_key = state.gc.intern_string_static(b"_G");

    // Slot 0: `_G` itself. The VM exposes the global table as a
    // `GcRef<Table>` on `state.global`; wrap it as `Val::Table`.
    values.push(Val::Table(state.global));
    name_keys.push(g_key);

    // Slots for HOT_GLOBALS then HOT_NAMESPACES, in the whitelist
    // order. Each resolves `_G[name]` via `intern_string_static` +
    // `get_str` — one-shot cost per bootstrap.
    for &name_bytes in HOT_GLOBALS.iter().chain(HOT_NAMESPACES.iter()) {
        let key = state.gc.intern_string_static(name_bytes);
        let val = current_global_value(state, key);
        values.push(val);
        name_keys.push(key);
    }

    debug_assert_eq!(values.len(), SLOT_COUNT);
    debug_assert_eq!(name_keys.len(), SLOT_COUNT);
    state.install_global_slots(
        values.clone().into_boxed_slice(),
        name_keys.clone().into_boxed_slice(),
        Some(g_live_key),
    );
    GlobalSlotTable {
        values: values.into_boxed_slice(),
        name_keys: name_keys.into_boxed_slice(),
        g_live_key,
        version: WHITELIST_VERSION,
    }
}

/// Read current globals until frozen, then prefer live overrides over the frozen snapshot.
pub fn read_slot(state: &LuaState, slots: &GlobalSlotTable, idx: usize) -> Val {
    if idx == SLOT_G {
        return slots.raw(idx);
    }

    let key = slots.name_keys[idx];
    let Some(live_table) =
        lookup_g_live(state, slots.g_live_key).and_then(|reference| state.gc.tables.get(reference))
    else {
        return current_global_value(state, key);
    };
    if live_table.array_len() == 0 && live_table.hash_size() == 0 {
        return slots.raw(idx);
    }

    let live_val = live_table.get_str(key, &state.gc.string_arena);
    if live_val != Val::Nil {
        return live_val;
    }
    slots.raw(idx)
}

/// Look up the `_G_live` shadow table via the registry, using the
/// pre-interned key cached on [`GlobalSlotTable`]. Returns `None` if
/// the registry entry is absent or not a table (e.g. in unit tests that
/// skip `freeze_globals_with_live_shadow`).
fn lookup_g_live(
    state: &LuaState,
    g_live_key: GcRef<LuaString>,
) -> Option<lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>> {
    let registry = state.gc.tables.get(state.registry)?;
    match registry.get_str(g_live_key, &state.gc.string_arena) {
        Val::Table(r) => Some(r),
        _ => None,
    }
}

fn current_global_value(state: &LuaState, key: GcRef<LuaString>) -> Val {
    state
        .gc
        .tables
        .get(state.global)
        .map(|global| global.get_str(key, &state.gc.string_arena))
        .unwrap_or(Val::Nil)
}
