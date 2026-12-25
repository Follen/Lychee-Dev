//! Weak string interning with Lua's cached content hash. Re-interning an unswept string revives it.
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};

use super::gc::Color;
use super::gc::arena::{Arena, GcRef};
use super::gc::trace::Trace;

// LuaString

/// A GC-managed Lua string with a cached hash.
///
/// Strings are immutable after creation. The `hash` field is precomputed
/// by [`lua_hash`] and cached for O(1) hash lookups. String content may
/// contain embedded null bytes (Lua strings are length-delimited, not
/// null-terminated).
pub struct LuaString {
    /// Precomputed hash (PUC-Rio algorithm).
    hash: u32,
    /// String content as a byte slice.
    data: Box<[u8]>,
}

impl LuaString {
    /// Creates a new `LuaString` from raw bytes with the given precomputed hash.
    ///
    /// This is an internal constructor. Use [`StringTable::intern`] for
    /// proper interning and deduplication.
    #[cfg(test)]
    pub(crate) fn new(data: &[u8], hash: u32) -> Self {
        Self {
            hash,
            data: data.into(),
        }
    }

    /// Returns the precomputed hash value.
    #[inline]
    pub fn hash(&self) -> u32 {
        self.hash
    }

    /// Returns the string content as a byte slice.
    #[inline]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Returns the length of the string in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Returns `true` if the string is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Returns the string content as a `&str` if it is valid UTF-8.
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.data).ok()
    }
}

impl PartialEq for LuaString {
    /// Two `LuaString` values are equal if they have the same hash and
    /// identical byte content. In practice, interned strings are compared
    /// by `GcRef` identity (O(1)); this content comparison is a fallback
    /// for the interning lookup itself.
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.data == other.data
    }
}

impl Eq for LuaString {}

impl fmt::Debug for LuaString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.as_str() {
            Some(s) => write!(f, "LuaString({s:?})"),
            None => write!(f, "LuaString({:?})", &*self.data),
        }
    }
}

impl fmt::Display for LuaString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(s) = self.as_str() {
            write!(f, "{s}")
        } else {
            // Non-UTF-8 strings: write bytes as lossy.
            let s = String::from_utf8_lossy(&self.data);
            write!(f, "{s}")
        }
    }
}

impl Trace for LuaString {
    /// No-op: strings contain no GC references.
    fn trace(&self) {}

    fn needs_trace(&self) -> bool {
        false
    }
}

// Hash algorithm (PUC-Rio lstring.c)

/// Compute the PUC-Rio Lua 5.1.1 string hash.
///
/// Algorithm from `luaS_newlstr` in `lstring.c`:
///
/// 1. Seed `h` with the string length.
/// 2. Compute step = `(len >> 5) + 1`.
/// 3. Walk backward from the end, XOR-folding sampled characters:
///    `h = h ^ ((h << 5) + (h >> 2) + byte)`.
///
/// For strings <= 31 bytes, every character is hashed (step = 1).
/// For longer strings, approximately 32 characters are sampled.
pub fn lua_hash(data: &[u8]) -> u32 {
    let len = data.len();
    let mut h = len as u32;
    let step = (len >> 5) + 1;
    let mut l1 = len;
    while l1 >= step {
        h ^= (h << 5)
            .wrapping_add(h >> 2)
            .wrapping_add(u32::from(data[l1 - 1]));
        l1 -= step;
    }
    h
}

// StringTable

/// Minimum number of buckets (matches PUC-Rio's `MINSTRTABSIZE`).
const MIN_STR_TAB_SIZE: usize = 32;

/// Open-addressed weak references. The public bucket count is the number
/// of strings the table accepts before doubling; spare slots terminate probes.
pub struct StringTable {
    slots: Vec<InternSlot>,
    indexed_names: Vec<Option<IndexedName>>,
    count: usize,
    used: usize,
}

/// Weak results for repeated names such as a widget prefix followed by an index.
#[derive(Clone, Copy)]
struct IndexedName {
    prefix: GcRef<LuaString>,
    index: u32,
    result: GcRef<LuaString>,
}

const INDEXED_NAME_SLOTS: usize = 512;

#[derive(Clone, Copy)]
enum InternSlot {
    Empty,
    Deleted,
    String(u32, GcRef<LuaString>),
}

/// Revives a string the collector marked dead but has not swept yet.
///
/// After the atomic phase flips `current_white`, unreached objects carry the
/// other white until swept. Handing such a string back from the intern table
/// without recoloring lets the sweep free it while it is in use (PUC-Rio
/// `luaS_newlstr` does `changewhite` for the same reason). Sweeps reset
/// survivors to `current_white`, so the other white always means dead.
#[inline]
fn resurrect_if_dead(
    arena: &mut Arena<LuaString>,
    r: GcRef<LuaString>,
    current_white: Color,
) -> Option<GcRef<LuaString>> {
    if arena.color(r)? == current_white.other_white() {
        arena.set_color(r, current_white);
    }
    Some(r)
}

impl StringTable {
    pub fn new() -> Self {
        Self {
            slots: vec![InternSlot::Empty; MIN_STR_TAB_SIZE * 2],
            indexed_names: Vec::new(),
            count: 0,
            used: 0,
        }
    }

    pub(crate) fn indexed_name(
        &self,
        prefix: GcRef<LuaString>,
        index: u32,
        arena: &mut Arena<LuaString>,
        white: Color,
    ) -> Option<GcRef<LuaString>> {
        let slot = (prefix.index() ^ index) as usize % INDEXED_NAME_SLOTS;
        let entry = self.indexed_names.get(slot).copied().flatten()?;
        if entry.prefix != prefix || entry.index != index || arena.get(prefix).is_none() {
            return None;
        }
        resurrect_if_dead(arena, entry.result, white)
    }

    pub(crate) fn remember_indexed_name(
        &mut self,
        prefix: GcRef<LuaString>,
        index: u32,
        result: GcRef<LuaString>,
    ) {
        let entry = IndexedName {
            prefix,
            index,
            result,
        };
        let slot = (prefix.index() ^ index) as usize % INDEXED_NAME_SLOTS;
        if self.indexed_names.is_empty() {
            self.indexed_names.resize(INDEXED_NAME_SLOTS, None);
        }
        self.indexed_names[slot] = Some(entry);
    }

    /// Interns a string: returns the existing `GcRef` if the same content
    /// exists, otherwise allocates a new `LuaString` in the arena.
    ///
    /// `current_white` is the GC color assigned to newly allocated strings.
    pub fn intern(
        &mut self,
        data: &[u8],
        arena: &mut Arena<LuaString>,
        current_white: Color,
    ) -> GcRef<LuaString> {
        let hash = lua_hash(data);
        self.intern_hashed(data, hash, arena, current_white)
    }

    /// Interns a string using a caller-provided cached Lua hash.
    pub fn intern_hashed(
        &mut self,
        data: &[u8],
        hash: u32,
        arena: &mut Arena<LuaString>,
        current_white: Color,
    ) -> GcRef<LuaString> {
        self.intern_bytes(data, hash, arena, current_white)
    }

    /// Interns an owned byte vector using a caller-provided cached Lua hash.
    ///
    /// Existing strings are still deduplicated by content. When the string is
    /// new, the vector is moved into the arena allocation instead of copied.
    pub fn intern_hashed_owned(
        &mut self,
        data: Vec<u8>,
        hash: u32,
        arena: &mut Arena<LuaString>,
        current_white: Color,
    ) -> GcRef<LuaString> {
        self.intern_bytes(data, hash, arena, current_white)
    }

    /// Interns a slice of an existing interned string without allocating on a hit.
    pub fn intern_subslice(
        &mut self,
        source: GcRef<LuaString>,
        start: usize,
        end: usize,
        arena: &mut Arena<LuaString>,
        current_white: Color,
    ) -> Option<GcRef<LuaString>> {
        let len = end.checked_sub(start)?;
        let hash = {
            let s = arena.get(source)?;
            lua_hash(s.data().get(start..end)?)
        };
        let found = {
            let data = arena.get(source)?.data().get(start..end)?;
            let mask = self.slots.len() - 1;
            let mut index = (hash as usize) & mask;
            loop {
                match self.slots[index] {
                    InternSlot::Empty => break None,
                    InternSlot::Deleted => {}
                    InternSlot::String(h, r)
                        if h == hash
                            && arena
                                .get(r)
                                .is_some_and(|s| s.data().len() == len && s.data() == data) =>
                    {
                        break Some(r);
                    }
                    InternSlot::String(..) => {}
                }
                index = (index + 1) & mask;
            }
        };
        if let Some(r) = found {
            let _ = resurrect_if_dead(arena, r, current_white);
            return Some(r);
        }
        let bytes = arena.get(source)?.data().get(start..end)?.to_vec();
        Some(self.intern_hashed_owned(bytes, hash, arena, current_white))
    }

    fn intern_bytes<B: AsRef<[u8]> + Into<Box<[u8]>>>(
        &mut self,
        data: B,
        hash: u32,
        arena: &mut Arena<LuaString>,
        current_white: Color,
    ) -> GcRef<LuaString> {
        let mask = self.slots.len() - 1;
        let mut index = hash as usize & mask;
        let mut deleted = None;
        loop {
            match self.slots[index] {
                InternSlot::Empty => break,
                InternSlot::Deleted => {
                    deleted.get_or_insert(index);
                }
                InternSlot::String(h, r)
                    if h == hash && arena.get(r).is_some_and(|s| s.data() == data.as_ref()) =>
                {
                    let _ = resurrect_if_dead(arena, r, current_white);
                    return r;
                }
                InternSlot::String(..) => {}
            }
            index = (index + 1) & mask;
        }
        let r = arena.alloc(
            LuaString {
                hash,
                data: data.into(),
            },
            current_white,
        );
        self.slots[deleted.unwrap_or(index)] = InternSlot::String(hash, r);
        self.used += usize::from(deleted.is_none());
        self.count += 1;
        if self.count > self.bucket_count() {
            self.rehash(self.bucket_count() * 2, arena);
        } else if self.used >= self.slots.len() - self.slots.len() / 4 {
            // Heavy turnover can exhaust empty slots even with few live strings.
            self.rehash(self.bucket_count(), arena);
        }
        r
    }

    /// Returns the number of interned strings.
    #[inline]
    pub fn count(&self) -> usize {
        self.count
    }

    /// Returns the number of buckets.
    #[inline]
    pub fn bucket_count(&self) -> usize {
        self.slots.len() / 2
    }

    /// Ensures the table can accept `additional` new strings without
    /// repeated growth.
    pub fn reserve(&mut self, additional: usize, arena: &Arena<LuaString>) {
        let needed = self.count.saturating_add(additional);
        if needed <= self.bucket_count() {
            return;
        }
        let new_size = needed
            .next_power_of_two()
            .saturating_mul(2)
            .max(MIN_STR_TAB_SIZE);
        self.rehash(new_size, arena);
    }

    /// Shrinks the table if the load factor is below 25%.
    ///
    /// Called after GC sweep to reclaim bucket memory. Does not shrink
    /// below `MINSTRTABSIZE * 2` (64 buckets, matching PUC-Rio).
    pub fn maybe_shrink(&mut self, arena: &Arena<LuaString>) {
        if self.count < self.bucket_count() / 4 && self.bucket_count() > MIN_STR_TAB_SIZE * 2 {
            self.rehash(self.bucket_count() / 2, arena);
        }
    }

    /// Removes a `GcRef` from its bucket.
    ///
    /// Called during GC sweep when a string is collected. Decrements the
    /// count. The caller is responsible for freeing the arena slot.
    pub fn remove(&mut self, r: GcRef<LuaString>, arena: &Arena<LuaString>) {
        let Some(s) = arena.get(r) else {
            return;
        };
        let mask = self.slots.len() - 1;
        let mut index = s.hash as usize & mask;
        loop {
            match self.slots[index] {
                InternSlot::Empty => return,
                InternSlot::String(_, entry) if entry == r => {
                    self.slots[index] = InternSlot::Deleted;
                    self.count -= 1;
                    return;
                }
                _ => index = (index + 1) & mask,
            }
        }
    }

    /// Retains only entries for which `predicate` returns `true`.
    ///
    /// Used by the GC sweep phase to remove entries whose arena slots
    /// have been freed.
    pub fn retain<F>(&mut self, predicate: F)
    where
        F: Fn(GcRef<LuaString>) -> bool,
    {
        for slot in &mut self.slots {
            if let InternSlot::String(_, r) = *slot
                && !predicate(r)
            {
                *slot = InternSlot::Deleted;
                self.count -= 1;
            }
        }
    }

    /// Removes intern table entries that reference dead (freed) strings.
    ///
    /// After the GC sweep frees dead strings from the arena, those GcRefs
    /// become stale. This method removes them from the intern table so
    /// future lookups won't find freed slots.
    pub fn sweep_dead(&mut self, arena: &Arena<LuaString>) {
        self.retain(|r| arena.get(r).is_some());
    }

    /// Rehashes all entries into a new bucket array of the given size.
    fn rehash(&mut self, new_size: usize, arena: &Arena<LuaString>) {
        let mut slots = vec![InternSlot::Empty; new_size * 2];
        let mask = slots.len() - 1;
        let mut count = 0;
        for &slot in &self.slots {
            if let InternSlot::String(hash, r) = slot
                && arena.get(r).is_some()
            {
                let mut index = hash as usize & mask;
                while !matches!(slots[index], InternSlot::Empty) {
                    index = (index + 1) & mask;
                }
                slots[index] = slot;
                count += 1;
            }
        }
        self.slots = slots;
        self.count = count;
        self.used = count;
    }
}

impl Default for StringTable {
    fn default() -> Self {
        Self::new()
    }
}

// Static intern cache (pointer-keyed fast path)

/// Direct hash for static string pointers and pairs of 32-bit GC reference fields.
#[derive(Default)]
pub struct IdentityHasher(u64);

impl Hasher for IdentityHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, _bytes: &[u8]) {
        // Cache keys consist entirely of typed integer fields.
    }

    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.0 = n as u64;
    }

    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.0 = self.0.rotate_left(32) ^ u64::from(n);
    }
}

/// Pointer-keyed cache mapping a `&'static [u8]` address to its interned
/// `GcRef<LuaString>`. Entries are GC roots: they are marked during the
/// mark phase and never swept.
pub type StaticInternCache = HashMap<usize, GcRef<LuaString>, BuildHasherDefault<IdentityHasher>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_empty_string() {
        // Empty string: h = 0 (length), loop never runs (0 < step=1 is false).
        assert_eq!(lua_hash(b""), 0);
    }

    #[test]
    fn hash_single_char() {
        // len=1, h=1, step=1, l1=1: h = 1 ^ ((1<<5) + (1>>2) + 'a')
        // = 1 ^ (32 + 0 + 97) = 1 ^ 129 = 128
        assert_eq!(lua_hash(b"a"), 128);
    }

    #[test]
    fn hash_deterministic() {
        let h1 = lua_hash(b"hello");
        let h2 = lua_hash(b"hello");
        assert_eq!(h1, h2);
    }

    #[test]
    fn hash_different_strings_differ() {
        // Different content should (almost certainly) produce different hashes.
        assert_ne!(lua_hash(b"hello"), lua_hash(b"world"));
        assert_ne!(lua_hash(b"a"), lua_hash(b"b"));
    }

    #[test]
    fn hash_short_strings_sample_all() {
        // For len <= 31, step = 1, so all characters are hashed.
        // Changing any byte should change the hash.
        let h1 = lua_hash(b"abc");
        let h2 = lua_hash(b"aXc");
        assert_ne!(h1, h2);
    }

    #[test]
    fn hash_long_string_samples() {
        // For a 64-byte string, step = (64 >> 5) + 1 = 3.
        // Only ~21 characters are sampled, not all 64.
        let mut data = vec![b'a'; 64];
        let h1 = lua_hash(&data);

        // Change a byte at a position that is NOT sampled.
        // Sampled positions walk backward from 63 with step 3:
        // 63, 60, 57, 54, 51, 48, 45, 42, 39, 36, 33, 30, 27, 24,
        // 21, 18, 15, 12, 9, 6, 3, 0.
        // Position 1 is NOT in that list.
        data[1] = b'Z';
        let h2 = lua_hash(&data);
        assert_eq!(h1, h2, "unsampled position should not affect hash");

        // Change a byte at a position that IS sampled (position 63).
        data[1] = b'a'; // reset
        data[63] = b'Z';
        let h3 = lua_hash(&data);
        assert_ne!(h1, h3, "sampled position should affect hash");
    }

    #[test]
    fn hash_embedded_null() {
        // Lua strings may contain embedded nulls.
        let h1 = lua_hash(b"ab\0cd");
        let h2 = lua_hash(b"ab\0ce");
        assert_ne!(h1, h2);
    }

    #[test]
    fn lua_string_accessors() {
        let s = LuaString::new(b"hello", lua_hash(b"hello"));
        assert_eq!(s.data(), b"hello");
        assert_eq!(s.len(), 5);
        assert!(!s.is_empty());
        assert_eq!(s.as_str(), Some("hello"));
        assert_eq!(s.hash(), lua_hash(b"hello"));
    }

    #[test]
    fn lua_string_empty() {
        let s = LuaString::new(b"", lua_hash(b""));
        assert!(s.is_empty());
        assert_eq!(s.len(), 0);
        assert_eq!(s.data(), b"");
    }

    #[test]
    fn lua_string_non_utf8() {
        let data = &[0xFF, 0xFE, 0x00, 0x80];
        let s = LuaString::new(data, lua_hash(data));
        assert_eq!(s.as_str(), None);
        assert_eq!(s.data(), data);
    }

    #[test]
    fn lua_string_equality() {
        let s1 = LuaString::new(b"hello", lua_hash(b"hello"));
        let s2 = LuaString::new(b"hello", lua_hash(b"hello"));
        let s3 = LuaString::new(b"world", lua_hash(b"world"));
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
    }

    #[test]
    fn lua_string_debug() {
        let s = LuaString::new(b"test", lua_hash(b"test"));
        let debug = format!("{s:?}");
        assert!(debug.contains("test"));
    }

    #[test]
    fn lua_string_display() {
        let s = LuaString::new(b"hello world", lua_hash(b"hello world"));
        assert_eq!(format!("{s}"), "hello world");
    }

    #[test]
    fn lua_string_trace_is_noop() {
        let s = LuaString::new(b"test", lua_hash(b"test"));
        assert!(!s.needs_trace());
        s.trace(); // no-op, should not panic
    }

    #[test]
    fn intern_creates_string() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let r = table.intern(b"hello", &mut arena, Color::White0);
        let Some(s) = arena.get(r) else {
            unreachable!("arena lookup should succeed");
        };
        assert_eq!(s.data(), b"hello");
        assert_eq!(s.hash(), lua_hash(b"hello"));
        assert_eq!(table.count(), 1);
    }

    #[test]
    fn intern_deduplicates() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let r1 = table.intern(b"hello", &mut arena, Color::White0);
        let r2 = table.intern(b"hello", &mut arena, Color::White0);
        assert_eq!(r1, r2, "same content should return same GcRef");
        assert_eq!(table.count(), 1, "should not allocate twice");
        assert_eq!(arena.len(), 1);
    }

    #[test]
    fn indexed_names_revive_unswept_results_and_miss_after_slot_reuse() {
        let mut arena = Arena::new();
        let mut strings = StringTable::new();
        let prefix = strings.intern(b"frame", &mut arena, Color::White1);
        let old = strings.intern(b"frame1", &mut arena, Color::White0);
        strings.remember_indexed_name(prefix, 1, old);
        assert_eq!(
            strings.indexed_name(prefix, 1, &mut arena, Color::White1),
            Some(old)
        );
        assert_eq!(arena.color(old), Some(Color::White1));
        strings.remove(old, &arena);
        arena.free(old);
        let other = strings.intern(b"other", &mut arena, Color::White1);
        assert_eq!(old.index(), other.index());
        assert_eq!(
            strings.indexed_name(prefix, 1, &mut arena, Color::White1),
            None
        );
    }

    #[test]
    fn intern_hashed_deduplicates() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let hash = lua_hash(b"hello");

        let r1 = table.intern_hashed(b"hello", hash, &mut arena, Color::White0);
        let r2 = table.intern_hashed(b"hello", hash, &mut arena, Color::White0);

        assert_eq!(r1, r2, "same content should return same GcRef");
        assert_eq!(table.count(), 1, "should not allocate twice");
        assert_eq!(arena.len(), 1);
    }

    #[test]
    fn reinterning_a_dead_string_survives_the_string_sweep() {
        // Allocated under White0, then the atomic phase flips current white
        // to White1: the unreached string now carries the dead (other) white.
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let hash = lua_hash(b"reused");
        let dead = table.intern_hashed(b"reused", hash, &mut arena, Color::White0);

        let revived = table.intern_hashed(b"reused", hash, &mut arena, Color::White1);
        assert_eq!(revived, dead);
        assert_eq!(arena.color(revived), Some(Color::White1));

        let (freed, _, done) = arena.sweep_partial(Color::White0, Color::White1, 0, 64);
        assert!(done);
        assert_eq!(freed, 0, "a re-interned string must not be swept");
        assert_eq!(
            arena.get(revived).expect("string survives").data(),
            b"reused"
        );
    }

    #[test]
    fn reinterning_owned_bytes_revives_a_dead_string() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let hash = lua_hash(b"owned");
        let dead = table.intern_hashed_owned(b"owned".to_vec(), hash, &mut arena, Color::White0);

        let revived = table.intern_hashed_owned(b"owned".to_vec(), hash, &mut arena, Color::White1);
        assert_eq!(revived, dead);

        let (freed, _, _) = arena.sweep_partial(Color::White0, Color::White1, 0, 64);
        assert_eq!(freed, 0);
        assert!(arena.get(revived).is_some());
    }

    #[test]
    fn unreferenced_dead_string_is_still_swept() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let dead = table.intern(b"garbage", &mut arena, Color::White0);

        let (freed, _, _) = arena.sweep_partial(Color::White0, Color::White1, 0, 64);
        assert_eq!(freed, 1);
        assert!(arena.get(dead).is_none());
    }

    #[test]
    fn intern_hashed_owned_deduplicates() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let hash = lua_hash(b"hello");

        let r1 = table.intern_hashed_owned(b"hello".to_vec(), hash, &mut arena, Color::White0);
        let r2 = table.intern_hashed_owned(b"hello".to_vec(), hash, &mut arena, Color::White0);

        assert_eq!(r1, r2, "same content should return same GcRef");
        assert_eq!(table.count(), 1, "should not allocate twice");
        assert_eq!(arena.len(), 1);
        assert_eq!(
            arena.get(r1).expect("interned string should exist").data(),
            b"hello"
        );
    }

    #[test]
    fn intern_different_strings() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let r1 = table.intern(b"hello", &mut arena, Color::White0);
        let r2 = table.intern(b"world", &mut arena, Color::White0);
        assert_ne!(r1, r2);
        assert_eq!(table.count(), 2);
        assert_eq!(arena.len(), 2);
    }

    #[test]
    fn intern_empty_string() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let r = table.intern(b"", &mut arena, Color::White0);
        let Some(s) = arena.get(r) else {
            unreachable!("arena lookup should succeed");
        };
        assert!(s.is_empty());
        assert_eq!(table.count(), 1);
    }

    #[test]
    fn intern_with_embedded_null() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let data = b"hello\0world";
        let r = table.intern(data, &mut arena, Color::White0);
        let Some(s) = arena.get(r) else {
            unreachable!("arena lookup should succeed");
        };
        assert_eq!(s.data(), data);
        assert_eq!(s.len(), 11);
    }

    #[test]
    fn intern_triggers_resize() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let initial_buckets = table.bucket_count();
        assert_eq!(initial_buckets, MIN_STR_TAB_SIZE);

        // Intern enough strings to trigger resize (count > bucket_count).
        for i in 0..=initial_buckets {
            let data = format!("string_{i}");
            table.intern(data.as_bytes(), &mut arena, Color::White0);
        }

        assert_eq!(table.count(), initial_buckets + 1);
        assert_eq!(
            table.bucket_count(),
            initial_buckets * 2,
            "should have doubled"
        );

        // Verify all strings are still findable after resize.
        for i in 0..=initial_buckets {
            let data = format!("string_{i}");
            let r = table.intern(data.as_bytes(), &mut arena, Color::White0);
            let Some(s) = arena.get(r) else {
                unreachable!("arena lookup should succeed");
            };
            assert_eq!(s.data(), data.as_bytes());
        }
        // Count should not have increased (all were found).
        assert_eq!(table.count(), initial_buckets + 1);
    }

    #[test]
    fn reserve_leaves_growth_slack() {
        let arena = Arena::new();
        let mut table = StringTable::new();
        let initial_buckets = table.bucket_count();

        table.reserve(initial_buckets + 1, &arena);

        assert_eq!(
            table.bucket_count(),
            initial_buckets * 4,
            "reserve should avoid immediately rehashing again after a near-capacity hint"
        );
    }

    #[test]
    fn remove_decrements_count() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let r1 = table.intern(b"hello", &mut arena, Color::White0);
        let r2 = table.intern(b"world", &mut arena, Color::White0);
        assert_eq!(table.count(), 2);

        table.remove(r1, &arena);
        assert_eq!(table.count(), 1);

        // r2 should still be findable.
        let r2_again = table.intern(b"world", &mut arena, Color::White0);
        assert_eq!(r2, r2_again);
        assert_eq!(table.count(), 1);
    }

    #[test]
    fn maybe_shrink_below_threshold() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        // Grow the table first.
        let mut refs = Vec::new();
        for i in 0..65 {
            let data = format!("s{i}");
            refs.push(table.intern(data.as_bytes(), &mut arena, Color::White0));
        }
        // Should have grown past 64 buckets.
        assert!(table.bucket_count() > MIN_STR_TAB_SIZE * 2);
        let large_bucket_count = table.bucket_count();

        // Remove most strings to drop below 25% load.
        for &r in &refs[..60] {
            table.remove(r, &arena);
        }
        assert_eq!(table.count(), 5);

        table.maybe_shrink(&arena);
        assert!(
            table.bucket_count() < large_bucket_count,
            "should have shrunk"
        );

        // Remaining strings should still be findable.
        for &r in &refs[60..] {
            assert!(arena.get(r).is_some());
        }
    }

    #[test]
    fn no_shrink_below_minimum() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        // Intern and remove a single string.
        let r = table.intern(b"x", &mut arena, Color::White0);
        table.remove(r, &arena);
        assert_eq!(table.count(), 0);

        // Should not shrink below MINSTRTABSIZE.
        table.maybe_shrink(&arena);
        assert_eq!(table.bucket_count(), MIN_STR_TAB_SIZE);
    }

    #[test]
    fn string_table_default() {
        let table = StringTable::default();
        assert_eq!(table.count(), 0);
        assert_eq!(table.bucket_count(), MIN_STR_TAB_SIZE);
    }

    #[test]
    fn interning_preserves_identity_across_types() {
        // Verify that interning the same content from different sources
        // always returns the same GcRef.
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        let from_literal = table.intern(b"test", &mut arena, Color::White0);
        let from_string = table.intern(b"test", &mut arena, Color::White0);
        let from_vec = table.intern(b"test".as_ref(), &mut arena, Color::White0);

        assert_eq!(from_literal, from_string);
        assert_eq!(from_string, from_vec);
    }

    #[test]
    fn identity_hasher_returns_written_usize() {
        use std::hash::Hasher;
        let mut h = IdentityHasher::default();
        h.write_usize(0xDEAD_BEEF);
        assert_eq!(h.finish(), 0xDEAD_BEEF);
    }

    #[test]
    fn identity_hasher_ignores_byte_writes() {
        use std::hash::Hasher;
        let mut h = IdentityHasher::default();
        h.write(&[1, 2, 3, 4]);
        assert_eq!(h.finish(), 0, "write() should be a no-op");
    }

    #[test]
    fn static_intern_cache_stores_ref() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let mut cache = StaticInternCache::default();

        const KEY: &[u8] = b"static_literal";
        let key_ptr = KEY.as_ptr() as usize;

        // First insert — simulate what intern_string_static does.
        let r = table.intern(KEY, &mut arena, Color::White0);
        cache.insert(key_ptr, r);

        // Second lookup hits cache.
        assert_eq!(cache.get(&key_ptr).copied(), Some(r));
    }

    #[test]
    fn collision_chain_survives_deletion_and_churn() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();
        let white = Color::White0;
        // Start at the last slot so the probe wraps through slot zero.
        let hash = u32::MAX;
        let first = table.intern_hashed(b"first", hash, &mut arena, white);
        let last = table.intern_hashed(b"last", hash, &mut arena, white);
        table.remove(first, &arena);
        assert_eq!(table.intern_hashed(b"last", hash, &mut arena, white), last);
        for i in 0..256u32 {
            let r = table.intern_hashed(&i.to_le_bytes(), i, &mut arena, white);
            table.remove(r, &arena);
            arena.free(r);
        }
        assert_eq!(table.count(), 1);
        assert_eq!(table.intern_hashed(b"last", hash, &mut arena, white), last);
    }

    #[test]
    fn stress_many_strings() {
        let mut arena = Arena::new();
        let mut table = StringTable::new();

        // Intern 1000 unique strings.
        let mut refs = Vec::new();
        for i in 0..1000 {
            let data = format!("key_{i:04}");
            refs.push(table.intern(data.as_bytes(), &mut arena, Color::White0));
        }
        assert_eq!(table.count(), 1000);
        assert_eq!(arena.len(), 1000);

        // Verify all are still retrievable and deduplicated.
        for (i, &expected_ref) in refs.iter().enumerate() {
            let data = format!("key_{i:04}");
            let r = table.intern(data.as_bytes(), &mut arena, Color::White0);
            assert_eq!(r, expected_ref);
        }
        assert_eq!(table.count(), 1000);
    }
}
