//! Bounded, path-sensitive abstract execution for secret values and combat restrictions.
//!
//! The model follows the 12.0 secret-value rules for tainted (addon) code:
//! secrets may be stored, passed to functions that accept them
//! (`SecretArguments = "AllowedWhenTainted"`), concatenated and formatted (the result
//! stays secret). Boolean tests, comparisons, arithmetic, length and indexing on a
//! secret, and secrets passed to `NotAllowed`/`AllowedWhenUntainted` functions are
//! errors. Protected frames reject layout and attribute changes during combat.
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaBlock, LuaCallExpr, LuaClosureExpr, LuaExpr, LuaForRangeStat,
    LuaForStat, LuaFuncStat, LuaIndexExpr, LuaIndexKey, LuaLiteralToken, LuaStat,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    analyzer::{Location, LuaUnit, source_location},
    api_doc::{ApiKind, ApiRecord, ApiSlot},
    builtins,
    encoding::Document,
    syntax, widgets,
    xml::Frame,
};

/// Clean, may-be-secret, or unknown across an explicit boundary.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ValueState {
    #[default]
    Clean,
    Unknown,
    Secret,
}

/// One source, transfer or boundary in a propagation chain.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct FlowStep {
    pub location: Location,
    pub detail: String,
}

/// A restricted sink or an explicit gap in static reasoning.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    Boundary,
    SecretArgument,
    SecretOperation,
    Combat,
}

/// Evidence for a sink or an analysis boundary.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct FlowFinding {
    pub kind: FindingKind,
    pub location: Location,
    pub subject: String,
    pub state: ValueState,
    pub chain: Vec<FlowStep>,
    pub omitted_steps: usize,
}

/// Findings across loaded units, with explicit bounded coverage.
///
/// By default only confirmed findings are listed: secret values reaching a restricted
/// argument or operation, and unguarded protected calls. Boundaries and findings whose
/// value is only unknown are counted in `unknown_count` unless explicitly requested.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FlowReport {
    pub findings: Vec<FlowFinding>,
    pub limited: bool,
    #[serde(default)]
    pub unknown_count: usize,
}

/// Reporting switches and the XML frame environment for flow analysis.
#[derive(Debug, Default, Clone)]
pub struct FlowOptions {
    /// List analysis boundaries and unknown-state findings instead of only counting them.
    pub include_unknown: bool,
    /// XML frames and templates in scope, used to type named frames and detect
    /// protected (secure) frames.
    pub frames: Vec<Frame>,
}

impl FlowFinding {
    /// Whether the finding proves a restricted use rather than a gap in reasoning.
    pub fn is_confirmed(&self) -> bool {
        self.kind.confirmed(self.state)
    }
}

impl FindingKind {
    fn confirmed(self, state: ValueState) -> bool {
        match self {
            Self::Combat => true,
            Self::SecretArgument | Self::SecretOperation => state == ValueState::Secret,
            Self::Boundary => false,
        }
    }
}

impl FlowReport {
    /// Keep confirmed findings and count everything else.
    pub fn confirmed(mut self) -> Self {
        let before = self.findings.len();
        self.findings.retain(FlowFinding::is_confirmed);
        self.unknown_count += before - self.findings.len();
        self
    }
}

const MAX_STEPS: usize = 240_000;
const MAX_TOTAL_UNIT_STEPS: usize = 2_400_000;
const MAX_DISPATCH_RUN_STEPS: usize = 60_000;
const MAX_TOTAL_DISPATCH_STEPS: usize = 1_200_000;
const MAX_CALL_DEPTH: usize = 24;
const MAX_RECURSION: usize = 2;
const MAX_CHAIN: usize = 32;
const MAX_EVENT_RUNS: usize = 12;
const MAX_OBJECT_IDS: usize = 16;
const GLOBAL_TABLE: usize = 0;
const SUMMARY_OBJECT: usize = 1;

#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum FieldKey {
    #[default]
    Any,
    ArrayElement,
    Integer(i64),
    Name(String),
}

impl From<&str> for FieldKey {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}
const MAX_STRUCT_DEPTH: usize = 3;

/// Predicates whose true result proves the argument is accessible.
const ACCESS_WHEN_TRUE: &[&str] = &["canaccessvalue", "canaccesstable", "canaccessallvalues"];
/// Predicates whose false result proves the argument is accessible.
const ACCESS_WHEN_FALSE: &[&str] = &["issecretvalue", "issecrettable", "hasanysecretvalues"];

/// A single table or frame is the usual case. Joined references retain their
/// numeric order because equal-severity findings keep their first evidence.
/// Sets wider than `MAX_OBJECT_IDS` collapse to `Summary` so points-to operations
/// stay O(1) instead of scanning the whole heap.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
enum ObjectIds {
    #[default]
    Empty,
    One(usize),
    Many(Rc<Vec<usize>>),
    Summary,
}

impl std::ops::Deref for ObjectIds {
    type Target = [usize];

    fn deref(&self) -> &[usize] {
        match self {
            Self::Empty => &[],
            Self::One(id) => std::slice::from_ref(id),
            Self::Many(ids) => ids,
            Self::Summary => &[SUMMARY_OBJECT],
        }
    }
}

impl ObjectIds {
    fn is_summary(&self) -> bool {
        matches!(self, Self::Summary)
    }

    fn union(&mut self, other: &Self) {
        if matches!(self, Self::Summary) || other.is_empty() || self == other {
            return;
        }
        if matches!(other, Self::Summary) {
            *self = Self::Summary;
            return;
        }
        if self.is_empty() {
            self.clone_from(other);
            return;
        }
        if let Self::Many(ids) = self
            && let Self::One(id) = other
        {
            if let Err(at) = ids.binary_search(id) {
                if ids.len() >= MAX_OBJECT_IDS {
                    *self = Self::Summary;
                } else {
                    Rc::make_mut(ids).insert(at, *id);
                }
            }
            return;
        }
        let mut ids = self.to_vec();
        ids.extend_from_slice(other);
        ids.sort_unstable();
        ids.dedup();
        if ids.len() > MAX_OBJECT_IDS {
            *self = Self::Summary;
        } else {
            *self = Self::Many(Rc::new(ids));
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Abstract {
    state: ValueState,
    truthy: Option<bool>,
    objects: ObjectIds,
    integer: Option<i64>,
    open_tail: bool,
    callable: Option<usize>,
    literal: Option<String>,
    native: Option<String>,
    /// `(target_path, root_binding_id, root_version, field_epoch, accessible_when_true, declassify_contents)`
    /// when this value holds the boolean result of a 1-arg secret/access predicate (e.g. `local s = issecretvalue(x)`).
    guard_fact: Option<(String, Option<usize>, u64, u64, bool, bool)>,
    event_parameter: bool,
    protected: bool,
    chain: Option<Rc<Vec<FlowStep>>>,
    omitted_steps: usize,
}

impl Abstract {
    fn string(&self) -> Option<&str> {
        self.literal
            .as_deref()
            .filter(|_| self.state == ValueState::Clean)
    }

    fn chain_slice(&self) -> &[FlowStep] {
        self.chain.as_deref().map_or(&[], Vec::as_slice)
    }

    fn step_with(mut self, location: &Location, detail: &str, track_unknown: bool) -> Self {
        if self.state == ValueState::Secret || (track_unknown && self.state == ValueState::Unknown)
        {
            let chain = Rc::make_mut(self.chain.get_or_insert_with(|| Rc::new(Vec::new())));
            if chain.len() == MAX_CHAIN {
                chain.remove(1);
                self.omitted_steps += 1;
            }
            chain.push(FlowStep {
                location: location.clone(),
                detail: detail.into(),
            });
        }
        self
    }

    fn join_nil_changes(&self) -> bool {
        self.truthy == Some(true)
            || self.integer.is_some()
            || self.callable.is_some()
            || self.literal.is_some()
            || self.native.is_some()
            || self.guard_fact.is_some()
            || self.event_parameter
    }

    fn join(mut self, other: Self) -> Self {
        self.protected |= other.protected;
        self.event_parameter &= other.event_parameter;
        fn keep_agreement<T: PartialEq>(left: &mut Option<T>, right: &Option<T>) {
            if left != right {
                *left = None;
            }
        }
        keep_agreement(&mut self.native, &other.native);
        keep_agreement(&mut self.guard_fact, &other.guard_fact);
        keep_agreement(&mut self.truthy, &other.truthy);
        keep_agreement(&mut self.integer, &other.integer);
        keep_agreement(&mut self.callable, &other.callable);
        keep_agreement(&mut self.literal, &other.literal);
        self.objects.union(&other.objects);
        self.join_state(&other)
    }

    fn join_state(mut self, other: &Self) -> Self {
        if self.state < other.state {
            self.state = other.state;
            self.chain.clone_from(&other.chain);
            self.omitted_steps = other.omitted_steps;
        }
        self
    }

    fn object(id: usize) -> Self {
        Self {
            objects: ObjectIds::One(id),
            truthy: Some(true),
            ..Self::default()
        }
    }

    fn sole_object(&self) -> Option<usize> {
        match self.objects {
            ObjectIds::One(id) => Some(id),
            _ => None,
        }
    }

    fn nil() -> Self {
        Self {
            truthy: Some(false),
            ..Self::default()
        }
    }

    fn scalar(mut self) -> Self {
        self.open_tail = false;
        self
    }

    fn repeated(mut self) -> Self {
        self.open_tail = true;
        self
    }

    /// A value derived from inputs: clean unless one of them is not.
    fn derived(inputs: &[Self], location: &Location, detail: &str, track_unknown: bool) -> Self {
        inputs
            .iter()
            .fold(Self::default(), |value, input| value.join_state(input))
            .step_with(location, detail, track_unknown)
    }
}

enum AssignmentTarget {
    Name(String),
    Field(ObjectIds, FieldKey),
    Unsupported,
}

#[derive(Debug, Clone, Default)]
struct Scopes(Option<Rc<Scope>>);

#[derive(Debug, Clone)]
struct Scope {
    parent: Scopes,
    names: BTreeMap<String, usize>,
}

impl Scopes {
    fn push(&mut self) {
        self.0 = Some(Rc::new(Scope {
            parent: self.clone(),
            names: BTreeMap::new(),
        }));
    }

    fn pop(&mut self) {
        self.0 = self.0.take().and_then(|scope| scope.parent.0.clone());
    }

    fn binding(&self, name: &str) -> Option<usize> {
        let mut scope = self.0.as_deref();
        while let Some(current) = scope {
            if let Some(&id) = current.names.get(name) {
                return Some(id);
            }
            scope = current.parent.0.as_deref();
        }
        None
    }
}

// Keep object ranges together for table iteration. Wide ranges split into shared
// hash buckets so a branch copies and rejoins just the path to the field it wrote.
const OBJECTS_PER_PAGE: usize = 32;
const MAX_LEAF_ENTRIES: usize = 32;
const BUCKET_BITS: u32 = 4;
const BUCKETS: usize = 1 << BUCKET_BITS;

type Entries<K> = BTreeMap<(usize, K), Abstract>;

#[derive(Debug, Clone)]
enum Page<K> {
    Leaf(Entries<K>),
    Branch(Box<[Rc<Self>; BUCKETS]>),
}

impl<K> Default for Page<K> {
    fn default() -> Self {
        Self::Leaf(BTreeMap::new())
    }
}

fn key_hash(key: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

fn bucket(hash: u64, shift: u32) -> usize {
    (hash >> shift) as usize & (BUCKETS - 1)
}

impl<K: Clone + Ord + Hash> Page<K> {
    fn split(&mut self, shift: u32) {
        let Self::Leaf(entries) = self else { return };
        let empty = Rc::<Self>::default();
        let mut children = Box::new(std::array::from_fn(|_| Rc::clone(&empty)));
        for (key, value) in std::mem::take(entries) {
            let hash = key_hash(&key);
            Rc::make_mut(&mut children[bucket(hash, shift)]).insert(
                key,
                value,
                hash,
                shift + BUCKET_BITS,
            );
        }
        *self = Self::Branch(children);
    }

    fn insert(&mut self, key: (usize, K), value: Abstract, hash: u64, shift: u32) {
        match self {
            Self::Leaf(entries) => {
                entries.insert(key, value);
                if entries.len() > MAX_LEAF_ENTRIES && shift < u64::BITS {
                    self.split(shift);
                }
            }
            Self::Branch(children) => {
                Rc::make_mut(&mut children[bucket(hash, shift)]).insert(
                    key,
                    value,
                    hash,
                    shift + BUCKET_BITS,
                );
            }
        }
    }

    fn get(&self, key: &(usize, K)) -> Option<&Abstract> {
        if let Self::Leaf(entries) = self {
            return entries.get(key);
        }
        let mut hash = key_hash(key);
        let mut page = self;
        loop {
            match page {
                Self::Leaf(entries) => return entries.get(key),
                Self::Branch(children) => page = &children[bucket(hash, 0)],
            }
            hash >>= BUCKET_BITS;
        }
    }

    fn remove(&mut self, key: &(usize, K), hash: u64) -> Option<Abstract> {
        match self {
            Self::Leaf(entries) => entries.remove(key),
            Self::Branch(children) => {
                Rc::make_mut(&mut children[bucket(hash, 0)]).remove(key, hash >> BUCKET_BITS)
            }
        }
    }

    fn changed_leaves<'a>(
        page: &'a Rc<Self>,
        before: Option<&Rc<Self>>,
        visit: &mut impl FnMut(&'a Entries<K>) -> bool,
    ) -> bool {
        if before.is_some_and(|old| Rc::ptr_eq(old, page)) {
            return true;
        }
        match &**page {
            Self::Leaf(entries) => visit(entries),
            Self::Branch(children) => {
                let previous = before.and_then(|old| match &**old {
                    Self::Branch(children) => Some(children),
                    Self::Leaf(_) => None,
                });
                children
                    .iter()
                    .enumerate()
                    .all(|(i, child)| Self::changed_leaves(child, previous.map(|p| &p[i]), visit))
            }
        }
    }

    fn join_nil(page: &mut Rc<Self>) {
        match &**page {
            Self::Leaf(entries) => {
                if !entries.values().any(Abstract::join_nil_changes) {
                    return;
                }
                let Self::Leaf(entries) = Rc::make_mut(page) else {
                    unreachable!()
                };
                for value in entries.values_mut() {
                    if value.join_nil_changes() {
                        *value = std::mem::take(value).join(Abstract::nil());
                    }
                }
            }
            Self::Branch(_) => {
                let Self::Branch(children) = Rc::make_mut(page) else {
                    unreachable!()
                };
                for child in children.iter_mut() {
                    Self::join_nil(child);
                }
            }
        }
    }

    fn merge(left: &mut Rc<Self>, right: Rc<Self>, shift: u32) {
        if Rc::ptr_eq(left, &right) {
            return;
        }
        if matches!(&*right, Self::Leaf(entries) if entries.is_empty()) {
            Self::join_nil(left);
            return;
        }
        if matches!(&**left, Self::Leaf(entries) if entries.is_empty()) {
            *left = right;
            Self::join_nil(left);
            return;
        }
        let left = Rc::make_mut(left);
        let mut right = Rc::unwrap_or_clone(right);
        if matches!(right, Self::Branch(_)) {
            left.split(shift);
        } else if matches!(left, Self::Branch(_)) {
            right.split(shift);
        }
        match (&mut *left, right) {
            (Self::Leaf(a), Self::Leaf(b)) => {
                merge_values_map(a, b);
                if a.len() > MAX_LEAF_ENTRIES && shift < u64::BITS {
                    left.split(shift);
                }
            }
            (Self::Branch(a), Self::Branch(b)) => {
                for (a, b) in a.iter_mut().zip(*b) {
                    Self::merge(a, b, shift + BUCKET_BITS);
                }
            }
            _ => unreachable!("both pages have the same partition"),
        }
    }
}

/// Persistent 16-way MSB radix trie keyed by `usize`.
/// Writes copy only the O(log_16 N) path to the modified slot; merges and
/// fixed-point comparisons skip unchanged subtrees in O(1) via `Rc::ptr_eq`.
#[derive(Debug, Default, Clone)]
enum RadixNode<V> {
    #[default]
    Empty,
    Leaf(usize, V),
    Branch(Box<[Rc<Self>; BUCKETS]>),
}

#[inline]
fn radix_fits(key: usize, shift: u32) -> bool {
    shift + BUCKET_BITS >= usize::BITS || (key >> (shift + BUCKET_BITS)) == 0
}

#[inline]
fn radix_slot(key: usize, shift: u32) -> usize {
    (key >> shift) & (BUCKETS - 1)
}

impl<V: Clone> RadixNode<V> {
    fn empty_branch() -> Box<[Rc<Self>; BUCKETS]> {
        let empty = Rc::new(Self::Empty);
        Box::new(std::array::from_fn(|_| Rc::clone(&empty)))
    }

    fn get(&self, key: usize, mut shift: u32) -> Option<&V> {
        let mut node = self;
        loop {
            match node {
                Self::Empty => return None,
                Self::Leaf(k, v) => return (*k == key).then_some(v),
                Self::Branch(children) => {
                    node = &children[radix_slot(key, shift)];
                    shift = shift.saturating_sub(BUCKET_BITS);
                }
            }
        }
    }

    fn remove(node: &mut Rc<Self>, key: usize, shift: u32) -> Option<V> {
        match &**node {
            Self::Empty => None,
            Self::Leaf(k, _) if *k != key => None,
            Self::Leaf(_, _) => {
                let Self::Leaf(_, v) = std::mem::take(Rc::make_mut(node)) else {
                    unreachable!()
                };
                Some(v)
            }
            Self::Branch(_) => {
                let Self::Branch(children) = Rc::make_mut(node) else {
                    unreachable!()
                };
                Self::remove(
                    &mut children[radix_slot(key, shift)],
                    key,
                    shift.saturating_sub(BUCKET_BITS),
                )
            }
        }
    }

    fn apply_one_sided(node: &mut Rc<Self>, one_sided: &impl Fn(&mut V)) {
        match &**node {
            Self::Empty => {}
            Self::Leaf(_, _) => {
                let Self::Leaf(_, v) = Rc::make_mut(node) else {
                    unreachable!()
                };
                one_sided(v);
            }
            Self::Branch(_) => {
                let Self::Branch(children) = Rc::make_mut(node) else {
                    unreachable!()
                };
                for child in children.iter_mut() {
                    Self::apply_one_sided(child, one_sided);
                }
            }
        }
    }

    fn merge(
        left: &mut Rc<Self>,
        right: Rc<Self>,
        shift: u32,
        merge_val: &impl Fn(&mut V, V),
        one_sided: &impl Fn(&mut V),
    ) {
        if Rc::ptr_eq(left, &right) {
            return;
        }
        match (&**left, &*right) {
            (Self::Empty, Self::Empty) => {}
            (Self::Empty, _) => {
                *left = right;
                Self::apply_one_sided(left, one_sided);
            }
            (_, Self::Empty) => {
                Self::apply_one_sided(left, one_sided);
            }
            (Self::Leaf(lk, _), Self::Leaf(rk, _)) if lk == rk => {
                let Self::Leaf(_, lv) = Rc::make_mut(left) else {
                    unreachable!()
                };
                let Self::Leaf(_, rv) = Rc::unwrap_or_clone(right) else {
                    unreachable!()
                };
                merge_val(lv, rv);
            }
            (Self::Leaf(lk, _), Self::Leaf(rk, _)) => {
                let (lk, rk) = (*lk, *rk);
                let Self::Leaf(_, mut lv) = std::mem::take(Rc::make_mut(left)) else {
                    unreachable!()
                };
                let Self::Leaf(_, mut rv) = Rc::unwrap_or_clone(right) else {
                    unreachable!()
                };
                let mut children = Self::empty_branch();
                let ls = radix_slot(lk, shift);
                let rs = radix_slot(rk, shift);
                if ls == rs {
                    children[ls] = Rc::new(Self::Leaf(lk, lv));
                    Self::merge(
                        &mut children[ls],
                        Rc::new(Self::Leaf(rk, rv)),
                        shift.saturating_sub(BUCKET_BITS),
                        merge_val,
                        one_sided,
                    );
                } else {
                    one_sided(&mut lv);
                    one_sided(&mut rv);
                    children[ls] = Rc::new(Self::Leaf(lk, lv));
                    children[rs] = Rc::new(Self::Leaf(rk, rv));
                }
                *Rc::make_mut(left) = Self::Branch(children);
            }
            (Self::Branch(_), Self::Branch(_)) => {
                let Self::Branch(la) = Rc::make_mut(left) else {
                    unreachable!()
                };
                let Self::Branch(rb) = Rc::unwrap_or_clone(right) else {
                    unreachable!()
                };
                for (a, b) in la.iter_mut().zip(*rb) {
                    Self::merge(
                        a,
                        b,
                        shift.saturating_sub(BUCKET_BITS),
                        merge_val,
                        one_sided,
                    );
                }
            }
            (Self::Branch(_), Self::Leaf(rk, _)) => {
                let target = radix_slot(*rk, shift);
                let Self::Branch(la) = Rc::make_mut(left) else {
                    unreachable!()
                };
                for (i, child) in la.iter_mut().enumerate() {
                    if i == target {
                        Self::merge(
                            child,
                            Rc::clone(&right),
                            shift.saturating_sub(BUCKET_BITS),
                            merge_val,
                            one_sided,
                        );
                    } else {
                        Self::apply_one_sided(child, one_sided);
                    }
                }
            }
            (Self::Leaf(lk, _), Self::Branch(_)) => {
                let target = radix_slot(*lk, shift);
                let left_leaf = Rc::clone(left);
                let Self::Branch(mut rb) = Rc::unwrap_or_clone(right) else {
                    unreachable!()
                };
                for (i, child) in rb.iter_mut().enumerate() {
                    if i == target {
                        let mut slot = Rc::clone(&left_leaf);
                        let right_child = std::mem::replace(child, Rc::new(Self::Empty));
                        Self::merge(
                            &mut slot,
                            right_child,
                            shift.saturating_sub(BUCKET_BITS),
                            merge_val,
                            one_sided,
                        );
                        *child = slot;
                    } else {
                        Self::apply_one_sided(child, one_sided);
                    }
                }
                *Rc::make_mut(left) = Self::Branch(rb);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct RadixMap<V> {
    root: Rc<RadixNode<V>>,
    shift: u32,
}

impl<V> Default for RadixMap<V> {
    fn default() -> Self {
        Self {
            root: Rc::new(RadixNode::Empty),
            shift: 0,
        }
    }
}

impl<V: Clone> RadixMap<V> {
    fn ptr_eq(&self, other: &Self) -> bool {
        self.shift == other.shift && Rc::ptr_eq(&self.root, &other.root)
    }

    fn grow_once(&mut self) {
        if matches!(*self.root, RadixNode::Branch(_)) {
            let mut children = RadixNode::empty_branch();
            children[0] = Rc::clone(&self.root);
            self.root = Rc::new(RadixNode::Branch(children));
        }
        self.shift += BUCKET_BITS;
    }

    fn ensure_fits(&mut self, key: usize) {
        if matches!(*self.root, RadixNode::Empty) {
            let mut shift = 0;
            while !radix_fits(key, shift) {
                shift += BUCKET_BITS;
            }
            self.shift = shift;
            return;
        }
        while !radix_fits(key, self.shift) {
            self.grow_once();
        }
    }

    fn get(&self, key: usize) -> Option<&V> {
        if !radix_fits(key, self.shift) {
            return None;
        }
        self.root.get(key, self.shift)
    }

    fn insert(&mut self, key: usize, value: V) {
        self.ensure_fits(key);
        fn insert_node<V: Clone>(node: &mut Rc<RadixNode<V>>, key: usize, value: V, shift: u32) {
            match Rc::make_mut(node) {
                RadixNode::Empty => *Rc::make_mut(node) = RadixNode::Leaf(key, value),
                RadixNode::Leaf(existing_k, existing_v) if *existing_k == key => {
                    *existing_v = value;
                }
                leaf @ RadixNode::Leaf(_, _) => {
                    let RadixNode::Leaf(old_k, old_v) = std::mem::take(leaf) else {
                        unreachable!()
                    };
                    let mut children = RadixNode::empty_branch();
                    children[radix_slot(old_k, shift)] = Rc::new(RadixNode::Leaf(old_k, old_v));
                    *leaf = RadixNode::Branch(children);
                    let RadixNode::Branch(children) = leaf else {
                        unreachable!()
                    };
                    insert_node(
                        &mut children[radix_slot(key, shift)],
                        key,
                        value,
                        shift.saturating_sub(BUCKET_BITS),
                    );
                }
                RadixNode::Branch(children) => {
                    insert_node(
                        &mut children[radix_slot(key, shift)],
                        key,
                        value,
                        shift.saturating_sub(BUCKET_BITS),
                    );
                }
            }
        }
        insert_node(&mut self.root, key, value, self.shift);
    }

    fn modify_or_insert(
        &mut self,
        key: usize,
        default: impl FnOnce() -> V,
        update: impl FnOnce(&mut V),
    ) {
        self.ensure_fits(key);
        let mut default = Some(default);
        let mut update = Some(update);
        fn walk<V: Clone, D: FnOnce() -> V, U: FnOnce(&mut V)>(
            node: &mut Rc<RadixNode<V>>,
            key: usize,
            shift: u32,
            default: &mut Option<D>,
            update: &mut Option<U>,
        ) {
            match Rc::make_mut(node) {
                RadixNode::Empty => {
                    let mut val = (default.take().unwrap())();
                    (update.take().unwrap())(&mut val);
                    *Rc::make_mut(node) = RadixNode::Leaf(key, val);
                }
                RadixNode::Leaf(existing_k, existing_v) if *existing_k == key => {
                    (update.take().unwrap())(existing_v);
                }
                leaf @ RadixNode::Leaf(_, _) => {
                    let RadixNode::Leaf(old_k, old_v) = std::mem::take(leaf) else {
                        unreachable!()
                    };
                    let mut children = RadixNode::empty_branch();
                    children[radix_slot(old_k, shift)] = Rc::new(RadixNode::Leaf(old_k, old_v));
                    *leaf = RadixNode::Branch(children);
                    let RadixNode::Branch(children) = leaf else {
                        unreachable!()
                    };
                    walk(
                        &mut children[radix_slot(key, shift)],
                        key,
                        shift.saturating_sub(BUCKET_BITS),
                        default,
                        update,
                    );
                }
                RadixNode::Branch(children) => {
                    walk(
                        &mut children[radix_slot(key, shift)],
                        key,
                        shift.saturating_sub(BUCKET_BITS),
                        default,
                        update,
                    );
                }
            }
        }
        walk(&mut self.root, key, self.shift, &mut default, &mut update);
    }

    fn remove(&mut self, key: usize) -> Option<V> {
        if !radix_fits(key, self.shift) {
            return None;
        }
        RadixNode::remove(&mut self.root, key, self.shift)
    }

    fn merge(
        &mut self,
        mut other: Self,
        merge_val: impl Fn(&mut V, V),
        one_sided: impl Fn(&mut V),
    ) {
        if self.ptr_eq(&other) {
            return;
        }
        if matches!(*self.root, RadixNode::Empty) {
            *self = other;
            RadixNode::apply_one_sided(&mut self.root, &one_sided);
            return;
        }
        if matches!(*other.root, RadixNode::Empty) {
            RadixNode::apply_one_sided(&mut self.root, &one_sided);
            return;
        }
        while self.shift < other.shift {
            self.grow_once();
        }
        while other.shift < self.shift {
            other.grow_once();
        }
        RadixNode::merge(
            &mut self.root,
            other.root,
            self.shift,
            &merge_val,
            &one_sided,
        );
    }

    fn same_through(
        &self,
        other: &Self,
        max_key: usize,
        same_val: impl Fn(usize, Option<&V>, &V) -> bool,
    ) -> bool {
        if self.ptr_eq(other) {
            return true;
        }
        // Align a cursor in `self` with `other` when shifts match so unchanged
        // subtrees short-circuit in O(1).
        fn walk<V: Clone>(
            old_map: &RadixMap<V>,
            old_node: Option<&Rc<RadixNode<V>>>,
            new_node: &Rc<RadixNode<V>>,
            base: usize,
            shift: u32,
            max_key: usize,
            same_val: &impl Fn(usize, Option<&V>, &V) -> bool,
        ) -> bool {
            if base > max_key {
                return true;
            }
            let old_node =
                old_node.or_else(|| (base == 0 && shift == old_map.shift).then_some(&old_map.root));
            if old_node.is_some_and(|old| Rc::ptr_eq(old, new_node)) {
                return true;
            }
            match &**new_node {
                RadixNode::Empty => true,
                RadixNode::Leaf(k, v) => *k > max_key || same_val(*k, old_map.get(*k), v),
                RadixNode::Branch(new_children) => {
                    let old_children = old_node.and_then(|old| match &**old {
                        RadixNode::Branch(c) => Some(c),
                        _ => None,
                    });
                    for (i, child) in new_children.iter().enumerate() {
                        let child_base = base + (i << shift);
                        if child_base > max_key {
                            break;
                        }
                        if !walk(
                            old_map,
                            old_children.map(|c| &c[i]),
                            child,
                            child_base,
                            shift.saturating_sub(BUCKET_BITS),
                            max_key,
                            same_val,
                        ) {
                            return false;
                        }
                    }
                    true
                }
            }
        }
        walk(self, None, &other.root, 0, other.shift, max_key, &same_val)
    }
}

#[derive(Debug, Clone, Default)]
struct Heap<K, const WIDTH: usize = OBJECTS_PER_PAGE> {
    pages: RadixMap<Rc<Page<K>>>,
}

impl<K: Ord + Clone + Hash, const WIDTH: usize> Heap<K, WIDTH> {
    fn ptr_eq(&self, other: &Self) -> bool {
        self.pages.ptr_eq(&other.pages)
    }

    fn get(&self, key: (usize, K)) -> Option<&Abstract> {
        let (id, key) = key;
        self.pages.get(id / WIDTH)?.get(&(id % WIDTH, key))
    }

    fn insert(&mut self, key: (usize, K), value: Abstract) {
        let (id, key) = key;
        let sub_key = (id % WIDTH, key);
        self.pages
            .modify_or_insert(id / WIDTH, Rc::default, |page| {
                let hash = if matches!(**page, Page::Branch(_)) {
                    key_hash(&sub_key)
                } else {
                    0
                };
                Rc::make_mut(page).insert(sub_key, value, hash, 0);
            });
    }

    fn insert_page(&mut self, page_id: usize, page: Rc<Page<K>>) {
        self.pages.insert(page_id, page);
    }

    fn remove(&mut self, key: (usize, K)) -> Option<Abstract> {
        let (id, key) = key;
        let sub_key = (id % WIDTH, key);
        let page_id = id / WIDTH;
        self.pages.get(page_id)?.get(&sub_key)?;
        let mut removed = None;
        self.pages.modify_or_insert(page_id, Rc::default, |page| {
            let hash = key_hash(&sub_key);
            removed = Rc::make_mut(page).remove(&sub_key, hash);
        });
        removed
    }

    fn same_through(&self, other: &Self, max_id: usize) -> bool {
        let max_page = max_id / WIDTH;
        self.pages
            .same_through(&other.pages, max_page, |page_id, previous, page| {
                let limit = max_id - page_id * WIDTH;
                Page::changed_leaves(page, previous, &mut |entries| {
                    entries
                        .iter()
                        .take_while(|((object, _), _)| *object <= limit)
                        .all(|(key, value)| previous.and_then(|p| p.get(key)) == Some(value))
                })
            })
    }

    fn merge(&mut self, other: Self) {
        self.pages.merge(
            other.pages,
            |left, right| Page::merge(left, right, 0),
            |left| Page::join_nil(left),
        );
    }
}
impl Heap<FieldKey, 1> {
    fn object_fields(&self, id: usize) -> impl Iterator<Item = (&(usize, FieldKey), &Abstract)> {
        let mut fields = Vec::new();
        if let Some(page) = self.pages.get(id) {
            Page::changed_leaves(page, None, &mut |entries| {
                fields.extend(entries);
                true
            });
            if matches!(**page, Page::Branch(_)) {
                // Abstract::join keeps the first evidence chain when states tie.
                fields.sort_unstable_by_key(|&(key, _)| key);
            }
        }
        fields.into_iter()
    }
}

#[derive(Debug, Clone, Default)]
struct State {
    scopes: Scopes,
    locals: Heap<()>,
    fields: Heap<FieldKey, 1>,
    opaque_objects: RadixMap<Abstract>,
    varargs: Vec<Abstract>,
    combat_possible: bool,
    active_guard_facts: bool,
    local_versions: Rc<BTreeMap<usize, u64>>,
    global_versions: Rc<BTreeMap<String, u64>>,
    field_write_epoch: u64,
}

fn merge_values_map<K: Ord>(left: &mut BTreeMap<K, Abstract>, right: BTreeMap<K, Abstract>) {
    for (key, value) in left.iter_mut() {
        if !right.contains_key(key) {
            *value = std::mem::take(value).join(Abstract::nil());
        }
    }
    for (key, value) in right {
        if let Some(existing) = left.get_mut(&key) {
            *existing = std::mem::take(existing).join(value);
        } else {
            left.insert(key, value.join(Abstract::nil()));
        }
    }
}

impl State {
    fn lookup(&self, path: &str) -> Option<Abstract> {
        self.lookup_in(&self.scopes, path)
    }

    fn lookup_in(&self, scopes: &Scopes, path: &str) -> Option<Abstract> {
        let mut parts = path.split('.');
        let root = parts.next()?;
        let mut value = scopes
            .binding(root)
            .and_then(|id| self.locals.get((id, ())))
            .cloned()
            .or_else(|| self.global(root))?;
        for key in parts {
            value = self.field(&value, &key.into())?;
        }
        Some(value)
    }

    fn global(&self, name: &str) -> Option<Abstract> {
        self.object_field(GLOBAL_TABLE, &name.into())
    }

    fn set_global(&mut self, name: String, value: Abstract) {
        if self.active_guard_facts {
            let ver = Rc::make_mut(&mut self.global_versions)
                .entry(name.clone())
                .or_insert(0);
            *ver = ver.saturating_add(1);
        }
        self.fields
            .insert((GLOBAL_TABLE, FieldKey::Name(name)), value);
    }

    fn root_version(&self, root: &str, binding_id: Option<usize>) -> u64 {
        match binding_id {
            Some(id) => self.local_versions.get(&id).copied().unwrap_or(0),
            None => self.global_versions.get(root).copied().unwrap_or(0),
        }
    }

    fn read(&self, name: &str) -> Option<Abstract> {
        self.binding(name)
            .and_then(|id| self.locals.get((id, ())))
            .cloned()
            .or_else(|| self.global(name))
    }

    fn object_field(&self, id: usize, key: &FieldKey) -> Option<Abstract> {
        let read = |key| self.fields.get((id, key)).cloned();
        let values = match key {
            FieldKey::Any => self
                .fields
                .object_fields(id)
                .map(|(_, v)| v.clone())
                .reduce(Abstract::join),
            _ => read(key.clone())
                .into_iter()
                .chain(read(FieldKey::Any))
                .chain(
                    matches!(key, FieldKey::Integer(_))
                        .then(|| read(FieldKey::ArrayElement))
                        .flatten(),
                )
                .reduce(Abstract::join),
        };
        values
            .into_iter()
            .chain(self.opaque_objects.get(id).cloned())
            .reduce(Abstract::join)
    }

    fn field(&self, owner: &Abstract, key: &FieldKey) -> Option<Abstract> {
        let mut found = false;
        let joined = owner
            .objects
            .iter()
            .map(|id| {
                let value = self.object_field(*id, key);
                found |= value.is_some();
                value.unwrap_or_else(Abstract::nil)
            })
            .reduce(Abstract::join);
        joined.filter(|_| found)
    }

    fn write_field(&mut self, id: usize, key: FieldKey, value: Abstract, weak: bool) {
        if self.active_guard_facts {
            if id != GLOBAL_TABLE {
                self.field_write_epoch = self.field_write_epoch.saturating_add(1);
            } else if let FieldKey::Name(ref name) = key {
                let ver = Rc::make_mut(&mut self.global_versions)
                    .entry(name.clone())
                    .or_insert(0);
                *ver = ver.saturating_add(1);
            }
        }
        let value = if weak || matches!(key, FieldKey::Any | FieldKey::ArrayElement) {
            self.fields
                .get((id, key.clone()))
                .cloned()
                .unwrap_or_else(Abstract::nil)
                .join(value)
        } else {
            value
        };
        self.fields.insert((id, key), value);
    }

    fn insert_at(&mut self, id: usize, position: i64, value: &Abstract, weak: bool) {
        let indices: Vec<_> = self
            .fields
            .object_fields(id)
            .filter_map(|((_, key), _)| match key {
                FieldKey::Integer(i) if *i >= position => Some(*i),
                _ => None,
            })
            .collect();
        for i in indices.into_iter().rev() {
            let key = (id, FieldKey::Integer(i));
            let previous = if weak {
                self.fields.get(key.clone()).cloned()
            } else {
                self.fields.remove(key)
            };
            if let Some(previous) = previous {
                let next = i
                    .checked_add(1)
                    .map_or(FieldKey::ArrayElement, FieldKey::Integer);
                self.write_field(id, next, previous, weak);
            }
        }
        self.write_field(id, FieldKey::Integer(position), value.clone(), weak);
    }

    fn permute_array(&mut self, id: usize) -> Option<Abstract> {
        let element = self
            .fields
            .object_fields(id)
            .filter(|((_, key), _)| !matches!(key, FieldKey::Name(_)))
            .map(|(_, value)| value)
            .chain(self.opaque_objects.get(id))
            .cloned()
            .reduce(Abstract::join)?;
        // Each integer lookup joins its slot with ArrayElement, including new indices.
        self.fields
            .insert((id, FieldKey::ArrayElement), element.clone());
        Some(element)
    }

    fn binding(&self, name: &str) -> Option<usize> {
        self.scopes.binding(name)
    }

    fn local(&mut self, id: usize, name: String, value: Abstract) {
        if let Some(scope) = &mut self.scopes.0 {
            Rc::make_mut(scope).names.insert(name, id);
            self.locals.insert((id, ()), value);
            if self.active_guard_facts {
                let ver = Rc::make_mut(&mut self.local_versions)
                    .entry(id)
                    .or_insert(0);
                *ver = ver.saturating_add(1);
            }
        }
    }

    fn assign(&mut self, name: String, value: Abstract) {
        if let Some(id) = self.binding(&name) {
            self.locals.insert((id, ()), value);
            if self.active_guard_facts {
                let ver = Rc::make_mut(&mut self.local_versions)
                    .entry(id)
                    .or_insert(0);
                *ver = ver.saturating_add(1);
            }
        } else {
            self.set_global(name, value);
        }
    }

    fn same_ptr(&self, other: &Self) -> bool {
        self.combat_possible == other.combat_possible
            && self.locals.ptr_eq(&other.locals)
            && self.fields.ptr_eq(&other.fields)
            && self.opaque_objects.ptr_eq(&other.opaque_objects)
    }

    fn join(mut self, other: Self) -> Self {
        self.locals.merge(other.locals);
        self.fields.merge(other.fields);
        self.opaque_objects.merge(
            other.opaque_objects,
            |left, right| *left = std::mem::take(left).join(right),
            |left| {
                if left.join_nil_changes() {
                    *left = std::mem::take(left).join(Abstract::nil());
                }
            },
        );
        self.combat_possible |= other.combat_possible;
        self.active_guard_facts |= other.active_guard_facts;
        if self.active_guard_facts {
            fn merge_versions<K: Ord + Clone>(
                left: &mut Rc<BTreeMap<K, u64>>,
                right: &Rc<BTreeMap<K, u64>>,
            ) {
                if Rc::ptr_eq(left, right) || (left.is_empty() && right.is_empty()) {
                    return;
                }
                let left_map = Rc::make_mut(left);
                for (k, lv) in left_map.iter_mut() {
                    let rv = right.get(k).copied().unwrap_or(0);
                    if *lv != rv {
                        *lv = (*lv).max(rv).saturating_add(1);
                    }
                }
                for (k, &rv) in right.iter() {
                    left_map
                        .entry(k.clone())
                        .or_insert_with(|| rv.saturating_add(1));
                }
            }
            merge_versions(&mut self.local_versions, &other.local_versions);
            merge_versions(&mut self.global_versions, &other.global_versions);
            if self.field_write_epoch != other.field_write_epoch {
                self.field_write_epoch = self
                    .field_write_epoch
                    .max(other.field_write_epoch)
                    .saturating_add(1);
            }
        }
        self
    }

    /// Clear secrecy proven absent by an accessibility predicate on a table.
    fn declassify(&mut self, id: usize) {
        if self
            .opaque_objects
            .get(id)
            .is_some_and(|v| v.state == ValueState::Secret)
        {
            self.opaque_objects.remove(id);
        }
    }
}

#[derive(Clone)]
struct Function {
    unit: usize,
    body: Option<LuaBlock>,
    location: Location,
    params: Vec<String>,
    variadic: bool,
    captured: Scopes,
}

#[derive(Default)]
struct Control {
    continues: bool,
    exit: Option<(State, Vec<Abstract>)>,
    breaks: Option<State>,
}

impl Control {
    fn next() -> Self {
        Self {
            continues: true,
            ..Self::default()
        }
    }

    fn merge_exits(&mut self, other: Self) {
        self.breaks = join_paths(self.breaks.take(), other.breaks);
        if let Some((state, values)) = other.exit {
            self.exit = Some(match self.exit.take() {
                Some((old, returned)) => (old.join(state), merge_values(returned, values)),
                None => (state, values),
            });
        }
    }

    fn pop_scope(&mut self, state: &mut State) {
        state.scopes.pop();
        if let Some(broken) = &mut self.breaks {
            broken.scopes.pop();
        }
        if let Some((exited, _)) = &mut self.exit {
            exited.scopes.pop();
        }
    }

    fn finish(self, state: &mut State) -> Vec<Abstract> {
        let Some((exited, values)) = self.exit else {
            return Vec::new();
        };
        if self.continues {
            *state = std::mem::take(state).join(exited);
            merge_values(values, Vec::new())
        } else {
            *state = exited;
            values
        }
    }
}

fn merge_values(mut left: Vec<Abstract>, mut right: Vec<Abstract>) -> Vec<Abstract> {
    let open_tail = |values: &[Abstract]| values.last().is_some_and(|v| v.open_tail);
    let length = (left.len() - usize::from(open_tail(&left)))
        .max(right.len() - usize::from(open_tail(&right)));
    let tail = (open_tail(&left) || open_tail(&right)).then(|| {
        let fill = |values: &[Abstract]| {
            values
                .last()
                .filter(|v| v.open_tail)
                .cloned()
                .unwrap_or_else(Abstract::nil)
        };
        fill(&left).join(fill(&right)).repeated()
    });
    adjust_values(&mut left, length);
    adjust_values(&mut right, length);
    let mut values: Vec<_> = left
        .into_iter()
        .zip(right)
        .map(|(a, b)| a.join(b))
        .collect();
    if let Some(tail) = tail {
        values.push(tail);
    }
    values
}

fn adjust_values(values: &mut Vec<Abstract>, length: usize) {
    let fill = values
        .last()
        .filter(|v| v.open_tail)
        .cloned()
        .map(Abstract::scalar)
        .unwrap_or_else(Abstract::nil);
    if let Some(last) = values.last_mut() {
        last.open_tail = false;
    }
    values.resize(length, fill);
}

fn join_paths(left: Option<State>, right: Option<State>) -> Option<State> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.join(right)),
        (left, right) => left.or(right),
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ObjectInfo {
    widget: Option<&'static str>,
    protected: bool,
}

/// Analyze modeled function calls and event callbacks, reporting confirmed findings.
pub fn analyze_flow(units: &[LuaUnit], api: &[ApiRecord]) -> FlowReport {
    analyze_flow_with(units, api, &FlowOptions::default())
}

type BlockItems<T> = RefCell<BTreeMap<(usize, usize), Rc<[T]>>>;

/// Rowan red nodes belong to their creating thread. Each run supplies fresh bindings.
struct Program {
    doc: Document,
    body: Option<LuaBlock>,
    error: Option<(usize, String)>,
    registrations: BlockItems<Registration>,
    tables: RefCell<BTreeMap<usize, Option<LiteralTable>>>,
    blocks: BlockItems<Instruction>,
    calls: RefCell<BTreeMap<(usize, usize), Rc<CallSite>>>,
}

#[derive(Clone)]
struct LiteralTable {
    fields: Rc<Page<FieldKey>>,
    steps: usize,
}

impl LiteralTable {
    fn compile(table: &emmylua_parser::LuaTableExpr) -> Option<Self> {
        let mut fields = Heap::<FieldKey, 1>::default();
        let (mut sequence, mut steps) = (0, 0);
        for field in table.get_fields() {
            if steps >= MAX_STEPS {
                return None;
            }
            let value = match field.get_value_expr()? {
                LuaExpr::LiteralExpr(literal) => literal_value(&literal)?,
                _ => return None,
            };
            let key = if field.is_value_field() {
                sequence += 1;
                FieldKey::Integer(sequence)
            } else {
                match field.get_field_key()? {
                    LuaIndexKey::Name(t) => FieldKey::Name(t.get_text().into()),
                    LuaIndexKey::String(t) => FieldKey::Name(t.get_value()),
                    LuaIndexKey::Integer(t) => match t.get_number_value() {
                        emmylua_parser::NumberResult::Int(n) => FieldKey::Integer(n),
                        _ => return None,
                    },
                    _ => return None,
                }
            };
            fields.insert((0, key), value);
            steps += 1;
        }
        Some(Self {
            fields: fields.pages.get(0)?.clone(),
            steps,
        })
    }
}

fn literal_value(lit: &emmylua_parser::LuaLiteralExpr) -> Option<Abstract> {
    Some(match lit.get_literal()? {
        LuaLiteralToken::Nil(_) => Abstract::nil(),
        LuaLiteralToken::Bool(t) => Abstract {
            truthy: Some(t.get_text() == "true"),
            ..Default::default()
        },
        LuaLiteralToken::Number(t) => Abstract {
            truthy: Some(true),
            integer: match t.get_number_value() {
                emmylua_parser::NumberResult::Int(n) => Some(n),
                _ => None,
            },
            ..Default::default()
        },
        LuaLiteralToken::String(t) => Abstract {
            truthy: Some(true),
            literal: Some(t.get_value()),
            ..Default::default()
        },
        _ => return None,
    })
}

struct CallSite {
    prefix: Option<LuaExpr>,
    path: Option<String>,
    receiver: Option<LuaExpr>,
    method: Option<String>,
    explicit_owner: Option<String>,
    args: Vec<LuaExpr>,
}

impl CallSite {
    fn new(call: &LuaCallExpr) -> Self {
        let prefix = call.get_prefix_expr();
        let path = prefix.as_ref().and_then(syntax::path);
        let member = match &prefix {
            Some(LuaExpr::IndexExpr(index)) if call.is_colon_call() => Some(index),
            _ => None,
        };
        let receiver = member.and_then(|index| index.get_prefix_expr());
        let method = member
            .and_then(|index| index.get_index_key())
            .and_then(syntax::key_name);
        let args = syntax::args(call);
        let explicit_owner = if member.is_none() {
            args.first().and_then(syntax::path)
        } else {
            None
        };
        Self {
            prefix,
            path,
            receiver,
            method,
            explicit_owner,
            args,
        }
    }
}

struct Instruction {
    stat: LuaStat,
    fast: Option<SimpleStatement>,
    repeat: usize,
}

/// Predecoded side-effect-free operands. Re-enter the ordinary evaluator for
/// shadowed methods, tainted arithmetic, or a budget boundary inside a statement.
enum SimpleStatement {
    Arithmetic {
        dest: String,
        source: String,
    },
    Method {
        receiver: String,
        name: String,
        args: Vec<Abstract>,
        offset: usize,
    },
}

impl SimpleStatement {
    fn compile(stat: &LuaStat) -> Option<Self> {
        match stat {
            LuaStat::AssignStat(assign) => {
                let (vars, exprs) = assign.get_var_and_expr_list();
                let ([var], [LuaExpr::BinaryExpr(binary)]) = (&vars[..], &exprs[..]) else {
                    return None;
                };
                let LuaExpr::NameExpr(dest) = var.to_expr() else {
                    return None;
                };
                if !matches!(
                    binary.get_op_token()?.get_text(),
                    "+" | "-" | "*" | "/" | "%" | "^"
                ) {
                    return None;
                }
                let (LuaExpr::NameExpr(source), LuaExpr::LiteralExpr(value)) =
                    binary.get_exprs()?
                else {
                    return None;
                };
                literal_value(&value)?;
                Some(Self::Arithmetic {
                    dest: dest.get_name_text()?,
                    source: source.get_name_text()?,
                })
            }
            LuaStat::CallExprStat(stat) => {
                let call = stat.get_call_expr()?;
                if !call.is_colon_call() {
                    return None;
                }
                let LuaExpr::IndexExpr(index) = call.get_prefix_expr()? else {
                    return None;
                };
                let LuaExpr::NameExpr(owner) = index.get_prefix_expr()? else {
                    return None;
                };
                let LuaIndexKey::Name(name) = index.get_index_key()? else {
                    return None;
                };
                let args = call
                    .get_args_list()?
                    .get_args()
                    .map(|arg| match arg {
                        LuaExpr::LiteralExpr(lit) => literal_value(&lit),
                        _ => None,
                    })
                    .collect::<Option<_>>()?;
                Some(Self::Method {
                    receiver: owner.get_name_text()?,
                    name: name.get_text().into(),
                    args,
                    offset: syntax::start(&call),
                })
            }
            _ => None,
        }
    }

    fn run(&self, vm: &mut Interpreter<'_>, state: &mut State) -> bool {
        match self {
            Self::Arithmetic { dest, source } => {
                if vm.remaining_steps() < 3 {
                    return false;
                }
                let Some(cell) = state.binding(source) else {
                    return false;
                };
                if !state
                    .locals
                    .get((cell, ()))
                    .is_some_and(|v| v.state == ValueState::Clean)
                {
                    return false;
                }
                vm.consume_steps(3);
                state.assign(dest.clone(), Abstract::default());
            }
            Self::Method {
                receiver,
                name,
                args,
                offset,
            } => {
                let cost = args.len() + 2;
                if cost > vm.remaining_steps() {
                    return false;
                }
                let Some(owner) = state.read(receiver) else {
                    return false;
                };
                if state.field(&owner, &name.as_str().into()).is_some() {
                    return false;
                }
                vm.consume_steps(cost);
                let unit = &vm.units[vm.unit];
                let loc = source_location(
                    &unit.path,
                    &vm.programs[vm.unit].doc,
                    &unit.inline_lines,
                    *offset,
                );
                vm.method_call(receiver, name, &owner, args, state, &loc);
            }
        }
        true
    }
}

type Registration = (String, Option<String>);

impl Program {
    fn parse(bytes: &[u8]) -> Rc<Self> {
        let doc = Document::new(bytes.to_vec());
        let (body, error) = match syntax::parse(doc.text()) {
            Ok(tree) => (
                tree.get_chunk_node().get_block(),
                tree.get_errors().first().map(|e| {
                    (
                        u32::from(e.range.start()) as usize,
                        format!("Lua syntax error: {}", e.message),
                    )
                }),
            ),
            Err(offset) => (None, Some((offset, syntax::COMPLEXITY_LIMIT.into()))),
        };
        Rc::new(Self {
            doc,
            body,
            error,
            registrations: RefCell::default(),
            tables: RefCell::default(),
            blocks: RefCell::default(),
            calls: RefCell::default(),
        })
    }

    fn load(bytes: &[u8]) -> Rc<Self> {
        const MAX_SOURCE_BYTES: usize = 1024 * 1024;
        type Entry = (blake3::Hash, Rc<Program>);
        thread_local! { static RECENT: RefCell<VecDeque<Entry>> = const { RefCell::new(VecDeque::new()) }; }
        if bytes.len() > MAX_SOURCE_BYTES {
            return Self::parse(bytes);
        }
        let key = blake3::hash(bytes);
        RECENT.with_borrow_mut(|entries| {
            if let Some((_, program)) = entries.iter().find(|(digest, _)| *digest == key) {
                return Rc::clone(program);
            }
            let program = Self::parse(bytes);
            let mut size = bytes.len();
            let keep = entries
                .iter()
                .take(63)
                .take_while(|(_, p)| {
                    size += p.doc.raw().len();
                    size <= MAX_SOURCE_BYTES
                })
                .count();
            entries.truncate(keep);
            entries.push_front((key, Rc::clone(&program)));
            program
        })
    }

    fn registrations(&self, body: &LuaBlock) -> Rc<[Registration]> {
        let span = (syntax::start(body), syntax::end(body));
        self.registrations
            .borrow_mut()
            .entry(span)
            .or_insert_with(|| {
                let mut declarations = BTreeMap::new();
                body.descendants::<LuaCallExpr>()
                    .filter_map(|call| {
                        if !call.is_colon_call() {
                            return None;
                        }
                        let LuaExpr::IndexExpr(index) = call.get_prefix_expr()? else {
                            return None;
                        };
                        let method = index.get_index_key().and_then(syntax::key_name)?;
                        if !matches!(method.as_str(), "RegisterEvent" | "RegisterUnitEvent") {
                            return None;
                        }
                        let path = syntax::path(&index.get_prefix_expr()?)?;
                        let resolved = resolve_captured_path(&call, body, path, &mut declarations)?;
                        let event = call
                            .get_args_list()
                            .and_then(|list| list.get_args().next())
                            .and_then(|e| syntax::literal_string(&e));
                        Some((resolved, event))
                    })
                    .collect()
            })
            .clone()
    }
}

/// Analyze modeled function calls and event callbacks without executing Lua.
pub fn analyze_flow_with(
    units: &[LuaUnit],
    api: &[ApiRecord],
    options: &FlowOptions,
) -> FlowReport {
    let programs: Vec<_> = units
        .iter()
        .map(|unit| Program::load(&unit.bytes))
        .collect();
    let mut analysis = Interpreter {
        units,
        programs: &programs,
        count_only: (!options.include_unknown).then(BTreeSet::new),
        ..Interpreter::default()
    };
    let documented: BTreeSet<_> = api.iter().map(|r| r.name.as_str()).collect();
    let extra = builtins::shared_builtin_records(api);
    for record in api.iter().chain(
        extra
            .iter()
            .filter(|r| !documented.contains(r.name.as_str())),
    ) {
        let name = record.name.as_str();
        let rules = match record.kind {
            ApiKind::Function => &mut analysis.calls,
            ApiKind::Event => &mut analysis.events,
            ApiKind::Structure => {
                analysis.structs.entry(name).or_insert(record);
                continue;
            }
            ApiKind::ScriptObject => {
                analysis.object_types.insert(name);
                continue;
            }
            _ => continue,
        };
        rules
            .entry(name)
            .and_modify(|rule| *rule = None)
            .or_insert(Some(record));
    }
    let mut state = State::default();
    state.set_global("_G".into(), Abstract::object(GLOBAL_TABLE));
    let mut namespaces = BTreeMap::new();
    let mut xml_objects = analysis.frame_environment(&options.frames, &mut state);
    for (index, unit) in units.iter().enumerate() {
        if analysis.total_steps >= analysis.total_step_limit {
            analysis.limited = true;
            break;
        }
        analysis.steps = 0;
        analysis.step_limit = MAX_STEPS;
        analysis.unit = index;
        state.scopes = Scopes::default();
        state.scopes.push();
        state.combat_possible = false;
        state.varargs.clear();
        if let Some(name) = &unit.namespace {
            let id = *namespaces.entry(name).or_insert_with(|| analysis.object());
            state
                .varargs
                .extend([Abstract::default(), Abstract::object(id)]);
        }
        let Some(block) = analysis.parse_block(index) else {
            continue;
        };
        if let Some(owner) = &unit.owner {
            let receiver = if owner.is_empty() {
                analysis.object()
            } else {
                *xml_objects.entry(owner.clone()).or_insert_with(|| {
                    let id = state
                        .lookup(owner)
                        .and_then(|v| v.sole_object())
                        .unwrap_or_else(|| analysis.object());
                    if !owner.contains('.') && state.global(owner).is_none() {
                        state.set_global(owner.clone(), Abstract::object(id));
                    }
                    id
                })
            };
            let tag = unit
                .handler
                .as_deref()
                .and_then(|handler| handler.rsplit('.').next())
                .unwrap_or_default();
            if !tag.is_empty() && !tag.eq_ignore_ascii_case("OnLoad") {
                let event = tag.eq_ignore_ascii_case("OnEvent");
                let id = analysis.functions.len();
                let mut params = vec!["self".into()];
                if event {
                    params.push("event".into());
                }
                analysis.functions.push(Rc::new(Function {
                    unit: index,
                    body: Some(block),
                    params,
                    variadic: true,
                    captured: Scopes::default(),
                    location: source_location(
                        &unit.path,
                        &programs[index].doc,
                        &unit.inline_lines,
                        0,
                    ),
                }));
                analysis.handlers.push(Handler {
                    receiver: Some(receiver),
                    id,
                    event,
                });
                continue;
            }
            state.local(
                analysis.object(),
                "self".into(),
                analysis.object_value(receiver),
            );
        }
        analysis.block(&block, &mut state).finish(&mut state);
    }
    analysis.collect_deferred_registrations(&state);
    analysis.dispatch(&mut state);
    FlowReport {
        findings: analysis.findings.into_values().collect(),
        limited: analysis.limited,
        unknown_count: analysis.count_only.map_or(0, |keys| keys.len()),
    }
}

struct Handler {
    receiver: Option<usize>,
    id: usize,
    event: bool,
}

type FindingKey = (FindingKind, Location, String, ValueState);

struct Interpreter<'a> {
    units: &'a [LuaUnit],
    programs: &'a [Rc<Program>],
    calls: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    events: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    structs: BTreeMap<&'a str, &'a ApiRecord>,
    object_types: BTreeSet<&'a str>,
    protected_templates: BTreeSet<String>,
    methods: BTreeMap<&'static str, BTreeMap<String, Option<&'a ApiRecord>>>,
    objects: BTreeMap<usize, ObjectInfo>,
    aspects: BTreeMap<usize, BTreeSet<String>>,
    functions: Vec<Rc<Function>>,
    registrations: BTreeMap<usize, BTreeSet<String>>,
    dynamic_registrations: BTreeSet<usize>,
    handlers: Vec<Handler>,
    unresolved_frames: BTreeMap<(usize, String), usize>,
    findings: BTreeMap<FindingKey, FlowFinding>,
    count_only: Option<BTreeSet<FindingKey>>,
    call_stack: Vec<usize>,
    in_dispatch: bool,
    dispatch_sites: BTreeMap<(usize, usize, usize, usize), usize>,
    dispatch_site_ordinals: BTreeMap<(usize, usize, usize), usize>,
    dispatch_closures: BTreeMap<(usize, usize, usize), usize>,
    dispatch_closure_ordinals: BTreeMap<(usize, usize), usize>,
    unit: usize,
    steps: usize,
    step_limit: usize,
    total_steps: usize,
    total_step_limit: usize,
    depth: usize,
    next_object: usize,
    limited: bool,
}

impl Default for Interpreter<'_> {
    fn default() -> Self {
        Self {
            units: &[],
            programs: &[],
            calls: BTreeMap::new(),
            events: BTreeMap::new(),
            structs: BTreeMap::new(),
            object_types: BTreeSet::new(),
            protected_templates: BTreeSet::new(),
            methods: BTreeMap::new(),
            objects: BTreeMap::new(),
            aspects: BTreeMap::new(),
            functions: Vec::new(),
            registrations: BTreeMap::new(),
            dynamic_registrations: BTreeSet::new(),
            handlers: Vec::new(),
            unresolved_frames: BTreeMap::new(),
            findings: BTreeMap::new(),
            count_only: None,
            call_stack: Vec::new(),
            in_dispatch: false,
            dispatch_sites: BTreeMap::new(),
            dispatch_site_ordinals: BTreeMap::new(),
            dispatch_closures: BTreeMap::new(),
            dispatch_closure_ordinals: BTreeMap::new(),
            unit: 0,
            steps: 0,
            step_limit: MAX_STEPS,
            total_steps: 0,
            total_step_limit: MAX_TOTAL_UNIT_STEPS,
            depth: 0,
            next_object: SUMMARY_OBJECT,
            limited: false,
        }
    }
}

enum Test {
    Truth(LuaExpr, bool),
    Logical(LuaExpr, LuaExpr, bool),
    Compare(LuaExpr, LuaExpr, bool),
    Other,
}

impl Test {
    fn parse(expr: &LuaExpr) -> Self {
        match expr {
            LuaExpr::ParenExpr(p) => p.get_expr().map_or(Self::Other, |e| Self::Truth(e, true)),
            LuaExpr::UnaryExpr(u) if u.get_op_token().is_some_and(|t| t.get_text() == "not") => {
                u.get_expr().map_or(Self::Other, |e| Self::Truth(e, false))
            }
            LuaExpr::BinaryExpr(b) => {
                let Some((a, c)) = b.get_exprs() else {
                    return Self::Other;
                };
                let Some(op) = b.get_op_token() else {
                    return Self::Other;
                };
                match op.get_text() {
                    "and" | "or" => Self::Logical(a, c, op.get_text() == "and"),
                    "==" | "~=" => Self::Compare(a, c, op.get_text() == "=="),
                    _ => Self::Other,
                }
            }
            _ => Self::Other,
        }
    }
}

impl Interpreter<'_> {
    fn frame_environment(
        &mut self,
        frames: &[Frame],
        state: &mut State,
    ) -> BTreeMap<String, usize> {
        let by_name: BTreeMap<&str, &Frame> = frames
            .iter()
            .filter_map(|frame| frame.name.as_deref().map(|name| (name, frame)))
            .collect();
        fn protected<'a>(
            frame: &'a Frame,
            by_name: &BTreeMap<&str, &'a Frame>,
            seen: &mut BTreeSet<&'a str>,
        ) -> bool {
            frame.protected
                || frame.inherits.iter().any(|base| {
                    widgets::is_protected_template(base)
                        || (seen.insert(base.as_str())
                            && by_name
                                .get(base.as_str())
                                .is_some_and(|parent| protected(parent, by_name, seen)))
                })
        }
        let mut environment = BTreeMap::new();
        for frame in frames {
            let parent_key = frame.parent.as_ref().zip(frame.parent_key.as_ref());
            let owner = frame
                .name
                .clone()
                .or_else(|| parent_key.map(|(p, k)| format!("{p}.{k}")));
            let Some(owner) = owner else { continue };
            let id = *environment
                .entry(owner.clone())
                .or_insert_with(|| self.object());
            let protected = protected(frame, &by_name, &mut BTreeSet::new());
            if frame.virtual_template {
                if protected && !frame.template_child && frame.name.is_some() {
                    self.protected_templates.insert(owner);
                }
                continue;
            }
            let info = ObjectInfo {
                widget: widgets::canonical_widget(&frame.tag),
                protected,
            };
            self.objects.entry(id).or_insert(info);
            let value = self.object_value(id);
            if frame.name.is_some() {
                state.set_global(owner, value.clone());
            }
            if let Some((parent, key)) = parent_key {
                let parent = *environment
                    .entry(parent.clone())
                    .or_insert_with(|| self.object());
                state.fields.insert((parent, key.as_str().into()), value);
            }
        }
        environment
    }

    fn collect_deferred_registrations(&mut self, state: &State) {
        for function in &self.functions {
            let Some(body) = &function.body else { continue };
            let registrations = self.programs[function.unit].registrations(body);
            for (resolved, event) in registrations.iter() {
                let root = resolved.split('.').next().unwrap_or(resolved);
                if function.params.iter().any(|p| p == root) {
                    continue;
                }
                let Some(receiver) = state
                    .lookup_in(&function.captured, resolved)
                    .and_then(|v| v.sole_object())
                else {
                    continue;
                };
                if let Some(event) = event {
                    self.registrations
                        .entry(receiver)
                        .or_default()
                        .insert(event.clone());
                } else {
                    self.dynamic_registrations.insert(receiver);
                }
            }
        }
    }

    fn dispatch(&mut self, shared: &mut State) {
        self.in_dispatch = true;
        self.total_steps = 0;
        self.total_step_limit = MAX_TOTAL_DISPATCH_STEPS;
        let mut handlers = std::mem::take(&mut self.handlers);
        let mut seen_handlers: BTreeSet<(Option<usize>, usize, bool)> = handlers
            .iter()
            .map(|h| (h.receiver, h.id, h.event))
            .collect();
        let captured_cells = self.next_object;
        for pass in 0..MAX_EVENT_RUNS {
            let before = shared.clone();
            let existing_objects = self.next_object;
            let regs_before = self
                .registrations
                .values()
                .map(BTreeSet::len)
                .sum::<usize>()
                + self.dynamic_registrations.len();
            let mut new_handlers_added = false;
            let mut index = 0;
            while index < handlers.len() {
                if self.total_steps >= self.total_step_limit {
                    self.limited = true;
                    break;
                }
                let handler = Handler {
                    receiver: handlers[index].receiver,
                    id: handlers[index].id,
                    event: handlers[index].event,
                };
                index += 1;
                let location = self.functions[handler.id].location.clone();
                let events: Vec<_> = handler
                    .receiver
                    .filter(|_| handler.event)
                    .and_then(|receiver| self.registrations.get(&receiver))
                    .into_iter()
                    .flatten()
                    .cloned()
                    .collect();
                let dynamic = handler.event
                    && handler
                        .receiver
                        .is_some_and(|receiver| self.dynamic_registrations.contains(&receiver));
                let runs = self.plan_event_runs(events, dynamic);
                for run in runs {
                    if self.total_steps >= self.total_step_limit {
                        self.limited = true;
                        break;
                    }
                    self.steps = 0;
                    self.step_limit = MAX_DISPATCH_RUN_STEPS;
                    self.dispatch_site_ordinals.clear();
                    self.dispatch_closure_ordinals.clear();
                    let mut detached = shared.clone();
                    detached.combat_possible =
                        !matches!(run.as_slice(), [event] if event == "PLAYER_REGEN_ENABLED");
                    let mut args: Vec<Abstract> = handler
                        .receiver
                        .map(|receiver| self.object_value(receiver))
                        .into_iter()
                        .collect();
                    if handler.event {
                        args.push(Abstract {
                            event_parameter: true,
                            truthy: Some(true),
                            literal: match run.as_slice() {
                                [event] => Some(event.clone()),
                                _ => None,
                            },
                            ..Abstract::default()
                        });
                        let payload = run
                            .iter()
                            .map(|e| self.payload(e, &location, &mut detached))
                            .reduce(merge_values)
                            .unwrap_or_else(|| {
                                vec![
                                    self.boundary(&location, "OnEvent payload cannot be resolved");
                                    4
                                ]
                            });
                        args.extend(payload);
                    }
                    self.run_function(handler.id, args, &location, &mut detached);
                    *shared = std::mem::take(shared).join(detached);
                    for queued in std::mem::take(&mut self.handlers) {
                        if seen_handlers.insert((queued.receiver, queued.id, queued.event)) {
                            handlers.push(queued);
                            new_handlers_added = true;
                        }
                    }
                }
            }
            if self.total_steps >= self.total_step_limit {
                self.limited = true;
                break;
            }
            let regs_after = self
                .registrations
                .values()
                .map(BTreeSet::len)
                .sum::<usize>()
                + self.dynamic_registrations.len();
            let opaque_unchanged = before.opaque_objects.same_through(
                &shared.opaque_objects,
                existing_objects,
                |_, old, new| old == Some(new),
            );
            if !new_handlers_added
                && regs_after == regs_before
                && opaque_unchanged
                && before.locals.same_through(&shared.locals, captured_cells)
                && before.fields.same_through(&shared.fields, existing_objects)
            {
                break;
            }
            if pass + 1 == MAX_EVENT_RUNS {
                self.limited = true;
                break;
            }
        }
        self.in_dispatch = false;
    }

    fn plan_event_runs(&mut self, events: Vec<String>, dynamic: bool) -> Vec<Vec<String>> {
        if events.is_empty() {
            return vec![Vec::new()];
        }
        let mut runs = Vec::new();
        if events.len() <= MAX_EVENT_RUNS {
            runs.extend(events.into_iter().map(|event| vec![event]));
        } else {
            let mut regen = false;
            let mut secret_events = Vec::new();
            let mut clean_events = Vec::new();
            let mut unknown_events = Vec::new();
            for event in events {
                if event == "PLAYER_REGEN_ENABLED" {
                    regen = true;
                } else if self.event_has_secret_payload(&event) {
                    secret_events.push(event);
                } else if self.events.get(event.as_str()).copied().flatten().is_some() {
                    clean_events.push(event);
                } else {
                    unknown_events.push(event);
                }
            }
            if regen {
                runs.push(vec!["PLAYER_REGEN_ENABLED".into()]);
            }
            if secret_events.len() <= MAX_EVENT_RUNS {
                runs.extend(secret_events.into_iter().map(|event| vec![event]));
            } else {
                self.limited = true;
                runs.push(secret_events);
            }
            if !clean_events.is_empty() {
                runs.push(clean_events);
            }
            if !unknown_events.is_empty() {
                runs.push(unknown_events);
            }
        }
        if dynamic {
            runs.push(Vec::new());
        }
        runs
    }

    fn event_has_secret_payload(&self, event: &str) -> bool {
        let Some(record) = self.events.get(event).copied().flatten() else {
            return false;
        };
        active(&record.security, "SecretPayloads")
            || game_predicates(record).next().is_some()
            || record.payload.iter().any(|slot| {
                !active(&slot.security, "NeverSecret")
                    && (active(&slot.security, "ConditionalSecret")
                        || active(&slot.security, "SecretValue")
                        || self.slot_has_secret_field(slot, 0))
            })
    }

    fn slot_has_secret_field(&self, slot: &ApiSlot, depth: usize) -> bool {
        if depth >= MAX_STRUCT_DEPTH {
            return false;
        }
        let ty = slot
            .inner_type
            .as_deref()
            .filter(|_| slot.lua_type == "table")
            .unwrap_or(&slot.lua_type);
        let Some(record) = self.structs.get(ty) else {
            return false;
        };
        record.fields.iter().any(|field| {
            !active(&field.security, "NeverSecret")
                && (active(&field.security, "SecretValue")
                    || active(&field.security, "ConditionalSecret")
                    || self.slot_has_secret_field(field, depth + 1))
        })
    }

    fn parse_block(&mut self, index: usize) -> Option<LuaBlock> {
        let program = &self.programs[index];
        if let Some((offset, message)) = &program.error {
            self.limited = true;
            let unit = &self.units[index];
            let location = source_location(&unit.path, &program.doc, &unit.inline_lines, *offset);
            self.boundary(&location, message);
        }
        program.body.clone()
    }

    fn location(&self, node: &impl LuaAstNode) -> Location {
        let unit = self.unit;
        let input = &self.units[unit];
        source_location(
            &input.path,
            &self.programs[unit].doc,
            &input.inline_lines,
            syntax::start(node),
        )
    }

    fn object(&mut self) -> usize {
        self.next_object += 1;
        self.next_object
    }

    fn site_object(&mut self, offset: usize, tag: usize) -> usize {
        if !self.in_dispatch {
            return self.object();
        }
        const MAX_SITE_ORDINALS: usize = 16;
        let ord_entry = self
            .dispatch_site_ordinals
            .entry((self.unit, offset, tag))
            .or_insert(0);
        let ordinal = (*ord_entry).min(MAX_SITE_ORDINALS);
        *ord_entry = ord_entry.saturating_add(1);
        let key = (self.unit, offset, tag, ordinal);
        if let Some(&id) = self.dispatch_sites.get(&key) {
            return id;
        }
        let id = self.object();
        self.dispatch_sites.insert(key, id);
        id
    }

    fn track_unknown_chains(&self) -> bool {
        self.count_only.is_none()
    }

    fn remaining_steps(&self) -> usize {
        self.step_limit
            .saturating_sub(self.steps)
            .min(self.total_step_limit.saturating_sub(self.total_steps))
    }

    fn consume_steps(&mut self, count: usize) {
        self.steps += count;
        self.total_steps += count;
    }

    fn step_value(&self, value: Abstract, location: &Location, detail: &str) -> Abstract {
        value.step_with(location, detail, self.track_unknown_chains())
    }

    fn derived_value(&self, inputs: &[Abstract], location: &Location, detail: &str) -> Abstract {
        Abstract::derived(inputs, location, detail, self.track_unknown_chains())
    }

    fn site_widget_object(&mut self, offset: usize, info: ObjectInfo) -> Abstract {
        let tag = usize::from(info.protected) | 0x2000_0000;
        let id = self.site_object(offset, tag);
        self.objects.entry(id).or_insert(info);
        self.object_value(id)
    }

    fn object_value(&self, id: usize) -> Abstract {
        Abstract {
            protected: self.objects.get(&id).is_some_and(|info| info.protected),
            ..Abstract::object(id)
        }
    }

    /// Record one finding per sink, keeping the shortest propagation chain.
    fn finding(&mut self, location: &Location, kind: FindingKind, subject: &str, value: &Abstract) {
        let key = (kind, location.clone(), subject.to_owned(), value.state);
        if let Some(unknown) = &mut self.count_only
            && !kind.confirmed(value.state)
        {
            unknown.insert(key);
            return;
        }
        let mut chain = value.chain_slice().to_vec();
        let sink = FlowStep {
            location: location.clone(),
            detail: subject.into(),
        };
        if chain.last() != Some(&sink) {
            chain.push(sink);
        }
        let finding = FlowFinding {
            kind,
            location: location.clone(),
            subject: subject.into(),
            state: value.state,
            chain,
            omitted_steps: value.omitted_steps,
        };
        match self.findings.get(&key) {
            Some(existing)
                if (existing.chain.len(), &existing.chain)
                    <= (finding.chain.len(), &finding.chain) => {}
            _ => {
                self.findings.insert(key, finding);
            }
        }
    }

    fn boundary(&mut self, location: &Location, detail: &str) -> Abstract {
        let value = self.step_value(
            Abstract {
                state: ValueState::Unknown,
                ..Abstract::default()
            },
            location,
            detail,
        );
        self.finding(location, FindingKind::Boundary, detail, &value);
        value
    }

    fn tick(&mut self, node: &impl LuaAstNode) -> bool {
        self.steps += 1;
        self.total_steps += 1;
        if self.steps <= self.step_limit && self.total_steps <= self.total_step_limit {
            return true;
        }
        if self.steps == self.step_limit + 1 || self.total_steps == self.total_step_limit + 1 {
            self.boundary(&self.location(node), "flow step limit");
        }
        self.limited = true;
        false
    }

    fn block(&mut self, block: &LuaBlock, state: &mut State) -> Control {
        let mut result = Control::next();
        let instructions = self.programs[self.unit]
            .blocks
            .borrow_mut()
            .entry((syntax::start(block), syntax::end(block)))
            .or_insert_with(|| {
                let mut code: Vec<_> = block
                    .get_stats()
                    .map(|stat| Instruction {
                        fast: SimpleStatement::compile(&stat),
                        stat,
                        repeat: 1,
                    })
                    .collect();
                // Repeated clean arithmetic has the same abstract result after its first
                // assignment. Keep the original statements for taint and budget fallbacks.
                for i in (1..code.len()).rev() {
                    if let (
                        Some(SimpleStatement::Arithmetic { dest: a, source: b }),
                        Some(SimpleStatement::Arithmetic { dest: c, source: d }),
                    ) = (&code[i - 1].fast, &code[i].fast)
                        && a == c
                        && b == d
                    {
                        code[i - 1].repeat += code[i].repeat;
                    }
                }
                code.into()
            })
            .clone();
        let mut cursor = 0;
        while let Some(instruction) = instructions.get(cursor) {
            cursor += 1;
            if !result.continues {
                break;
            }
            let stat = &instruction.stat;
            if !self.tick(stat) {
                let location = self.location(stat);
                self.boundary(&location, "remaining statements are unknown");
                break;
            }
            if instruction
                .fast
                .as_ref()
                .is_some_and(|op| op.run(self, state))
            {
                // Each following arithmetic statement consumes one statement and three expressions.
                let skipped = (instruction.repeat - 1).min(self.remaining_steps() / 4);
                cursor += skipped;
                self.consume_steps(4 * skipped);
                continue;
            }
            let location = self.location(stat);
            let next = self.statement(stat.clone(), state, &location);
            result.continues = next.continues;
            result.merge_exits(next);
        }
        result
    }

    fn scoped(&mut self, block: Option<LuaBlock>, state: &mut State) -> Control {
        state.scopes.push();
        let mut result = block.map_or_else(Control::next, |block| self.block(&block, state));
        result.pop_scope(state);
        result
    }

    fn statement(&mut self, stat: LuaStat, state: &mut State, location: &Location) -> Control {
        match stat {
            LuaStat::LocalStat(local) => {
                let names: Vec<_> = local
                    .get_local_name_list()
                    .filter_map(|n| n.get_name_token())
                    .collect();
                let mut values = self.values(&local.get_value_exprs().collect::<Vec<_>>(), state);
                adjust_values(&mut values, names.len());
                for (name, value) in names.into_iter().zip(values) {
                    let offset = u32::from(name.get_range().start()) as usize;
                    let name = name.get_text();
                    let value = self.step_value(value, location, &format!("assign {name}"));
                    let id = self.site_object(offset, self.depth | 0x4000_0000);
                    state.local(id, name.into(), value);
                }
            }
            LuaStat::AssignStat(assign) => {
                let (vars, exprs) = assign.get_var_and_expr_list();
                let targets: Vec<_> = vars
                    .into_iter()
                    .map(|var| {
                        let expr = var.to_expr();
                        (self.assignment_target(&expr, state), expr)
                    })
                    .collect();
                let mut values = self.values(&exprs, state);
                adjust_values(&mut values, targets.len());
                for ((target, expr), value) in targets.into_iter().zip(values).rev() {
                    self.store(target, &expr, value, state, location);
                }
            }
            LuaStat::LocalFuncStat(function) => {
                if let (Some(name), Some(closure)) = (
                    function.get_local_name().and_then(|n| n.get_name_token()),
                    function.get_closure(),
                ) {
                    let offset = u32::from(name.get_range().start()) as usize;
                    let name = name.get_text();
                    let id = self.site_object(offset, self.depth | 0x4000_0000);
                    state.local(id, name.into(), Abstract::default());
                    let value = self.function(closure, state, false);
                    state.assign(name.into(), value);
                }
            }
            LuaStat::FuncStat(function) => {
                if let (Some(target), Some(closure)) =
                    (function.get_func_name(), function.get_closure())
                {
                    let expression = target.to_expr();
                    let implicit_self = syntax::method_target(&expression);
                    let value = self.function(closure, state, implicit_self);
                    self.write(&expression, value, state, location);
                }
            }
            LuaStat::CallExprStat(stat) => {
                if let Some(call) = stat.get_call_expr() {
                    self.call(&call, state);
                }
            }
            LuaStat::ReturnStat(stat) => {
                let values = self
                    .values(&stat.get_expr_list().collect::<Vec<_>>(), state)
                    .into_iter()
                    .map(|v| self.step_value(v, location, "return"))
                    .collect();
                return Control {
                    continues: false,
                    exit: Some((state.clone(), values)),
                    breaks: None,
                };
            }
            LuaStat::IfStat(stat) => {
                let mut branches = vec![(stat.get_condition_expr(), stat.get_block())];
                branches.extend(
                    stat.get_all_clause()
                        .map(|clause| (clause.get_condition_expr(), clause.get_block())),
                );
                return self.branches(branches, state);
            }
            LuaStat::DoStat(stat) => return self.scoped(stat.get_block(), state),
            LuaStat::BreakStat(_) => {
                return Control {
                    breaks: Some(state.clone()),
                    ..Control::default()
                };
            }
            LuaStat::WhileStat(stat) => {
                return self.loop_block(
                    stat.get_block(),
                    stat.get_condition_expr(),
                    false,
                    Vec::new(),
                    state,
                );
            }
            LuaStat::RepeatStat(stat) => {
                return self.loop_block(
                    stat.get_block(),
                    stat.get_condition_expr(),
                    true,
                    Vec::new(),
                    state,
                );
            }
            LuaStat::ForStat(stat) => {
                for expr in stat.get_iter_expr() {
                    let bound = self.value(&expr, state);
                    self.check_operation(&bound, &self.location(&expr), "numeric for bound");
                }
                let bindings = stat
                    .get_var_name()
                    .map(|name| (name.get_text().to_owned(), Abstract::default()))
                    .into_iter()
                    .collect();
                return self.loop_block(stat.get_block(), None, false, bindings, state);
            }
            LuaStat::ForRangeStat(stat) => {
                let exprs: Vec<_> = stat.get_expr_list().collect();
                let element = self.iteration_value(&exprs, state, location);
                let values = std::iter::once(Abstract::default()).chain(std::iter::repeat(element));
                let bindings = stat
                    .get_var_name_list()
                    .map(|n| n.get_text().to_owned())
                    .zip(values)
                    .collect();
                return self.loop_block(stat.get_block(), None, false, bindings, state);
            }
            _ => {}
        }
        Control::next()
    }

    /// The value bound to generic `for` variables after the key.
    fn iteration_value(
        &mut self,
        exprs: &[LuaExpr],
        state: &mut State,
        location: &Location,
    ) -> Abstract {
        let iterated = match exprs {
            [LuaExpr::CallExpr(call)]
                if call
                    .get_prefix_expr()
                    .and_then(|prefix| syntax::path(&prefix))
                    .is_some_and(|name| matches!(name.as_str(), "ipairs" | "pairs" | "next")) =>
            {
                syntax::args(call)
                    .first()
                    .map(|arg| self.value(arg, state))
                    .unwrap_or_default()
            }
            _ => {
                let values = self.values(exprs, state);
                return self.derived_value(&values, location, "iterate");
            }
        };
        if iterated.objects.is_empty() {
            return self.step_value(iterated, location, "iterate");
        };
        let field = state.field(&iterated, &FieldKey::Any).unwrap_or_default();
        if iterated.objects.is_summary() {
            self.limited = true;
            return field
                .join(self.boundary(location, "aliased object set"))
                .join_state(&iterated);
        }
        self.step_value(field, location, "iterate")
    }

    fn branches(
        &mut self,
        branches: Vec<(Option<LuaExpr>, Option<LuaBlock>)>,
        state: &mut State,
    ) -> Control {
        let mut remaining = Some(state.clone());
        let mut joined: Option<State> = None;
        let mut result = Control::default();
        for (condition, block) in branches {
            let Some(previous) = remaining.take() else {
                break;
            };
            let (yes, no) = match condition {
                Some(condition) => self.branch_states(&condition, previous),
                None => (Some(previous), None),
            };
            remaining = no;
            let Some(mut yes) = yes else { continue };
            let branch = self.scoped(block, &mut yes);
            if branch.continues {
                joined = join_paths(joined, Some(yes));
            }
            result.merge_exits(branch);
        }
        if let Some(next) = join_paths(joined, remaining) {
            *state = next;
            result.continues = true;
        }
        result
    }

    /// Explore at most two iterations, keeping break and return paths off the back edge.
    fn loop_block(
        &mut self,
        block: Option<LuaBlock>,
        condition: Option<LuaExpr>,
        repeat: bool,
        bindings: Vec<(String, Abstract)>,
        state: &mut State,
    ) -> Control {
        let mut exits = Control::default();
        let mut after_loop = None;
        let mut iteration = state.clone();
        let loop_offset = block.as_ref().map_or(0, syntax::start);
        for pass in 0..2 {
            iteration.scopes.push();
            for (bi, (name, value)) in bindings.iter().enumerate() {
                let id = self.site_object(loop_offset.wrapping_add(bi), self.depth | 0x6000_0000);
                iteration.local(id, name.clone(), value.clone());
            }
            if !repeat {
                let enter = condition
                    .as_ref()
                    .and_then(|c| self.condition(c, &mut iteration));
                if enter != Some(true) {
                    let mut skipped = iteration.clone();
                    skipped.scopes.pop();
                    after_loop = join_paths(after_loop, Some(skipped));
                }
                if enter == Some(false) {
                    break;
                }
            }
            let before_body = (pass == 0).then(|| iteration.clone());
            let mut result = block
                .as_ref()
                .map_or_else(Control::next, |b| self.block(b, &mut iteration));
            let body_unchanged = before_body
                .as_ref()
                .is_some_and(|before| iteration.same_ptr(before));
            let continues = result.continues;
            let until = if repeat && continues {
                condition
                    .as_ref()
                    .and_then(|c| self.condition(c, &mut iteration))
            } else {
                None
            };
            result.pop_scope(&mut iteration);
            after_loop = join_paths(after_loop, result.breaks.take());
            exits.merge_exits(result);
            if !continues {
                break;
            }
            if repeat && until != Some(false) {
                after_loop = join_paths(after_loop, Some(iteration.clone()));
            }
            if until == Some(true) {
                break;
            }
            if pass == 0 && body_unchanged {
                self.limited = true;
                after_loop = join_paths(after_loop, Some(iteration.clone()));
                break;
            }
            if pass == 1 {
                self.limited = true;
                after_loop = join_paths(after_loop, Some(iteration.clone()));
            }
        }
        if let Some(next) = after_loop {
            *state = next;
            exits.continues = true;
        }
        exits
    }

    fn condition(&mut self, expr: &LuaExpr, state: &mut State) -> Option<bool> {
        let value = self.value(expr, state);
        if value.state != ValueState::Clean {
            self.finding(
                &self.location(expr),
                FindingKind::SecretOperation,
                "truth test",
                &value,
            );
            None
        } else {
            value.truthy
        }
    }

    fn branch_states(
        &mut self,
        expr: &LuaExpr,
        mut state: State,
    ) -> (Option<State>, Option<State>) {
        match Test::parse(expr) {
            Test::Truth(inner, positive) => {
                let (yes, no) = self.branch_states(&inner, state);
                return if positive { (yes, no) } else { (no, yes) };
            }
            Test::Logical(left, right, and) => {
                let (yes, no) = self.branch_states(&left, state);
                let (continuing, skipped) = if and { (yes, no) } else { (no, yes) };
                let (yes, no) = continuing
                    .map(|s| self.branch_states(&right, s))
                    .unwrap_or_default();
                return if and {
                    (yes, join_paths(skipped, no))
                } else {
                    (join_paths(skipped, yes), no)
                };
            }
            _ => {}
        }
        let truthy = self.condition(expr, &mut state);
        let yes = (truthy != Some(false)).then(|| {
            let mut yes = state.clone();
            self.guard(expr, &mut yes, true);
            yes
        });
        let no = (truthy != Some(true)).then(|| {
            self.guard(expr, &mut state, false);
            state
        });
        (yes, no)
    }

    /// Resolve a callee name to its canonical builtin/native name, supporting both
    /// unshadowed globals and localized aliases (`local issecretvalue = issecretvalue`).
    fn resolve_predicate<'s>(
        &self,
        name: &'s str,
        state: &State,
    ) -> Option<std::borrow::Cow<'s, str>> {
        match state.read(name) {
            None => Some(std::borrow::Cow::Borrowed(name)),
            Some(val) => val.native.map(std::borrow::Cow::Owned),
        }
    }

    fn predicate_exists(&self, expr: &LuaExpr, state: &State) -> bool {
        match Test::parse(expr) {
            Test::Truth(e, true) => self.predicate_exists(&e, state),
            Test::Logical(a, b, true) => {
                self.predicate_exists(&a, state) && self.predicate_exists(&b, state)
            }
            _ => syntax::path(expr).is_some_and(|name| {
                self.resolve_predicate(&name, state)
                    .is_some_and(|canonical| {
                        let c = canonical.as_ref();
                        self.calls.contains_key(c)
                            && (ACCESS_WHEN_TRUE.contains(&c) || ACCESS_WHEN_FALSE.contains(&c))
                    })
            }),
        }
    }

    fn may_change_bindings(&self, expr: &LuaExpr, state: &State) -> bool {
        let mut calls = expr.syntax().descendants().filter_map(LuaCallExpr::cast);
        calls.any(|call| {
            !call
                .get_prefix_expr()
                .and_then(|prefix| syntax::path(&prefix))
                .is_some_and(|name| {
                    self.resolve_predicate(&name, state)
                        .is_some_and(|canonical| {
                            let c = canonical.as_ref();
                            self.calls.contains_key(c)
                                && (ACCESS_WHEN_TRUE.contains(&c) || ACCESS_WHEN_FALSE.contains(&c))
                        })
                })
        })
    }

    fn guard(&mut self, condition: &LuaExpr, state: &mut State, when_true: bool) {
        match Test::parse(condition) {
            Test::Truth(inner, positive) => self.guard(&inner, state, positive == when_true),
            Test::Logical(left, right, and) => {
                if and == when_true {
                    if !self.may_change_bindings(&right, state) {
                        self.guard(&left, state, when_true);
                    }
                    self.guard(&right, state, when_true);
                } else if and && self.predicate_exists(&left, state) {
                    self.guard(&right, state, when_true);
                }
            }
            Test::Compare(left, right, equality) => {
                let equal = equality == when_true;
                for (literal, other) in [(&left, &right), (&right, &left)] {
                    if let LuaExpr::LiteralExpr(lit) = literal
                        && let Some(LuaLiteralToken::Bool(b)) = lit.get_literal()
                    {
                        self.guard(other, state, (b.get_text() == "true") == equal);
                        return;
                    }
                    if equal
                        && syntax::literal_string(literal).as_deref()
                            == Some("PLAYER_REGEN_ENABLED")
                        && syntax::path(other)
                            .and_then(|p| state.lookup(&p))
                            .is_some_and(|v| v.event_parameter)
                    {
                        state.combat_possible = false;
                    }
                }
            }
            Test::Other => {
                // Stored boolean predicate local: `local s = issecretvalue(x); if s then return end`.
                if let Some(var_name) = syntax::path(condition)
                    && let Some((
                        target_path,
                        saved_binding,
                        saved_root_ver,
                        saved_field_epoch,
                        accessible_when_true,
                        contents,
                    )) = state.read(&var_name).and_then(|v| v.guard_fact.clone())
                    && when_true == accessible_when_true
                {
                    let root = target_path.split('.').next().unwrap_or(&target_path);
                    let binding_matches = state.binding(root) == saved_binding;
                    let version_matches = state.root_version(root, saved_binding) == saved_root_ver;
                    let field_matches =
                        !target_path.contains('.') || state.field_write_epoch == saved_field_epoch;
                    if binding_matches && version_matches && field_matches {
                        self.declassify_path(&target_path, state, contents);
                    }
                    return;
                }
                let LuaExpr::CallExpr(call) = condition else {
                    return;
                };
                let Some(callee) = call.get_prefix_expr().and_then(|expr| syntax::path(&expr))
                else {
                    return;
                };
                let Some(canonical) = self
                    .resolve_predicate(&callee, state)
                    .map(|c| c.into_owned())
                else {
                    return;
                };
                if canonical == "InCombatLockdown" && !when_true {
                    state.combat_possible = false;
                    return;
                }
                let accessible = (ACCESS_WHEN_TRUE.contains(&canonical.as_str()) && when_true)
                    || (ACCESS_WHEN_FALSE.contains(&canonical.as_str()) && !when_true);
                if accessible && self.calls.contains_key(canonical.as_str()) {
                    let args = syntax::args(call);
                    let variadic = matches!(
                        canonical.as_str(),
                        "hasanysecretvalues" | "canaccessallvalues"
                    );
                    if args.len() == 1 || variadic {
                        for arg in args.iter().rev() {
                            // Earlier arguments were sampled before this call could rebind them.
                            if self.may_change_bindings(arg, state) {
                                break;
                            }
                            self.declassify(
                                arg,
                                state,
                                matches!(canonical.as_str(), "canaccesstable" | "issecrettable"),
                            );
                        }
                    }
                }
            }
        }
    }

    /// Narrow a guarded plain variable or dotted path (from a stored boolean guard local).
    fn declassify_path(&self, path: &str, state: &mut State, contents: bool) {
        if !path.contains('.') {
            let Some(mut value) = state.read(path) else {
                return;
            };
            if contents && let Some(id) = value.sole_object() {
                state.declassify(id);
            }
            value.state = ValueState::Clean;
            value.chain = None;
            value.omitted_steps = 0;
            state.assign(path.to_owned(), value);
            return;
        }
        let Some((owner_path, field_name)) = path.rsplit_once('.') else {
            return;
        };
        let Some(owner) = state.lookup(owner_path) else {
            return;
        };
        let Some(owner_id) = owner.sole_object() else {
            return;
        };
        let key = FieldKey::Name(field_name.to_owned());
        let Some(mut value) = state.object_field(owner_id, &key) else {
            return;
        };
        if contents && let Some(id) = value.sole_object() {
            state.declassify(id);
        }
        value.state = ValueState::Clean;
        value.chain = None;
        value.omitted_steps = 0;
        state.write_field(owner_id, key, value, false);
    }

    /// Narrow a guarded path to clean without inventing writes through unknown tables.
    fn declassify(&mut self, arg: &LuaExpr, state: &mut State, contents: bool) {
        if let LuaExpr::ParenExpr(paren) = arg {
            if let Some(inner) = paren.get_expr() {
                self.declassify(&inner, state, contents);
            }
            return;
        }
        // Only plain paths can be re-read without running the argument again.
        if syntax::path(arg).is_none() {
            return;
        }
        let target = self.assignment_target(arg, state);
        let value = match &target {
            AssignmentTarget::Name(name) => state.read(name),
            AssignmentTarget::Field(ids, key) if ids.len() == 1 && !ids.is_summary() => {
                ids.first().and_then(|id| state.object_field(*id, key))
            }
            _ => None,
        };
        let Some(mut value) = value else {
            return;
        };
        if contents && let Some(id) = value.sole_object() {
            state.declassify(id);
        }
        value.state = ValueState::Clean;
        value.chain = None;
        value.omitted_steps = 0;
        match target {
            AssignmentTarget::Name(name) => state.assign(name, value),
            AssignmentTarget::Field(ids, key) => {
                for &id in ids.iter() {
                    state.write_field(id, key.clone(), value.clone(), false);
                }
            }
            AssignmentTarget::Unsupported => {}
        }
    }

    fn values(&mut self, items: &[LuaExpr], state: &mut State) -> Vec<Abstract> {
        let mut values = Vec::new();
        let length = items.len();
        for (i, item) in items.iter().enumerate() {
            let last = i + 1 == length;
            match item {
                LuaExpr::CallExpr(call) if last => values.extend(self.call(call, state)),
                LuaExpr::LiteralExpr(lit)
                    if last && matches!(lit.get_literal(), Some(LuaLiteralToken::Dots(_))) =>
                {
                    values.extend(state.varargs.iter().cloned());
                }
                _ => values.push(self.value(item, state)),
            }
        }
        values
    }

    fn native_value(&self, path: Option<String>, state: &State) -> Abstract {
        let native = path.filter(|p| {
            let root = p.split('.').next().unwrap_or(p);
            self.calls.contains_key(p.as_str()) && state.read(root).is_none()
        });
        Abstract {
            truthy: native.as_ref().map(|_| true),
            native,
            ..Abstract::default()
        }
    }

    fn value(&mut self, expr: &LuaExpr, state: &mut State) -> Abstract {
        if !self.tick(expr) {
            return self.boundary(&self.location(expr), "unvisited expression");
        }
        match expr {
            LuaExpr::LiteralExpr(lit) => literal_value(lit).unwrap_or_else(|| {
                if matches!(lit.get_literal(), Some(LuaLiteralToken::Dots(_))) {
                    state
                        .varargs
                        .first()
                        .cloned()
                        .map(Abstract::scalar)
                        .unwrap_or_else(Abstract::nil)
                } else {
                    Abstract::default()
                }
            }),
            LuaExpr::NameExpr(name) => name
                .get_name_text()
                .map(|name| {
                    state
                        .read(&name)
                        .unwrap_or_else(|| self.native_value(Some(name), state))
                })
                .unwrap_or_default(),
            LuaExpr::IndexExpr(index) => {
                let location = self.location(expr);
                let (owner, key) = self.index_operands(index, state);
                let field = state.field(&owner, &key);
                if owner.objects.is_summary() {
                    self.limited = true;
                    return field
                        .unwrap_or_default()
                        .join(self.boundary(&location, "aliased object set"))
                        .join_state(&owner);
                }
                if key == FieldKey::Any {
                    return field
                        .unwrap_or_default()
                        .join(self.boundary(&location, "dynamic table index"))
                        .join_state(&owner);
                }
                if let Some(field) = field {
                    return self.step_value(
                        field.join_state(&owner),
                        &location,
                        "read table field",
                    );
                }
                if owner.state != ValueState::Clean {
                    return self
                        .boundary(&location, "dynamic table index")
                        .join_state(&owner);
                }
                if owner.objects.contains(&GLOBAL_TABLE)
                    && let FieldKey::Name(name) = key
                {
                    return Abstract {
                        native: self.calls.contains_key(name.as_str()).then_some(name),
                        ..Abstract::default()
                    };
                }
                if owner.objects.is_empty() {
                    self.native_value(syntax::path(expr), state)
                } else {
                    Abstract::nil()
                }
            }
            LuaExpr::ParenExpr(paren) => paren
                .get_expr()
                .map_or_else(Abstract::default, |expr| self.value(&expr, state)),
            LuaExpr::CallExpr(call) => self
                .call(call, state)
                .into_iter()
                .next()
                .map(Abstract::scalar)
                .unwrap_or_else(Abstract::nil),
            LuaExpr::ClosureExpr(closure) => self.function(closure.clone(), state, false),
            LuaExpr::TableExpr(table) => {
                let location = self.location(expr);
                let offset = syntax::start(table);
                let id = self.site_object(offset, 0x1000_0000);
                let literal = self.programs[self.unit]
                    .tables
                    .borrow_mut()
                    .entry(offset)
                    .or_insert_with(|| LiteralTable::compile(table))
                    .clone();
                if let Some(literal) = literal.filter(|t| t.steps <= self.remaining_steps()) {
                    state.fields.insert_page(id, literal.fields);
                    self.consume_steps(literal.steps);
                    return Abstract::object(id);
                }
                let mut sequence = 0;
                let mut fields = table.get_fields().peekable();
                while let Some(field) = fields.next() {
                    let Some(expr) = field.get_value_expr() else {
                        continue;
                    };
                    if field.is_value_field() {
                        let values = if fields.peek().is_none() {
                            self.values(std::slice::from_ref(&expr), state)
                        } else {
                            vec![self.value(&expr, state)]
                        };
                        for value in values {
                            sequence += 1;
                            let value =
                                self.step_value(value.scalar(), &location, "construct table field");
                            state.fields.insert(
                                (
                                    id,
                                    if value.open_tail {
                                        FieldKey::ArrayElement
                                    } else {
                                        FieldKey::Integer(sequence)
                                    },
                                ),
                                value,
                            );
                        }
                        continue;
                    }
                    let key = self.index_key(field.get_field_key(), state);
                    let value = self.value(&expr, state);
                    let value = self.step_value(value, &location, "construct table field");
                    state.write_field(id, key, value, false);
                }
                Abstract::object(id)
            }
            LuaExpr::UnaryExpr(unary) => {
                let location = self.location(expr);
                let operand = unary
                    .get_expr()
                    .map(|expr| self.value(&expr, state))
                    .unwrap_or_default();
                let token = unary.get_op_token();
                let integer = operand.integer;
                let mut result = self.operation(
                    operand,
                    &location,
                    token
                        .as_ref()
                        .map_or("unary operator", LuaAstToken::get_text),
                );
                if token.is_some_and(|t| t.get_text() == "-") {
                    result.integer = integer.and_then(i64::checked_neg);
                }
                result
            }
            LuaExpr::BinaryExpr(binary) => {
                let location = self.location(expr);
                let Some((left, right)) = binary.get_exprs() else {
                    return self.boundary(&location, "incomplete binary expression");
                };
                let lhs = self.value(&left, state);
                let token = binary.get_op_token();
                let operator = token
                    .as_ref()
                    .map_or("binary operator", LuaAstToken::get_text);
                if matches!(operator, "and" | "or") {
                    let and = operator == "and";
                    if lhs.state != ValueState::Clean {
                        self.finding(&location, FindingKind::SecretOperation, operator, &lhs);
                    }
                    if let Some(truthy) = lhs.truthy.filter(|_| lhs.state == ValueState::Clean) {
                        if truthy == and {
                            self.guard(&left, state, and);
                            return self.value(&right, state);
                        }
                        return lhs;
                    }
                    let mut rhs_state = state.clone();
                    self.guard(&left, &mut rhs_state, and);
                    let rhs = self.value(&right, &mut rhs_state);
                    *state = std::mem::take(state).join(rhs_state);
                    return lhs.join(rhs);
                }
                let rhs = self.value(&right, state);
                if operator == ".." {
                    // Concatenation accepts secrets; the result is secret.
                    let mut joined =
                        self.derived_value(&[lhs.clone(), rhs.clone()], &location, "..");
                    joined.truthy = Some(true);
                    if let (Some(a), Some(b)) = (&lhs.literal, &rhs.literal) {
                        joined.literal = Some(format!("{a}{b}"));
                    }
                    return joined;
                }
                let equality = match (operator, lhs.string(), rhs.string()) {
                    ("==", Some(a), Some(b)) => Some(a == b),
                    ("~=", Some(a), Some(b)) => Some(a != b),
                    _ => None,
                };
                let mut result = self.operation(lhs.join(rhs), &location, operator);
                if equality.is_some() {
                    result.truthy = equality;
                }
                result
            }
            _ => self.boundary(&self.location(expr), "unsupported expression"),
        }
    }

    fn check_operation(&mut self, value: &Abstract, location: &Location, operator: &str) {
        if value.state != ValueState::Clean {
            self.finding(location, FindingKind::SecretOperation, operator, value);
        }
    }

    fn operation(&mut self, value: Abstract, location: &Location, operator: &str) -> Abstract {
        self.check_operation(&value, location, operator);
        let truthy = if operator == "not" {
            value.truthy.map(|t| !t)
        } else {
            None
        };
        let guard_fact = if operator == "not" {
            value
                .guard_fact
                .clone()
                .map(|(p, b, rv, fe, acc_true, contents)| (p, b, rv, fe, !acc_true, contents))
        } else {
            None
        };
        let value = Abstract {
            truthy,
            guard_fact,
            ..Abstract::default()
        }
        .join_state(&value);
        self.step_value(value, location, operator)
    }

    fn write(&mut self, target: &LuaExpr, value: Abstract, state: &mut State, location: &Location) {
        let destination = self.assignment_target(target, state);
        self.store(destination, target, value, state, location);
    }

    fn assignment_target(&mut self, target: &LuaExpr, state: &mut State) -> AssignmentTarget {
        match target {
            LuaExpr::NameExpr(name) => name
                .get_name_text()
                .map_or(AssignmentTarget::Unsupported, AssignmentTarget::Name),
            LuaExpr::IndexExpr(index) => {
                let (owner, key) = self.index_operands(index, state);
                AssignmentTarget::Field(owner.objects, key)
            }
            _ => AssignmentTarget::Unsupported,
        }
    }

    fn index_operands(&mut self, index: &LuaIndexExpr, state: &mut State) -> (Abstract, FieldKey) {
        let owner = index
            .get_prefix_expr()
            .map(|owner| self.value(&owner, state))
            .unwrap_or_default();
        let key = self.index_key(index.get_index_key(), state);
        self.check_operation(&owner, &self.location(index), "index");
        (owner, key)
    }

    fn index_key(&mut self, key: Option<LuaIndexKey>, state: &mut State) -> FieldKey {
        match key {
            Some(LuaIndexKey::Expr(expr)) => {
                let value = self.value(&expr, state);
                if value.state == ValueState::Clean {
                    value
                        .integer
                        .map(FieldKey::Integer)
                        .or_else(|| value.literal.map(FieldKey::Name))
                        .unwrap_or_default()
                } else {
                    self.check_operation(&value, &self.location(&expr), "index key");
                    FieldKey::Any
                }
            }
            Some(LuaIndexKey::Integer(token)) => match token.get_number_value() {
                emmylua_parser::NumberResult::Int(n) => FieldKey::Integer(n),
                _ => FieldKey::Any,
            },
            Some(key) => syntax::key_name(key)
                .map(FieldKey::Name)
                .unwrap_or_default(),
            None => FieldKey::Any,
        }
    }

    fn store(
        &mut self,
        target: AssignmentTarget,
        expr: &LuaExpr,
        value: Abstract,
        state: &mut State,
        location: &Location,
    ) {
        let value = if value.state == ValueState::Clean {
            value
        } else {
            let path = syntax::path(expr);
            let label = path.as_deref().unwrap_or("dynamic target");
            self.step_value(value, location, &format!("assign {label}"))
        };
        match target {
            AssignmentTarget::Name(name) => state.assign(name, value),
            AssignmentTarget::Field(objects, key) => {
                if objects.is_empty() && value.state != ValueState::Clean {
                    self.boundary(location, "write through an unresolved object");
                }
                let weak = objects.len() > 1 || objects.is_summary();
                for &id in objects.iter() {
                    state.write_field(id, key.clone(), value.clone(), weak);
                }
            }
            AssignmentTarget::Unsupported => {
                self.boundary(location, "unsupported assignment target");
            }
        }
    }

    fn function(
        &mut self,
        closure: LuaClosureExpr,
        state: &State,
        implicit_self: bool,
    ) -> Abstract {
        let offset = syntax::start(&closure);
        let closure_key = if self.in_dispatch {
            const MAX_CLOSURE_ORDINALS: usize = 8;
            let ord_entry = self
                .dispatch_closure_ordinals
                .entry((self.unit, offset))
                .or_insert(0);
            let ordinal = (*ord_entry).min(MAX_CLOSURE_ORDINALS);
            *ord_entry = ord_entry.saturating_add(1);
            let key = (self.unit, offset, ordinal);
            if let Some(&index) = self.dispatch_closures.get(&key) {
                return Abstract {
                    callable: Some(index),
                    truthy: Some(true),
                    ..Abstract::default()
                };
            }
            Some(key)
        } else {
            None
        };
        let mut params = Vec::new();
        if implicit_self {
            params.push("self".into());
        }
        let mut variadic = false;
        if let Some(list) = closure.get_params_list() {
            for param in list.get_params() {
                if let Some(name) = param.get_name_token() {
                    params.push(name.get_text().into());
                }
                variadic |= param.is_dots();
            }
        }
        let index = self.functions.len();
        self.functions.push(Rc::new(Function {
            unit: self.unit,
            body: closure.get_block(),
            location: self.location(&closure),
            params,
            variadic,
            captured: state.scopes.clone(),
        }));
        if let Some(key) = closure_key {
            self.dispatch_closures.insert(key, index);
        }
        Abstract {
            callable: Some(index),
            truthy: Some(true),
            ..Abstract::default()
        }
    }

    fn run_function(
        &mut self,
        index: usize,
        args: Vec<Abstract>,
        location: &Location,
        state: &mut State,
    ) -> Vec<Abstract> {
        let recursive_entries = self.call_stack.iter().filter(|&&id| id == index).count();
        if self.depth >= MAX_CALL_DEPTH || recursive_entries >= MAX_RECURSION {
            self.limited = true;
            let detail = if recursive_entries >= MAX_RECURSION {
                "recursive call limit"
            } else {
                "call depth limit"
            };
            let unknown = self.boundary(location, detail);
            return vec![unknown.repeated()];
        }
        let function = Rc::clone(&self.functions[index]);
        self.call_stack.push(index);
        self.depth += 1;
        let previous_unit = std::mem::replace(&mut self.unit, function.unit);
        let previous_scopes = std::mem::replace(&mut state.scopes, function.captured.clone());
        let previous_varargs = std::mem::take(&mut state.varargs);
        state.scopes.push();
        let mut args = args;
        let count = function.params.len();
        let rest = if args.len() > count {
            args.split_off(count)
        } else {
            args.last()
                .filter(|v| v.open_tail)
                .cloned()
                .into_iter()
                .collect()
        };
        adjust_values(&mut args, count);
        for (pi, (name, value)) in function.params.iter().zip(args).enumerate() {
            let value = self.step_value(value, location, &format!("pass parameter {name}"));
            let id = self.site_object(
                index.wrapping_mul(64).wrapping_add(pi),
                self.depth | 0x5000_0000,
            );
            state.local(id, name.clone(), value);
        }
        if function.variadic {
            state.varargs = rest;
        }
        let result = function
            .body
            .as_ref()
            .map_or_else(Control::next, |body| self.block(body, state));
        let values = result.finish(state);
        state.scopes = previous_scopes;
        state.varargs = previous_varargs;
        self.unit = previous_unit;
        self.depth -= 1;
        self.call_stack.pop();
        values
    }

    fn call(&mut self, call: &LuaCallExpr, state: &mut State) -> Vec<Abstract> {
        if !self.tick(call) {
            return vec![
                self.boundary(&self.location(call), "unvisited call")
                    .repeated(),
            ];
        }
        let location = self.location(call);
        let site = self.programs[self.unit]
            .calls
            .borrow_mut()
            .entry((syntax::start(call), syntax::end(call)))
            .or_insert_with(|| Rc::new(CallSite::new(call)))
            .clone();
        let receiver = site.receiver.as_ref().map(|expr| self.value(expr, state));
        let method = site.method.as_deref();
        let target = match (method, &receiver, &site.prefix) {
            (Some(method), Some(value), _) => state.field(value, &method.into()),
            (_, _, Some(expr)) => Some(self.value(expr, state)),
            _ => None,
        }
        .unwrap_or_default();
        let name = target
            .native
            .as_deref()
            .or(site.path.as_deref())
            .unwrap_or("<dynamic call>");
        let explicit = name.rsplit_once('.').filter(|(owner, _)| {
            site.explicit_owner.as_deref() == Some(owner) && !self.calls.contains_key(name)
        });
        let mut args = self.values(&site.args, state);
        if let Some(id) = target.callable {
            if let Some(receiver) = receiver {
                args.insert(0, receiver);
            }
            return self.run_function(id, args, &location, state);
        }
        if !target.objects.is_empty() || target.state != ValueState::Clean {
            let label = name.to_owned();
            args.insert(0, target);
            return self.dynamic_call(state, &location, &label, &args);
        }
        if let (Some(method), Some(receiver)) = (method, receiver) {
            let owner = name
                .rsplit_once('.')
                .map_or("<receiver>", |(owner, _)| owner);
            return self.method_call(owner, method, &receiver, &args, state, &location);
        }
        if let Some((owner, method)) = explicit
            && let Some((receiver, rest)) = args.split_first()
        {
            return self.method_call(owner, method, receiver, rest, state, &location);
        }
        let root = name.split('.').next().unwrap_or(name);
        if target.native.is_none() && state.read(root).is_some() {
            return self.dynamic_call(state, &location, name, &args);
        }
        if let Some(mut results) = self.builtin_call(name, &args, state, &location) {
            if self.calls.contains_key(name)
                && (ACCESS_WHEN_TRUE.contains(&name) || ACCESS_WHEN_FALSE.contains(&name))
                && site.args.len() == 1
                && !self.may_change_bindings(&site.args[0], state)
                && let Some(arg_path) = syntax::path(&site.args[0])
                && let Some(first) = results.first_mut()
            {
                let root = arg_path.split('.').next().unwrap_or(&arg_path);
                let root_binding = state.binding(root);
                let root_ver = state.root_version(root, root_binding);
                let field_epoch = state.field_write_epoch;
                state.active_guard_facts = true;
                first.guard_fact = Some((
                    arg_path,
                    root_binding,
                    root_ver,
                    field_epoch,
                    ACCESS_WHEN_TRUE.contains(&name),
                    matches!(name, "canaccesstable" | "issecrettable"),
                ));
            }
            return results;
        }
        if builtins::PROTECTED_LUA_FUNCTIONS.contains(&name) {
            self.combat_check(state, &location, name);
        }
        if matches!(
            name,
            "C_Timer.After" | "C_Timer.NewTimer" | "C_Timer.NewTicker"
        ) && let Some(id) = args.get(1).and_then(|v| v.callable)
        {
            self.handlers.push(Handler {
                receiver: None,
                id,
                event: false,
            });
        }
        if let Some(rule) = self.calls.get(name).copied() {
            return match rule {
                Some(rule) => self.api_call(rule, &args, state, &location, None),
                None => {
                    self.dynamic_call(state, &location, &format!("ambiguous API {name}"), &args)
                }
            };
        }
        if matches!(
            name,
            "C_Timer.After" | "C_Timer.NewTimer" | "C_Timer.NewTicker"
        ) {
            return vec![Abstract::default()];
        }
        self.dynamic_call(state, &location, name, &args)
    }

    /// Modeled Lua and WoW functions that are not API records.
    fn builtin_call(
        &mut self,
        name: &str,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
    ) -> Option<Vec<Abstract>> {
        let literal = |i: usize| args.get(i).and_then(Abstract::string);
        let results = match name {
            _ if self.calls.contains_key(name)
                && (ACCESS_WHEN_TRUE.contains(&name) || ACCESS_WHEN_FALSE.contains(&name)) =>
            {
                vec![Abstract::default()]
            }
            "InCombatLockdown" => vec![Abstract::default()],
            "scrubsecretvalues" if self.calls.contains_key(name) => args
                .iter()
                .cloned()
                .map(|value| {
                    if value.state == ValueState::Clean {
                        value
                    } else {
                        Abstract {
                            open_tail: value.open_tail,
                            ..Abstract::nil()
                        }
                        .join(Abstract {
                            state: ValueState::Clean,
                            ..value
                        })
                    }
                })
                .collect(),
            "secretwrap" if self.calls.contains_key(name) => args
                .iter()
                .map(|arg| Abstract {
                    open_tail: arg.open_tail,
                    ..secret(location, "secretwrap result")
                })
                .collect(),
            "table.insert" | "tinsert" if (2..=3).contains(&args.len()) => {
                let table = &args[0];
                let value = &args[args.len() - 1];
                let weak = table.objects.len() > 1 || table.objects.is_summary();
                for &id in table.objects.iter() {
                    state.write_field(id, FieldKey::ArrayElement, value.clone(), true);
                    if let [_, pos, _] = args {
                        if let Some(i) = pos
                            .integer
                            .filter(|i| *i > 0 && pos.state == ValueState::Clean)
                        {
                            state.insert_at(id, i, value, weak);
                        } else {
                            state.permute_array(id);
                        }
                    }
                }
                Vec::new()
            }
            "table.sort" | "sort" => {
                if let Some(table) = args.first() {
                    for &id in table.objects.iter() {
                        let element = state.permute_array(id);
                        if args.len() == 1
                            && let Some(element) = element
                        {
                            self.check_operation(&element, location, name);
                        }
                    }
                }
                Vec::new()
            }
            "setmetatable" => {
                let mut unknown = self.boundary(location, "unknown metatable");
                if let Some(table) = args.first() {
                    for &id in table.objects.iter() {
                        state.opaque_objects.insert(id, unknown.clone());
                    }
                    unknown.objects.clone_from(&table.objects);
                }
                vec![unknown]
            }
            "CreateFrame" => {
                let widget = literal(0).and_then(widgets::canonical_widget);
                let template = literal(3);
                let protected = template.is_some_and(|template| {
                    template.split(',').map(str::trim).any(|base| {
                        widgets::is_protected_template(base)
                            || self.protected_templates.contains(base)
                    })
                });
                let info = ObjectInfo { widget, protected };
                let value = self.site_widget_object(location.byte.unwrap_or(location.line), info);
                if let Some(global) = literal(1) {
                    state.set_global(global.into(), value.clone());
                }
                vec![value]
            }
            "CreateFromMixins" | "Mixin" => self.mix(name, args, state, location),
            "pcall" => {
                if let Some(fn_id) = args.first().and_then(|v| v.callable) {
                    let mut out = vec![Abstract::default()];
                    out.extend(self.run_function(fn_id, args[1..].to_vec(), location, state));
                    out
                } else {
                    self.dynamic_call(state, location, name, args)
                }
            }
            "loadstring" | "load" | "getmetatable" | "setfenv" | "getfenv" | "rawset"
            | "rawget" | "xpcall" => self.dynamic_call(state, location, name, args),
            "select" if literal(0) == Some("#") => vec![Abstract::default()],
            "select" => {
                let values = args.get(1..).unwrap_or_default();
                let offset = args.first().and_then(|v| v.integer).and_then(|n| {
                    if n > 0 {
                        usize::try_from(n - 1).ok()
                    } else if n < 0 && !values.last().is_some_and(|v| v.open_tail) {
                        values.len().checked_sub(n.unsigned_abs() as usize)
                    } else {
                        None
                    }
                });
                if let Some(i) = offset {
                    if i < values.len() {
                        values[i..].to_vec()
                    } else {
                        values
                            .last()
                            .filter(|v| v.open_tail)
                            .cloned()
                            .into_iter()
                            .collect()
                    }
                } else {
                    let mut suffix = None::<Abstract>;
                    let mut result: Vec<_> = values
                        .iter()
                        .rev()
                        .map(|v| {
                            let joined = suffix
                                .take()
                                .map_or_else(|| v.clone(), |later| v.clone().join(later));
                            suffix = Some(joined.clone());
                            joined
                        })
                        .collect();
                    result.reverse();
                    result
                }
            }
            "ipairs" | "pairs" => vec![
                Abstract::default(),
                args.first().cloned().unwrap_or_default(),
                Abstract::default(),
            ],
            "next" => vec![
                Abstract::default(),
                args.first()
                    .and_then(|v| state.field(v, &FieldKey::Any))
                    .unwrap_or_else(Abstract::nil),
            ],
            "unpack" | "table.unpack" | "table.concat" | "table.remove" | "tremove" => {
                self.sequence_call(name, args, state, location)
            }
            "tostringall" => args
                .iter()
                .map(|v| Abstract {
                    open_tail: v.open_tail,
                    ..self.derived_value(std::slice::from_ref(v), location, name)
                })
                .collect(),
            "string.find" | "string.match" | "string.gsub" | "string.gmatch" | "string.split"
            | "strfind" | "strmatch" | "gsub" | "gmatch" | "strsplit" => {
                vec![self.derived_value(args, location, &format!("{name} result")); 4]
            }
            "tostring" | "tonumber" | "string.format" | "format" | "string.lower"
            | "string.upper" | "string.sub" | "string.rep" | "string.reverse" | "string.len"
            | "string.byte" | "string.char" | "string.trim" | "string.join" | "string.utf8len"
            | "strlower" | "strupper" | "strsub" | "strlen" | "strlenutf8" | "strtrim"
            | "strjoin" | "strconcat" | "strrep" | "strrev" | "strbyte" | "strchar"
            | "math.floor" | "math.ceil" | "math.abs" | "math.max" | "math.min" | "math.sqrt"
            | "math.fmod" | "math.modf" | "floor" | "ceil" | "abs" | "max" | "min" | "sqrt"
            | "mod" => {
                vec![self.derived_value(args, location, &format!("{name} result"))]
            }
            "GetTime" | "debugprofilestop" | "type" => {
                vec![Abstract::default()]
            }
            "print" | "error" | "wipe" | "table.wipe" | "rawequal" | "collectgarbage"
            | "hooksecurefunc" | "geterrorhandler" => Vec::new(),
            _ => return None,
        };
        Some(results)
    }

    fn sequence_call(
        &mut self,
        name: &str,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
    ) -> Vec<Abstract> {
        let Some(table) = args.first() else {
            return Vec::new();
        };
        let mut last = 0i64;
        let mut borders = BTreeSet::new();
        let mut open = table.objects.is_empty();
        let mut elements = Vec::new();
        for &id in table.objects.iter() {
            for ((_, key), value) in state.fields.object_fields(id) {
                match key {
                    FieldKey::Integer(n) => {
                        last = last.max(*n);
                        // Lua's sequence length can end at any hole. Different possible
                        // tables can also have different final slots.
                        if *n > 0
                            && n.checked_add(1)
                                .and_then(|i| state.fields.get((id, FieldKey::Integer(i))))
                                .is_none_or(|next| next.truthy != Some(true))
                        {
                            borders.insert(*n);
                        }
                    }
                    FieldKey::Any | FieldKey::ArrayElement => open = true,
                    FieldKey::Name(_) => continue,
                }
                elements.push(value.clone());
            }
            if let Some(value) = state.opaque_objects.get(id) {
                elements.push(value.clone());
                open = true;
            }
        }
        let element = elements
            .into_iter()
            .reduce(Abstract::join)
            .unwrap_or_else(Abstract::nil)
            .join_state(table);
        if name == "table.concat" {
            return vec![self.derived_value(&[element], location, name)];
        }
        let at = |i| {
            state
                .field(table, &FieldKey::Integer(i))
                .unwrap_or_else(Abstract::nil)
                .join_state(table)
        };
        if matches!(name, "table.remove" | "tremove") {
            let position = args.get(1).and_then(|v| v.integer).or_else(|| {
                (args.len() == 1 && !open && borders.len() == 1).then(|| *borders.first().unwrap())
            });
            let removed = if let Some(i) = position {
                at(i)
            } else if args.len() == 1 && !open {
                borders
                    .into_iter()
                    .map(at)
                    .reduce(Abstract::join)
                    .unwrap_or_else(Abstract::nil)
            } else {
                element
            };
            // Removing a non-final item shifts each following element down a slot.
            for &id in table.objects.iter() {
                let fields: BTreeSet<_> = state
                    .fields
                    .object_fields(id)
                    .filter_map(|((_, key), _)| match key {
                        FieldKey::Integer(i) => Some(*i),
                        _ => None,
                    })
                    .flat_map(|i| [Some(i), i.checked_sub(1)].into_iter().flatten())
                    .filter(|i| *i >= position.unwrap_or(1))
                    .collect();
                for i in fields {
                    let next = i
                        .checked_add(1)
                        .and_then(|j| state.object_field(id, &FieldKey::Integer(j)))
                        .unwrap_or_else(Abstract::nil);
                    state.write_field(
                        id,
                        FieldKey::Integer(i),
                        next,
                        position.is_none() || table.objects.len() > 1 || table.objects.is_summary(),
                    );
                }
            }
            return vec![self.step_value(removed, location, name)];
        }
        let start = args.get(1).map_or(Some(1), |v| v.integer);
        let end = args.get(2).map_or((!open).then_some(last), |v| v.integer);
        match (start, end) {
            (Some(first), Some(last))
                if last.saturating_sub(first) < self.remaining_steps() as i64 =>
            {
                (first..=last).map(at).collect()
            }
            _ => vec![self.step_value(element, location, name).repeated()],
        }
    }

    fn method_call(
        &mut self,
        owner: &str,
        method: &str,
        receiver_value: &Abstract,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
    ) -> Vec<Abstract> {
        let receiver = receiver_value.sole_object();
        if matches!(
            method,
            "RegisterEvent" | "RegisterUnitEvent" | "SetScript" | "HookScript"
        ) {
            let receiver = receiver.unwrap_or_else(|| {
                if owner == "<receiver>" {
                    return self.object();
                }
                let key = (self.unit, owner.to_owned());
                if let Some(&id) = self.unresolved_frames.get(&key) {
                    return id;
                }
                let id = self.object();
                self.unresolved_frames.insert(key, id);
                id
            });
            let first = args.first().and_then(Abstract::string);
            match method {
                "SetScript" | "HookScript" => {
                    if let (Some(script), Some(id)) = (first, args.get(1).and_then(|v| v.callable))
                    {
                        self.handlers.push(Handler {
                            receiver: Some(receiver),
                            id,
                            event: script == "OnEvent",
                        });
                    } else {
                        self.boundary(location, "unresolved script handler");
                    }
                }
                _ => {
                    if let Some(event) = first {
                        self.registrations
                            .entry(receiver)
                            .or_default()
                            .insert(event.into());
                    } else {
                        self.dynamic_registrations.insert(receiver);
                        self.boundary(location, "dynamic event registration");
                    }
                }
            }
            return Vec::new();
        }
        let mut info = receiver
            .and_then(|id| self.objects.get(&id))
            .copied()
            .unwrap_or_default();
        info.protected |= receiver_value.protected;
        let record = info.widget.and_then(|widget| {
            let methods = self.methods.entry(widget).or_default();
            if let Some(&record) = methods.get(method) {
                return record;
            }
            let record = widgets::resolve_method(widget, method, |q| {
                self.calls.get(q).is_some_and(Option::is_some)
            })
            .and_then(|q| self.calls.get(q.as_str()).copied().flatten());
            methods.insert(method.into(), record);
            record
        });
        if info.protected
            && builtins::PROTECTED_FRAME_METHODS.contains(&method)
            && record.is_none_or(|r| !active(&r.security, "IsProtectedFunction"))
        {
            self.combat_check(
                state,
                location,
                &format!("{owner}.{method} on a protected frame"),
            );
        }
        let result =
            record.map(|r| self.api_call(r, args, state, location, receiver.map(|id| (id, info))));
        self.creation_result(method, args, info.protected, location)
            .or(result)
            .unwrap_or_else(|| {
                let inputs = std::iter::once(receiver_value).chain(args);
                self.dynamic_call(state, location, &format!("{owner}:{method}"), inputs)
            })
    }

    /// Objects returned by widget factory methods.
    fn creation_result(
        &mut self,
        method: &str,
        args: &[Abstract],
        protected: bool,
        location: &Location,
    ) -> Option<Vec<Abstract>> {
        let widget = match widgets::factory_widget(method)? {
            "Animation" => args
                .first()
                .and_then(Abstract::string)
                .and_then(widgets::canonical_widget)
                .unwrap_or("Animation"),
            widget => widget,
        };
        let info = ObjectInfo {
            widget: Some(widget),
            protected: protected
                && matches!(widget, "FontString" | "Texture" | "Line" | "MaskTexture"),
        };
        let offset = location.byte.unwrap_or(location.line);
        Some(vec![self.site_widget_object(offset, info)])
    }

    fn mix(
        &mut self,
        name: &str,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
    ) -> Vec<Abstract> {
        let (target, sources) = if name == "Mixin" {
            let Some((target, sources)) = args.split_first() else {
                return Vec::new();
            };
            (target.clone(), sources)
        } else {
            let offset = location.byte.unwrap_or(location.line);
            (
                Abstract::object(self.site_object(offset, 0x3000_0000)),
                args,
            )
        };
        if target.objects.is_empty() {
            return self.dynamic_call(state, location, name, args);
        }
        for source in sources {
            let snapshot = state.fields.clone();
            for &object in target.objects.iter() {
                if (source.objects.is_empty() && source.state != ValueState::Clean)
                    || source.objects.is_summary()
                {
                    let unknown = self.boundary(location, "unresolved mixin source");
                    state.opaque_objects.insert(object, unknown);
                }
                for &source_id in source.objects.iter() {
                    let weak = target.objects.len() > 1
                        || target.objects.is_summary()
                        || source.objects.len() > 1
                        || source.objects.is_summary();
                    for ((_, field), value) in snapshot.object_fields(source_id) {
                        let mixed = self.step_value(value.clone(), location, "mix in field");
                        state.write_field(object, field.clone(), mixed, weak);
                    }
                    if let Some(opaque) = state.opaque_objects.get(source_id).cloned() {
                        state.write_field(object, FieldKey::Any, opaque, true);
                    }
                }
            }
        }
        vec![target]
    }

    fn dynamic_call<'v>(
        &mut self,
        state: &mut State,
        location: &Location,
        name: &str,
        args: impl IntoIterator<Item = &'v Abstract>,
    ) -> Vec<Abstract> {
        let detail = format!("dynamic or unmodeled call {name}");
        let boundary = self.boundary(location, &detail);
        let mut origin = None;
        for arg in args {
            if origin.is_none() && arg.state != ValueState::Clean {
                origin = Some(arg);
            }
            for &id in arg.objects.iter() {
                if !self.objects.contains_key(&id) {
                    state.opaque_objects.insert(id, boundary.clone());
                }
            }
        }
        let value = match origin {
            Some(origin) => self.step_value(
                Abstract {
                    state: ValueState::Unknown,
                    chain: origin.chain.clone(),
                    omitted_steps: origin.omitted_steps,
                    ..Abstract::default()
                },
                location,
                &detail,
            ),
            None => boundary,
        };
        vec![value.repeated()]
    }

    fn combat_check(&mut self, state: &State, location: &Location, subject: &str) {
        if state.combat_possible {
            self.finding(
                location,
                FindingKind::Combat,
                &format!("{subject} without a combat guard"),
                &Abstract::default(),
            );
        }
    }

    fn api_call(
        &mut self,
        record: &ApiRecord,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
        receiver: Option<(usize, ObjectInfo)>,
    ) -> Vec<Abstract> {
        let mut expanded;
        let args =
            if args.len() < record.arguments.len() && args.last().is_some_and(|v| v.open_tail) {
                expanded = args.to_vec();
                adjust_values(&mut expanded, record.arguments.len());
                expanded.as_slice()
            } else {
                args
            };
        let restricted = restricted_arguments(record, args.len());
        for (i, (arg, restricted)) in args.iter().zip(restricted).enumerate() {
            if restricted && arg.state != ValueState::Clean {
                let label = format!("{} argument {}", record.name, i + 1);
                self.finding(location, FindingKind::SecretArgument, &label, arg);
            }
        }
        if active(&record.security, "IsProtectedFunction") {
            let method = record
                .namespace
                .as_deref()
                .is_some_and(|ns| self.object_types.contains(ns));
            if !method {
                self.combat_check(state, location, &record.name);
            } else if receiver.is_some_and(|(_, info)| info.protected) {
                self.combat_check(
                    state,
                    location,
                    &format!("{} on a protected frame", record.name),
                );
            }
        }
        if let Some((id, _)) = receiver
            && record.security.contains_key("SecretArgumentsAddAspect")
            && args.iter().any(|arg| arg.state == ValueState::Secret)
        {
            let aspects = self.aspects.entry(id).or_default();
            aspects.extend(
                aspect_names(&record.security["SecretArgumentsAddAspect"]).map(str::to_owned),
            );
        }
        let base = self.return_origin(record, args, receiver.map(|(id, _)| id), location);
        if record.returns.is_empty() {
            return (base.state != ValueState::Clean)
                .then(|| self.step_value(base, location, &format!("{} secret return", record.name)))
                .into_iter()
                .collect();
        }
        let never = active(&record.security, "ReturnsNeverSecret");
        let has_predicate = game_predicates(record).next().is_some();
        record
            .returns
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                let conditional = active(&slot.security, "ConditionalSecretContents")
                    || active(&slot.security, "ConditionalSecret");
                let label = format!("{} return {}", record.name, i + 1);
                let value = if never || active(&slot.security, "NeverSecret") {
                    Abstract::default()
                } else if active(&slot.security, "SecretValue") || (conditional && !has_predicate) {
                    secret(location, &label)
                } else {
                    self.step_value(base.clone(), location, &label)
                };
                self.slot_value(slot, value, state, location, 0)
            })
            .collect()
    }

    fn is_object_type(&self, ty: &str) -> bool {
        self.object_types.contains(ty)
            || self.object_types.contains(format!("{ty}API").as_str())
            || (ty.starts_with("Lua") && ty.ends_with("Object"))
            || widgets::canonical_widget(ty).is_some()
            || ty.ends_with("ScriptObject")
    }

    fn slot_value(
        &mut self,
        slot: &ApiSlot,
        value: Abstract,
        state: &mut State,
        location: &Location,
        depth: usize,
    ) -> Abstract {
        let inner = slot
            .inner_type
            .as_deref()
            .filter(|_| slot.lua_type == "table");
        let ty = inner.unwrap_or(&slot.lua_type);
        let item = if let Some(&record) = self.structs.get(ty) {
            if depth >= MAX_STRUCT_DEPTH {
                self.limited = true;
                return value;
            }
            let site_key = location.byte.unwrap_or(location.line);
            let id = self.site_object(site_key, depth | 0x7000_0000);
            for field in &record.fields {
                let field_value = if active(&field.security, "NeverSecret") {
                    Abstract::default()
                } else if active(&field.security, "SecretValue")
                    || active(&field.security, "ConditionalSecret")
                {
                    secret(location, &format!("{ty}.{} secret field", field.name))
                } else {
                    self.step_value(
                        value.clone(),
                        location,
                        &format!("field {ty}.{}", field.name),
                    )
                };
                let field_value = self.slot_value(field, field_value, state, location, depth + 1);
                state
                    .fields
                    .insert((id, field.name.as_str().into()), field_value);
            }
            Abstract::object(id)
        } else if self.is_object_type(ty) {
            Abstract::default()
        } else {
            value
        };
        if inner.is_some() {
            let site_key = location.byte.unwrap_or(location.line);
            let id = self.site_object(site_key, depth | 0x7100_0000);
            state.fields.insert((id, FieldKey::ArrayElement), item);
            Abstract::object(id)
        } else {
            item
        }
    }

    fn return_origin(
        &mut self,
        record: &ApiRecord,
        args: &[Abstract],
        receiver: Option<usize>,
        location: &Location,
    ) -> Abstract {
        let security = &record.security;
        if active(security, "ReturnsNeverSecret") {
            return Abstract::default();
        }
        let unit_indices: Vec<usize> = record
            .arguments
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.lua_type.starts_with("UnitToken"))
            .map(|(i, _)| i)
            .collect();
        let unit_literals: Option<Vec<&str>> = (!unit_indices.is_empty())
            .then(|| {
                unit_indices
                    .iter()
                    .map(|&i| args.get(i).and_then(Abstract::string))
                    .collect()
            })
            .flatten();
        let predicate_state = game_predicates(record)
            .map(|key| match unit_literals.as_deref() {
                Some(units) => units
                    .iter()
                    .map(|unit| {
                        let result = unit_predicate_secrecy(key, unit);
                        if result == ValueState::Unknown {
                            self.boundary(location, &format!("{}: {key} for {unit}", record.name));
                        }
                        result
                    })
                    .max()
                    .unwrap_or(ValueState::Secret),
                None => ValueState::Secret,
            })
            .max()
            .unwrap_or(ValueState::Clean);
        let held = receiver.and_then(|id| self.aspects.get(&id));
        let secret_aspect = security
            .get("SecretReturnsForAspect")
            .zip(held)
            .is_some_and(|(wanted, held)| {
                held.contains("*")
                    || aspect_names(wanted).any(|aspect| aspect == "*" || held.contains(aspect))
            });
        if active(security, "SecretReturns")
            || secret_aspect
            || predicate_state == ValueState::Secret
        {
            return Abstract {
                state: ValueState::Secret,
                ..Abstract::default()
            };
        }
        let input_dependent = active(security, "ConstSecretAccessor")
            || INPUT_DEPENDENT.iter().any(|key| active(security, key))
            || security
                .get("SecretArguments")
                .and_then(Value::as_str)
                .is_some_and(|mode| {
                    matches!(mode, "AllowedWhenTainted" | "Allowed" | "AllowedAlways")
                });
        if input_dependent
            && let Some(origin) = args
                .iter()
                .filter(|arg| arg.state != ValueState::Clean)
                .max_by_key(|arg| arg.state)
            && origin.state >= predicate_state
        {
            return origin.clone();
        }
        if predicate_state == ValueState::Unknown {
            return Abstract {
                state: ValueState::Unknown,
                ..Abstract::default()
            };
        }
        Abstract::default()
    }

    fn payload(&mut self, event: &str, location: &Location, state: &mut State) -> Vec<Abstract> {
        let Some(record) = self.events.get(event).copied().flatten() else {
            return vec![self.boundary(location, &format!("unknown event payload {event}")); 4];
        };
        let secret_event =
            active(&record.security, "SecretPayloads") || game_predicates(record).next().is_some();
        if record.payload.is_empty() && secret_event {
            return vec![secret(location, &format!("{event} secret payload")); 4];
        }
        let mut values = Vec::with_capacity(record.payload.len());
        for (i, slot) in record.payload.iter().enumerate() {
            let flagged = active(&slot.security, "ConditionalSecret")
                || active(&slot.security, "SecretValue");
            let unit_token = i == 0
                && slot.security.is_empty()
                && (slot.lua_type.starts_with("UnitToken")
                    || slot.name.eq_ignore_ascii_case("unitTarget")
                    || slot.name.eq_ignore_ascii_case("unit"));
            let secret_slot =
                (flagged || secret_event) && !unit_token && !active(&slot.security, "NeverSecret");
            let value = if secret_slot {
                secret(location, &format!("{event} payload {}", i + 1))
            } else {
                Abstract::default()
            };
            values.push(self.slot_value(slot, value, state, location, 0));
        }
        values
    }
}

/// Keys whose secrecy depends on the secrecy of the inputs rather than game state.
const INPUT_DEPENDENT: &[&str] = &[
    "SecretWhenAnchoringSecret",
    "SecretWhenCurveSecret",
    "SecretWhenNumericFormatterSecret",
    "SecretWhenLuaTableHasSecretKeys",
];

fn unit_predicate_secrecy(predicate: &str, token: &str) -> ValueState {
    let player = || token.eq_ignore_ascii_case("player");
    let player_or_pet = || player() || token.eq_ignore_ascii_case("pet");
    let controlled = || player_or_pet() || token.eq_ignore_ascii_case("vehicle");
    match predicate {
        "SecretWhenUnitIdentityRestricted"
        | "SecretWhenUnitNameIdentityRestricted"
        | "SecretWhenUnitHealthMaxRestricted"
        | "SecretWhenUnitPossessionRestricted"
            if controlled() =>
        {
            ValueState::Clean
        }
        "SecretWhenLossOfControlInfoRestricted" if player() => ValueState::Clean,
        "SecretWhenUnitSpellCastRestricted" if player_or_pet() => ValueState::Unknown,
        "SecretWhenUnitPowerMaxRestricted" if controlled() => ValueState::Unknown,
        _ => ValueState::Secret,
    }
}

struct Declaration {
    start: usize,
    visible_from: usize,
    target: Option<String>,
}

type BlockDeclarations = BTreeMap<String, Vec<Declaration>>;

fn block_declarations(block: &LuaBlock) -> BlockDeclarations {
    let mut declarations = BlockDeclarations::new();
    for stat in block.get_stats() {
        match stat {
            LuaStat::LocalStat(local) => {
                let start = syntax::start(&local);
                let visible_from = syntax::end(&local);
                let mut values = local.get_value_exprs();
                for name in local.get_local_name_list() {
                    let value = values.next();
                    let Some(token) = name.get_name_token() else {
                        continue;
                    };
                    let entries = declarations.entry(token.get_text().to_owned()).or_default();
                    let declaration = Declaration {
                        start,
                        visible_from,
                        target: value.and_then(|expr| syntax::path(&expr)),
                    };
                    // In Lua, a repeated name in one `local` declaration binds its last initializer.
                    if let Some(last) = entries.last_mut().filter(|entry| entry.start == start) {
                        *last = declaration;
                    } else {
                        entries.push(declaration);
                    }
                }
            }
            LuaStat::LocalFuncStat(func) => {
                if let Some(token) = func.get_local_name().and_then(|name| name.get_name_token()) {
                    let start = syntax::start(&func);
                    declarations
                        .entry(token.get_text().to_owned())
                        .or_default()
                        .push(Declaration {
                            start,
                            visible_from: start,
                            target: None,
                        });
                }
            }
            _ => {}
        }
    }
    declarations
}

fn resolve_captured_path(
    call: &LuaCallExpr,
    body: &LuaBlock,
    mut current_path: String,
    declarations: &mut BTreeMap<(usize, usize), BlockDeclarations>,
) -> Option<String> {
    let mut search_before = syntax::start(call);
    let body_syntax = body.syntax();
    let ancestors: Vec<_> = call
        .syntax()
        .ancestors()
        .take_while(|node| node != body_syntax)
        .chain(std::iter::once(body_syntax.clone()))
        .collect();
    for _ in 0..8 {
        let (root, suffix) = current_path
            .split_once('.')
            .map_or((current_path.as_str(), None), |(root, tail)| {
                (root, Some(tail))
            });
        let mut aliased = None;
        for ancestor in &ancestors {
            if let Some(block) = LuaBlock::cast(ancestor.clone()) {
                let scope = declarations
                    .entry((syntax::start(&block), syntax::end(&block)))
                    .or_insert_with(|| block_declarations(&block));
                if let Some(entries) = scope.get(root) {
                    let visible =
                        entries.partition_point(|entry| entry.visible_from <= search_before);
                    if let Some(entry) = entries[..visible].last() {
                        aliased = Some((entry.target.clone()?, entry.start));
                    }
                }
            }
            if aliased.is_some() || ancestor == body_syntax {
                break;
            }
            if let Some(closure) = LuaClosureExpr::cast(ancestor.clone())
                && closure
                    .get_params_list()
                    .into_iter()
                    .flat_map(|list| list.get_params())
                    .filter_map(|param| param.get_name_token())
                    .any(|token| token.get_text() == root)
            {
                return None;
            }
            if root == "self"
                && let Some(func_stat) = LuaFuncStat::cast(ancestor.clone())
                && syntax::is_method(&func_stat)
            {
                return None;
            }
            if let Some(for_stat) = LuaForStat::cast(ancestor.clone())
                && for_stat
                    .get_var_name()
                    .is_some_and(|token| token.get_text() == root)
            {
                return None;
            }
            if let Some(for_range) = LuaForRangeStat::cast(ancestor.clone())
                && for_range
                    .get_var_name_list()
                    .any(|token| token.get_text() == root)
            {
                return None;
            }
        }
        if let Some((target, next_before)) = aliased {
            current_path = match suffix {
                Some(suffix) => format!("{target}.{suffix}"),
                None => target,
            };
            search_before = next_before;
            continue;
        }
        return Some(current_path);
    }
    None
}

/// Which argument positions reject a secret from tainted addon code.
fn restricted_arguments(record: &ApiRecord, count: usize) -> impl Iterator<Item = bool> {
    let mode = record
        .security
        .get("SecretArguments")
        .and_then(Value::as_str);
    let all = matches!(mode, Some("NotAllowed" | "AllowedWhenUntainted"))
        || active(&record.security, "IsPreventingSecretValues");
    let slots = &record.arguments;
    let repeats = |slot: &ApiSlot| slot.security.contains_key("StrideIndex") || slot.name == "...";
    let stride = slots.iter().position(repeats);
    let width = if slots.last().is_none_or(repeats) {
        count
    } else {
        count.min(slots.len())
    };
    (0..width).map(move |i| {
        let index = match stride {
            Some(start) if i >= start => start + (i - start) % (slots.len() - start),
            _ => i,
        };
        all || slots
            .get(index)
            .is_some_and(|s| active(&s.security, "NeverSecret"))
    })
}

fn aspect_names(value: &Value) -> impl Iterator<Item = &str> {
    let items: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) => map.values().collect(),
        other => vec![other],
    };
    items.into_iter().map(|item| item.as_str().unwrap_or("*"))
}

fn active(security: &BTreeMap<String, Value>, key: &str) -> bool {
    security
        .get(key)
        .is_some_and(|value| value != &Value::Bool(false))
}

fn game_predicates(record: &ApiRecord) -> impl Iterator<Item = &str> {
    record.security.iter().filter_map(|(key, value)| {
        (value != &Value::Bool(false)
            && (key.starts_with("SecretWhen") || key.starts_with("SecretIn"))
            && !INPUT_DEPENDENT.contains(&key.as_str()))
        .then_some(key.as_str())
    })
}

fn secret(location: &Location, label: &str) -> Abstract {
    Abstract {
        state: ValueState::Secret,
        ..Abstract::default()
    }
    .step_with(location, label, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joining_wide_tables_preserves_field_order_and_one_sided_nil() {
        let mut narrow = Heap::default();
        narrow.insert((1, FieldKey::Integer(0)), Abstract::object(1));
        let mut wide = narrow.clone();
        for i in 0..1024 {
            wide.insert((1, FieldKey::Integer(i)), Abstract::object(2));
        }
        narrow.remove((1, FieldKey::Integer(0)));
        narrow.insert((1, FieldKey::Integer(7)), Abstract::object(3));

        for (mut left, right) in [(wide.clone(), narrow.clone()), (narrow, wide)] {
            left.merge(right);
            let mut fields = left.object_fields(1);
            for i in 0..1024 {
                let ((_, key), value) = fields.next().unwrap();
                assert_eq!(key, &FieldKey::Integer(i));
                if i == 7 {
                    assert_eq!(&*value.objects, &[2, 3]);
                    assert_eq!(value.truthy, Some(true));
                } else {
                    assert_eq!(&*value.objects, &[2]);
                    assert_eq!(value.truthy, None);
                }
            }
            assert!(fields.next().is_none());

            let mut after = left.clone();
            after.insert((2, FieldKey::Any), Abstract::object(4));
            assert!(left.same_through(&after, 1));
            assert!(!left.same_through(&after, 2));
        }
    }

    #[test]
    fn predecoded_arithmetic_matches_ast_at_every_budget_boundary() {
        let units = [LuaUnit::file(
            "Budget.lua".into(),
            b"local x = 1\nx = x + 1\nx = x - 2\nx = x * 3\nreturn x".to_vec(),
        )];
        let programs = [Program::parse(&units[0].bytes)];
        let body = programs[0].body.as_ref().unwrap();
        let run = |remaining: usize| {
            let mut vm = Interpreter {
                units: &units,
                programs: &programs,
                steps: MAX_STEPS - remaining,
                ..Default::default()
            };
            let mut state = State::default();
            state.scopes.push();
            let values = vm.block(body, &mut state).finish(&mut state);
            (vm.steps, vm.limited, vm.findings, values)
        };
        let optimized: Vec<_> = (0..24).map(run).collect();
        for code in programs[0].blocks.borrow_mut().values_mut() {
            for instruction in Rc::get_mut(code).unwrap() {
                instruction.fast = None;
            }
        }
        let reference: Vec<_> = (0..24).map(run).collect();
        assert_eq!(optimized, reference);
    }

    #[test]
    fn persistent_radix_heap_branches_preserve_isolation_and_merge() {
        let mut original = Heap::<FieldKey, 1>::default();
        for i in 0..64 {
            original.insert((1, FieldKey::Integer(i)), Abstract::object(i as usize));
        }
        let mut a = original.clone();
        let mut b = original.clone();
        a.remove((1, FieldKey::Integer(7)));
        b.remove((1, FieldKey::Integer(7)));
        a.insert((1, FieldKey::Integer(12)), Abstract::nil());
        b.insert((3, FieldKey::ArrayElement), Abstract::object(2));
        // Original snapshot remains unaffected by branch mutations.
        assert_eq!(
            original.get((1, FieldKey::Integer(7))),
            Some(&Abstract::object(7))
        );
        assert_eq!(original.get((3, FieldKey::ArrayElement)), None);

        a.merge(b);
        assert_eq!(a.get((1, FieldKey::Integer(7))), None);
        assert_eq!(
            a.get((1, FieldKey::Integer(12))),
            Some(&Abstract::object(12).join(Abstract::nil()))
        );
        assert_eq!(
            a.get((3, FieldKey::ArrayElement)),
            Some(&Abstract::object(2).join(Abstract::nil()))
        );
    }

    #[test]
    fn deferred_registration_with_repeated_local_name_binds_last_initializer() {
        use crate::{analyzer::LuaUnit, api_doc::extract_api, encoding::Document};
        let doc = r#"
            APIDocumentation:AddDocumentationTable({
                Name = "Testing",
                Namespace = "C_Test",
                Functions = {
                    {
                        Type = "Function",
                        Name = "Sink",
                        SecretArguments = "AllowedWhenUntainted",
                        Arguments = { { Name = "value", Type = "string" } },
                    },
                },
                Events = {
                    {
                        Type = "Event",
                        Name = "PrivateEvent",
                        LiteralName = "PRIVATE_EVENT",
                        SecretPayloads = true,
                        Payload = { { Name = "secretValue", Type = "string" } },
                    },
                    {
                        Type = "Event",
                        Name = "SafeEvent",
                        LiteralName = "SAFE_EVENT",
                        Payload = { { Name = "plainValue", Type = "string" } },
                    },
                },
            })
        "#;
        let api = extract_api("Api.lua", &Document::new(doc.as_bytes().to_vec()));
        assert!(api.issues.is_empty(), "{:?}", api.issues);
        let source = r#"
            local A = CreateFrame("Frame")
            local B = CreateFrame("Frame")
            B:RegisterEvent("SAFE_EVENT")
            B:SetScript("OnEvent", function(_, _, payload)
                C_Test.Sink(payload)
            end)
            function RegisterLater()
                local receiver, receiver = A, B
                receiver:RegisterEvent("PRIVATE_EVENT")
            end
        "#;
        let units = vec![LuaUnit::file("Demo.lua".into(), source.as_bytes().to_vec())];
        let report = analyze_flow(&units, &api.records);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret),
            "expected secret finding on frame B, got {:?}",
            report.findings
        );
    }

    #[test]
    fn localized_secret_predicate_stored_guard_and_known_pcall_narrow_cleanly() {
        use crate::api_doc::extract_api;
        let doc = r#"
            APIDocumentation:AddDocumentationTable({
                Name = "Test",
                Type = "System",
                Namespace = "C_Test",
                Functions = {
                    {
                        Name = "Source",
                        Type = "Function",
                        SecretReturns = true,
                        Returns = { { Name = "secretVal", Type = "string" } },
                    },
                    {
                        Name = "Sink",
                        Type = "Function",
                        SecretArguments = "NotAllowed",
                        Arguments = { { Name = "value", Type = "string" } },
                    },
                },
            })
            APIDocumentation:AddDocumentationTable({
                Name = "Globals",
                Type = "System",
                Functions = {
                    {
                        Name = "issecretvalue",
                        Type = "Function",
                        Arguments = { { Name = "value", Type = "any" } },
                        Returns = { { Name = "isSecret", Type = "bool" } },
                    },
                    {
                        Name = "canaccessvalue",
                        Type = "Function",
                        Arguments = { { Name = "value", Type = "any" } },
                        Returns = { { Name = "canAccess", Type = "bool" } },
                    },
                },
            })
        "#;
        let api = extract_api("Api.lua", &Document::new(doc.as_bytes().to_vec()));
        assert!(api.issues.is_empty(), "{:?}", api.issues);

        let safe_source = r#"
            local issecretvalue = issecretvalue
            local canaccessvalue = canaccessvalue

            local function SafeLocalized()
                local x = C_Test.Source()
                if issecretvalue(x) then return end
                C_Test.Sink(x)
            end

            local function SafeStoredBool()
                local y = C_Test.Source()
                local s = issecretvalue(y)
                if s then return end
                C_Test.Sink(y)
            end

            local function SafeCanAccess()
                local z = C_Test.Source()
                local ok = canaccessvalue(z)
                if ok then
                    C_Test.Sink(z)
                end
            end

            local function SafePcall()
                local helper = function(v) return v end
                local ok, out = pcall(helper, "plain")
                if ok then
                    C_Test.Sink(out)
                end
            end

            SafeLocalized()
            SafeStoredBool()
            SafeCanAccess()
            SafePcall()
        "#;
        let units = vec![LuaUnit::file(
            "Safe.lua".into(),
            safe_source.as_bytes().to_vec(),
        )];
        let report = analyze_flow(&units, &api.records);
        assert!(
            report.findings.is_empty(),
            "localized/stored guards and known pcall should not produce false positives: {:?}",
            report.findings
        );

        // Contrast: unguarded flow MUST still produce a confirmed SecretArgument finding.
        let unsafe_source = r#"
            local issecretvalue = issecretvalue
            local x = C_Test.Source()
            C_Test.Sink(x)
        "#;
        let unsafe_units = vec![LuaUnit::file(
            "Unsafe.lua".into(),
            unsafe_source.as_bytes().to_vec(),
        )];
        let unsafe_report = analyze_flow(&unsafe_units, &api.records);
        assert!(
            unsafe_report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret),
            "unguarded secret flow must still be caught: {:?}",
            unsafe_report.findings
        );
    }

    #[test]
    fn radix_map_merge_and_same_through_match_reference_across_shift_growth() {
        let mut base = RadixMap::<Abstract>::default();
        for i in 0..300usize {
            base.insert(i, Abstract::object(i + 1));
        }
        let mut left = base.clone();
        let mut right = base.clone();
        // Cross shift boundaries (256 -> 4096) only on one side.
        left.insert(500, Abstract::object(501));
        left.insert(5000, Abstract::object(5001));
        right.insert(17, Abstract::object(999));
        right.remove(42);

        assert!(base.same_through(&left, 299, |_, old, new| old == Some(new)));
        assert!(!base.same_through(&left, 500, |_, old, new| old == Some(new)));
        assert!(!base.same_through(&right, 299, |_, old, new| old == Some(new)));

        left.merge(
            right,
            |l, r| *l = std::mem::take(l).join(r),
            |v| {
                if v.join_nil_changes() {
                    *v = std::mem::take(v).join(Abstract::nil());
                }
            },
        );
        assert_eq!(
            left.get(17),
            Some(&Abstract::object(18).join(Abstract::object(999)))
        );
        assert_eq!(
            left.get(42),
            Some(&Abstract::object(43).join(Abstract::nil()))
        );
        assert_eq!(
            left.get(500),
            Some(&Abstract::object(501).join(Abstract::nil()))
        );
        assert_eq!(
            left.get(5000),
            Some(&Abstract::object(5001).join(Abstract::nil()))
        );
        assert_eq!(left.get(100), Some(&Abstract::object(101)));
    }

    #[test]
    fn recursive_table_walk_bounds_object_ids_and_preserves_secret_writes() {
        use crate::api_doc::extract_api;
        let doc = r#"
            APIDocumentation:AddDocumentationTable({
                Name = "Test",
                Type = "System",
                Functions = {
                    { Name = "Source", Type = "Function", SecretReturns = true,
                      Returns = {{ Name = "v", Type = "string" }} },
                    { Name = "Sink", Type = "Function", SecretArguments = "NotAllowed",
                      Arguments = {{ Name = "v", Type = "string" }} },
                },
            })
        "#;
        let api = extract_api("Api.lua", &Document::new(doc.as_bytes().to_vec()));
        let mut lua = String::from("local root = {}\n");
        for i in 1..=40 {
            lua.push_str(&format!("root[{i}] = {{ child = {{ leaf = 'v{i}' }} }}\n"));
        }
        lua.push_str(
            r#"
            local function walk(t)
                for k, v in pairs(t) do
                    if type(v) == "table" then
                        walk(v)
                    else
                        t[k] = Source()
                        Sink(t[k])
                    end
                end
            end
            local f = CreateFrame("Frame")
            f:RegisterEvent("ADDON_LOADED")
            f:SetScript("OnEvent", function()
                walk(root)
            end)
            "#,
        );
        let t0 = std::time::Instant::now();
        let report = analyze_flow(
            &[LuaUnit::file("Walk.lua".into(), lua.into_bytes())],
            &api.records,
        );
        assert!(
            t0.elapsed().as_secs_f64() < 2.0,
            "recursive table walk took {:?}",
            t0.elapsed()
        );
        assert!(report.limited);
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret),
            "secret written through widened summary object must still reach Sink: {:?}",
            report.findings
        );
    }

    #[test]
    fn dispatch_factory_closures_keep_distinct_captures_in_same_pass() {
        use crate::api_doc::extract_api;
        let doc = r#"
            APIDocumentation:AddDocumentationTable({
                Name = "Test",
                Type = "System",
                Functions = {
                    { Name = "Source", Type = "Function", SecretReturns = true,
                      Returns = {{ Name = "v", Type = "string" }} },
                    { Name = "Sink", Type = "Function", SecretArguments = "NotAllowed",
                      Arguments = {{ Name = "v", Type = "string" }} },
                },
            })
        "#;
        let api = extract_api("Api.lua", &Document::new(doc.as_bytes().to_vec()));
        let lua = r#"
            local function makeGetter(x)
                return function() return x end
            end
            local f = CreateFrame("Frame")
            f:RegisterEvent("PLAYER_ENTERING_WORLD")
            f:SetScript("OnEvent", function()
                local g1 = makeGetter(Source())
                local g2 = makeGetter("safe")
                Sink(g1())
                Sink(g2())
            end)
        "#;
        let report = analyze_flow(
            &[LuaUnit::file("Factory.lua".into(), lua.as_bytes().to_vec())],
            &api.records,
        );
        let secret_lines: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::SecretArgument && f.state == ValueState::Secret)
            .map(|f| f.location.line)
            .collect();
        assert_eq!(
            secret_lines,
            vec![10],
            "g1 must keep Secret capture without being clobbered by g2: {:?}",
            report.findings
        );
    }
}
