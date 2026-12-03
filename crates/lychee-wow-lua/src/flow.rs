//! Bounded, path-sensitive abstract execution for secret values and combat restrictions.
//!
//! The model follows the 12.0 secret-value rules for tainted (addon) code:
//! secrets may be stored, passed to functions that accept them
//! (`SecretArguments = "AllowedWhenTainted"`), concatenated and formatted (the result
//! stays secret). Boolean tests, comparisons, arithmetic, length and indexing on a
//! secret, and secrets passed to `NotAllowed`/`AllowedWhenUntainted` functions are
//! errors. Protected frames reject layout and attribute changes during combat.
use std::{
    collections::{BTreeMap, BTreeSet},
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
        match self.kind {
            FindingKind::Combat => true,
            FindingKind::SecretArgument | FindingKind::SecretOperation => {
                self.state == ValueState::Secret
            }
            FindingKind::Boundary => false,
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

const MAX_STEPS: usize = 60_000;
const MAX_CALL_DEPTH: usize = 24;
const MAX_CHAIN: usize = 32;
const MAX_EVENT_RUNS: usize = 12;
const GLOBAL_TABLE: usize = 0;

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

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Abstract {
    state: ValueState,
    truthy: Option<bool>,
    objects: BTreeSet<usize>,
    integer: Option<i64>,
    open_tail: bool,
    callable: Option<usize>,
    literal: Option<String>,
    native: Option<String>,
    event_parameter: bool,
    protected: bool,
    chain: Vec<FlowStep>,
    omitted_steps: usize,
}

impl Abstract {
    fn string(&self) -> Option<&str> {
        self.literal
            .as_deref()
            .filter(|_| self.state == ValueState::Clean)
    }

    fn step(mut self, location: &Location, detail: &str) -> Self {
        if self.state != ValueState::Clean {
            if self.chain.len() == MAX_CHAIN {
                self.chain.remove(1);
                self.omitted_steps += 1;
            }
            self.chain.push(FlowStep {
                location: location.clone(),
                detail: detail.into(),
            });
        }
        self
    }

    fn join(mut self, other: Self) -> Self {
        self.protected |= other.protected;
        self.event_parameter &= other.event_parameter;
        if self.native != other.native {
            self.native = None;
        }
        if self.truthy != other.truthy {
            self.truthy = None;
        }
        self.objects.extend(&other.objects);
        if self.integer != other.integer {
            self.integer = None;
        }
        if self.callable != other.callable {
            self.callable = None;
        }
        if self.literal != other.literal {
            self.literal = None;
        }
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
            objects: [id].into(),
            truthy: Some(true),
            ..Self::default()
        }
    }

    fn sole_object(&self) -> Option<usize> {
        self.objects
            .first()
            .copied()
            .filter(|_| self.objects.len() == 1)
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
    fn derived(inputs: &[Self], location: &Location, detail: &str) -> Self {
        inputs
            .iter()
            .fold(Self::default(), |value, input| value.join_state(input))
            .step(location, detail)
    }
}

enum AssignmentTarget {
    Name(String),
    Field(BTreeSet<usize>, FieldKey),
    Unsupported,
}

type Scope = Rc<BTreeMap<String, usize>>;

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

    fn merge(left: &mut Rc<Self>, right: Rc<Self>, shift: u32) {
        if Rc::ptr_eq(left, &right) {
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

#[derive(Debug, Clone, Default)]
struct Heap<K>(Rc<BTreeMap<usize, Rc<Page<K>>>>);

impl<K: Ord + Clone + Hash> Heap<K> {
    fn get(&self, key: &(usize, K)) -> Option<&Abstract> {
        self.0.get(&(key.0 / OBJECTS_PER_PAGE))?.get(key)
    }
    fn insert(&mut self, key: (usize, K), value: Abstract) {
        let page = Rc::make_mut(&mut self.0)
            .entry(key.0 / OBJECTS_PER_PAGE)
            .or_default();
        let hash = if matches!(**page, Page::Branch(_)) {
            key_hash(&key)
        } else {
            0
        };
        Rc::make_mut(page).insert(key, value, hash, 0);
    }
    fn remove(&mut self, key: &(usize, K)) -> Option<Abstract> {
        let page = Rc::make_mut(&mut self.0).get_mut(&(key.0 / OBJECTS_PER_PAGE))?;
        Rc::make_mut(page).remove(key, key_hash(key))
    }
    fn same_through(&self, other: &Self, max_id: usize) -> bool {
        // The joined heap contains every old entry. Ignore callback-private allocations.
        other
            .0
            .range(..=max_id / OBJECTS_PER_PAGE)
            .all(|(id, page)| {
                Page::changed_leaves(page, self.0.get(id), &mut |entries| {
                    entries
                        .iter()
                        .take_while(|((object, _), _)| *object <= max_id)
                        .all(|(key, value)| self.get(key) == Some(value))
                })
            })
    }

    fn merge(&mut self, other: Self) {
        if Rc::ptr_eq(&self.0, &other.0) {
            return;
        }
        let pages = Rc::make_mut(&mut self.0);
        for (id, left) in pages.iter_mut() {
            if !other.0.contains_key(id) {
                Page::merge(left, Rc::default(), 0);
            }
        }
        for (id, right) in Rc::unwrap_or_clone(other.0) {
            Page::merge(pages.entry(id).or_default(), right, 0);
        }
    }
}
impl Heap<FieldKey> {
    fn object_fields(&self, id: usize) -> impl Iterator<Item = (&(usize, FieldKey), &Abstract)> {
        let mut fields = Vec::new();
        if let Some(page) = self.0.get(&(id / OBJECTS_PER_PAGE)) {
            Page::changed_leaves(page, None, &mut |entries| {
                fields.extend(
                    entries
                        .range((id, FieldKey::Any)..)
                        .take_while(|((object, _), _)| *object == id),
                );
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
    scopes: Vec<Scope>,
    locals: Heap<()>,
    fields: Heap<FieldKey>,
    opaque_objects: BTreeMap<usize, Abstract>,
    varargs: Vec<Abstract>,
    combat_possible: bool,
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

    fn lookup_in(&self, scopes: &[Scope], path: &str) -> Option<Abstract> {
        let mut parts = path.split('.');
        let root = parts.next()?;
        let mut value = scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(root))
            .and_then(|id| self.locals.get(&(*id, ())))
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
        self.fields
            .insert((GLOBAL_TABLE, FieldKey::Name(name)), value);
    }

    fn read(&self, name: &str) -> Option<Abstract> {
        self.binding(name)
            .and_then(|id| self.locals.get(&(id, ())))
            .cloned()
            .or_else(|| self.global(name))
    }

    fn object_field(&self, id: usize, key: &FieldKey) -> Option<Abstract> {
        let read = |key| self.fields.get(&(id, key)).cloned();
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
            .chain(self.opaque_objects.get(&id).cloned())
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
        let value = if weak || matches!(key, FieldKey::Any | FieldKey::ArrayElement) {
            self.fields
                .get(&(id, key.clone()))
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
                self.fields.get(&key).cloned()
            } else {
                self.fields.remove(&key)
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
            .chain(self.opaque_objects.get(&id))
            .cloned()
            .reduce(Abstract::join)?;
        // Each integer lookup joins its slot with ArrayElement, including new indices.
        self.fields
            .insert((id, FieldKey::ArrayElement), element.clone());
        Some(element)
    }

    fn binding(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
    }

    fn local(&mut self, id: usize, name: String, value: Abstract) {
        if let Some(scope) = self.scopes.last_mut() {
            Rc::make_mut(scope).insert(name, id);
            self.locals.insert((id, ()), value);
        }
    }

    fn assign(&mut self, name: String, value: Abstract) {
        if let Some(id) = self.binding(&name) {
            self.locals.insert((id, ()), value);
        } else {
            self.set_global(name, value);
        }
    }

    fn join(mut self, other: Self) -> Self {
        self.locals.merge(other.locals);
        self.fields.merge(other.fields);
        merge_values_map(&mut self.opaque_objects, other.opaque_objects);
        self.combat_possible |= other.combat_possible;
        self
    }

    /// Clear secrecy proven absent by an accessibility predicate on a table.
    fn declassify(&mut self, id: usize) {
        if self
            .opaque_objects
            .get(&id)
            .is_some_and(|v| v.state == ValueState::Secret)
        {
            self.opaque_objects.remove(&id);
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
    captured: Vec<Scope>,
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

/// Analyze modeled function calls and event callbacks without executing Lua.
pub fn analyze_flow_with(
    units: &[LuaUnit],
    api: &[ApiRecord],
    options: &FlowOptions,
) -> FlowReport {
    let docs: Vec<_> = units
        .iter()
        .map(|unit| Document::new(unit.bytes.clone()))
        .collect();
    let mut analysis = Interpreter {
        units,
        docs: &docs,
        ..Interpreter::default()
    };
    let documented: BTreeSet<_> = api.iter().map(|r| r.name.as_str()).collect();
    let extra = builtins::builtin_records_for_api(api);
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
        analysis.steps = 0;
        analysis.unit = index;
        state.scopes = vec![Scope::default()];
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
                analysis.functions.push(Function {
                    unit: index,
                    body: Some(block),
                    params,
                    variadic: true,
                    captured: Vec::new(),
                    location: source_location(&unit.path, &docs[index], &unit.inline_lines, 0),
                });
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
    analysis.dispatch(&mut state, 0);
    let report = FlowReport {
        findings: analysis.findings.into_values().collect(),
        limited: analysis.limited,
        unknown_count: 0,
    };
    if options.include_unknown {
        report
    } else {
        report.confirmed()
    }
}

struct Handler {
    receiver: Option<usize>,
    id: usize,
    event: bool,
}

type FindingKey = (FindingKind, Location, String, ValueState);

#[derive(Default)]
struct Interpreter<'a> {
    units: &'a [LuaUnit],
    docs: &'a [Document],
    calls: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    events: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    structs: BTreeMap<&'a str, &'a ApiRecord>,
    object_types: BTreeSet<&'a str>,
    protected_templates: BTreeSet<String>,
    objects: BTreeMap<usize, ObjectInfo>,
    aspects: BTreeMap<usize, BTreeSet<String>>,
    functions: Vec<Function>,
    registrations: BTreeMap<usize, BTreeSet<String>>,
    dynamic_registrations: BTreeSet<usize>,
    handlers: Vec<Handler>,
    unresolved_frames: BTreeMap<(usize, String), usize>,
    findings: BTreeMap<FindingKey, FlowFinding>,
    unit: usize,
    steps: usize,
    depth: usize,
    next_object: usize,
    limited: bool,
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
        let mut declarations = BTreeMap::new();
        for function in &self.functions {
            let Some(body) = &function.body else {
                continue;
            };
            for call in body.descendants::<LuaCallExpr>() {
                if !call.is_colon_call() {
                    continue;
                }
                let Some(LuaExpr::IndexExpr(index_expr)) = call.get_prefix_expr() else {
                    continue;
                };
                let Some(method) = index_expr.get_index_key().and_then(syntax::key_name) else {
                    continue;
                };
                if !matches!(method.as_str(), "RegisterEvent" | "RegisterUnitEvent") {
                    continue;
                }
                let Some(path) = index_expr.get_prefix_expr().and_then(|e| syntax::path(&e)) else {
                    continue;
                };
                let Some(resolved) =
                    resolve_captured_path(&call, body, function, path, &mut declarations)
                else {
                    continue;
                };
                let Some(receiver) = state
                    .lookup_in(&function.captured, &resolved)
                    .and_then(|v| v.sole_object())
                else {
                    continue;
                };
                let event = call
                    .get_args_list()
                    .and_then(|list| list.get_args().next())
                    .and_then(|expr| syntax::literal_string(&expr));
                if let Some(event) = event {
                    self.registrations
                        .entry(receiver)
                        .or_default()
                        .insert(event);
                } else {
                    self.dynamic_registrations.insert(receiver);
                }
            }
        }
    }

    fn dispatch(&mut self, shared: &mut State, depth: usize) {
        let share_step_budget = depth > 0;
        let handlers = std::mem::take(&mut self.handlers);
        let captured_cells = self.next_object;
        for pass in 0..MAX_EVENT_RUNS {
            let before = shared.clone();
            let existing_objects = self.next_object;
            for handler in &handlers {
                if depth >= MAX_CALL_DEPTH || (share_step_budget && self.steps >= MAX_STEPS) {
                    self.limited = true;
                    break;
                }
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
                    if !share_step_budget {
                        self.steps = 0;
                    }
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
                    if !self.handlers.is_empty() {
                        self.dispatch(&mut detached, depth + 1);
                    }
                    *shared = std::mem::take(shared).join(detached);
                }
            }
            if before.opaque_objects == shared.opaque_objects
                && before.locals.same_through(&shared.locals, captured_cells)
                && before.fields.same_through(&shared.fields, existing_objects)
            {
                break;
            }
            if pass + 1 == MAX_EVENT_RUNS || (share_step_budget && self.steps >= MAX_STEPS) {
                self.limited = true;
                break;
            }
        }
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
        match syntax::parse(self.docs[index].text()) {
            Ok(tree) => {
                if let Some(error) = tree.get_errors().first() {
                    self.limited = true;
                    let unit = &self.units[index];
                    let location = source_location(
                        &unit.path,
                        &self.docs[index],
                        &unit.inline_lines,
                        u32::from(error.range.start()) as usize,
                    );
                    self.boundary(&location, &format!("Lua syntax error: {}", error.message));
                }
                tree.get_chunk_node().get_block()
            }
            Err(offset) => {
                self.limited = true;
                let unit = &self.units[index];
                let location =
                    source_location(&unit.path, &self.docs[index], &unit.inline_lines, offset);
                self.boundary(&location, syntax::COMPLEXITY_LIMIT);
                None
            }
        }
    }

    fn location(&self, node: &impl LuaAstNode) -> Location {
        let unit = self.unit;
        let input = &self.units[unit];
        source_location(
            &input.path,
            &self.docs[unit],
            &input.inline_lines,
            syntax::start(node),
        )
    }

    fn object(&mut self) -> usize {
        self.next_object += 1;
        self.next_object
    }

    fn widget_object(&mut self, info: ObjectInfo) -> Abstract {
        let id = self.object();
        self.objects.insert(id, info);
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
        let mut chain = value.chain.clone();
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
        let value = Abstract {
            state: ValueState::Unknown,
            ..Abstract::default()
        }
        .step(location, detail);
        self.finding(location, FindingKind::Boundary, detail, &value);
        value
    }

    fn tick(&mut self, node: &impl LuaAstNode) -> bool {
        self.steps += 1;
        if self.steps <= MAX_STEPS {
            return true;
        }
        if self.steps == MAX_STEPS + 1 {
            self.boundary(&self.location(node), "flow step limit");
        }
        self.limited = true;
        false
    }

    fn block(&mut self, block: &LuaBlock, state: &mut State) -> Control {
        let mut result = Control::next();
        for stat in block.get_stats() {
            if !result.continues {
                break;
            }
            if !self.tick(&stat) {
                let location = self.location(&stat);
                self.boundary(&location, "remaining statements are unknown");
                break;
            }
            let location = self.location(&stat);
            let next = self.statement(stat, state, &location);
            result.continues = next.continues;
            result.merge_exits(next);
        }
        result
    }

    fn scoped(&mut self, block: Option<LuaBlock>, state: &mut State) -> Control {
        state.scopes.push(Scope::default());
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
                let mut values = self.values(local.get_value_exprs().collect(), state);
                adjust_values(&mut values, names.len());
                for (name, value) in names.into_iter().zip(values) {
                    let name = name.get_text();
                    let value = value.step(location, &format!("assign {name}"));
                    state.local(self.object(), name.into(), value);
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
                let mut values = self.values(exprs, state);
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
                    let name = name.get_text();
                    state.local(self.object(), name.into(), Abstract::default());
                    let value = self.function(closure, state, false);
                    state.assign(name.into(), value);
                }
            }
            LuaStat::FuncStat(function) => {
                if let (Some(target), Some(closure)) =
                    (function.get_func_name(), function.get_closure())
                {
                    let expression = target.to_expr();
                    let implicit_self = matches!(&expression, LuaExpr::IndexExpr(index) if
                        index.get_index_token().is_some_and(|token| token.get_text() == ":"));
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
                    .values(stat.get_expr_list().collect(), state)
                    .into_iter()
                    .map(|v| v.step(location, "return"))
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
                let values = self.values(exprs.to_vec(), state);
                return Abstract::derived(&values, location, "iterate");
            }
        };
        if iterated.objects.is_empty() {
            return iterated.step(location, "iterate");
        };
        state
            .field(&iterated, &FieldKey::Any)
            .unwrap_or_default()
            .step(location, "iterate")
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
        for pass in 0..2 {
            iteration.scopes.push(Scope::default());
            for (name, value) in &bindings {
                iteration.local(self.object(), name.clone(), value.clone());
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
            let mut result = block
                .as_ref()
                .map_or_else(Control::next, |b| self.block(b, &mut iteration));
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

    fn predicate_exists(&self, expr: &LuaExpr, state: &State) -> bool {
        match Test::parse(expr) {
            Test::Truth(e, true) => self.predicate_exists(&e, state),
            Test::Logical(a, b, true) => {
                self.predicate_exists(&a, state) && self.predicate_exists(&b, state)
            }
            _ => syntax::path(expr).is_some_and(|name| {
                self.calls.contains_key(name.as_str())
                    && state.read(&name).is_none()
                    && (ACCESS_WHEN_TRUE.contains(&name.as_str())
                        || ACCESS_WHEN_FALSE.contains(&name.as_str()))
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
                    self.calls.contains_key(name.as_str())
                        && state.read(&name).is_none()
                        && (ACCESS_WHEN_TRUE.contains(&name.as_str())
                            || ACCESS_WHEN_FALSE.contains(&name.as_str()))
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
                let LuaExpr::CallExpr(call) = condition else {
                    return;
                };
                let Some(callee) = call.get_prefix_expr().and_then(|expr| syntax::path(&expr))
                else {
                    return;
                };
                if state.read(&callee).is_some() {
                    return;
                }
                if callee == "InCombatLockdown" && !when_true {
                    state.combat_possible = false;
                    return;
                }
                let accessible = (ACCESS_WHEN_TRUE.contains(&callee.as_str()) && when_true)
                    || (ACCESS_WHEN_FALSE.contains(&callee.as_str()) && !when_true);
                if accessible && self.calls.contains_key(callee.as_str()) {
                    let args = syntax::args(call);
                    let variadic =
                        matches!(callee.as_str(), "hasanysecretvalues" | "canaccessallvalues");
                    if args.len() == 1 || variadic {
                        for arg in args.iter().rev() {
                            // Earlier arguments were sampled before this call could rebind them.
                            if self.may_change_bindings(arg, state) {
                                break;
                            }
                            self.declassify(
                                arg,
                                state,
                                matches!(callee.as_str(), "canaccesstable" | "issecrettable"),
                            );
                        }
                    }
                }
            }
        }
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
            AssignmentTarget::Field(ids, key) if ids.len() == 1 => {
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
        value.chain.clear();
        value.omitted_steps = 0;
        match target {
            AssignmentTarget::Name(name) => state.assign(name, value),
            AssignmentTarget::Field(ids, key) => {
                for id in ids {
                    state.write_field(id, key.clone(), value.clone(), false);
                }
            }
            AssignmentTarget::Unsupported => {}
        }
    }

    fn values(&mut self, items: Vec<LuaExpr>, state: &mut State) -> Vec<Abstract> {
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
            LuaExpr::LiteralExpr(lit) => match lit.get_literal() {
                Some(LuaLiteralToken::Dots(_)) => state
                    .varargs
                    .first()
                    .cloned()
                    .map(Abstract::scalar)
                    .unwrap_or_else(Abstract::nil),
                Some(LuaLiteralToken::Nil(_)) => Abstract::nil(),
                Some(LuaLiteralToken::Bool(token)) => Abstract {
                    truthy: Some(token.get_text() == "true"),
                    ..Abstract::default()
                },
                Some(LuaLiteralToken::Number(token)) => Abstract {
                    truthy: Some(true),
                    integer: match token.get_number_value() {
                        emmylua_parser::NumberResult::Int(n) => Some(n),
                        _ => None,
                    },
                    ..Abstract::default()
                },
                Some(LuaLiteralToken::String(token)) => Abstract {
                    truthy: Some(true),
                    literal: Some(token.get_value()),
                    ..Abstract::default()
                },
                _ => Abstract::default(),
            },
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
                if key == FieldKey::Any {
                    return field
                        .unwrap_or_default()
                        .join(self.boundary(&location, "dynamic table index"))
                        .join_state(&owner);
                }
                if let Some(field) = field {
                    return field.join_state(&owner).step(&location, "read table field");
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
                let id = self.object();
                let mut sequence = 0;
                let mut fields = table.get_fields().peekable();
                while let Some(field) = fields.next() {
                    let Some(expr) = field.get_value_expr() else {
                        continue;
                    };
                    if field.is_value_field() {
                        let values = if fields.peek().is_none() {
                            self.values(vec![expr], state)
                        } else {
                            vec![self.value(&expr, state)]
                        };
                        for value in values {
                            sequence += 1;
                            state.fields.insert(
                                (
                                    id,
                                    if value.open_tail {
                                        FieldKey::ArrayElement
                                    } else {
                                        FieldKey::Integer(sequence)
                                    },
                                ),
                                value.scalar().step(&location, "construct table field"),
                            );
                        }
                        continue;
                    }
                    let key = self.index_key(field.get_field_key(), state);
                    let value = self
                        .value(&expr, state)
                        .step(&location, "construct table field");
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
                        Abstract::derived(&[lhs.clone(), rhs.clone()], &location, "..");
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
        let value = Abstract {
            truthy,
            ..Abstract::default()
        }
        .join_state(&value);
        value.step(location, operator)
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
            value.step(location, &format!("assign {label}"))
        };
        match target {
            AssignmentTarget::Name(name) => state.assign(name, value),
            AssignmentTarget::Field(objects, key) => {
                if objects.is_empty() && value.state != ValueState::Clean {
                    self.boundary(location, "write through an unresolved object");
                }
                let weak = objects.len() > 1;
                for id in objects {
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
        self.functions.push(Function {
            unit: self.unit,
            body: closure.get_block(),
            location: self.location(&closure),
            params,
            variadic,
            captured: state.scopes.clone(),
        });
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
        if self.depth >= MAX_CALL_DEPTH {
            self.limited = true;
            let unknown = self.boundary(location, "call depth limit");
            return vec![unknown.repeated()];
        }
        let function = self.functions[index].clone();
        self.depth += 1;
        let previous_unit = std::mem::replace(&mut self.unit, function.unit);
        let previous_scopes = std::mem::replace(&mut state.scopes, function.captured);
        let previous_varargs = std::mem::take(&mut state.varargs);
        state.scopes.push(Scope::default());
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
        for (name, value) in function.params.into_iter().zip(args) {
            let value = value.step(location, &format!("pass parameter {name}"));
            state.local(self.object(), name, value);
        }
        if function.variadic {
            state.varargs = rest;
        }
        let result = function
            .body
            .map_or_else(Control::next, |body| self.block(&body, state));
        let values = result.finish(state);
        state.scopes = previous_scopes;
        state.varargs = previous_varargs;
        self.unit = previous_unit;
        self.depth -= 1;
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
        let prefix = call.get_prefix_expr();
        let path = prefix.as_ref().and_then(syntax::path);
        let member = match &prefix {
            Some(LuaExpr::IndexExpr(index)) if call.is_colon_call() => Some(index),
            _ => None,
        };
        let receiver = member
            .and_then(|index| index.get_prefix_expr())
            .map(|expr| self.value(&expr, state));
        let method = member
            .and_then(|index| index.get_index_key())
            .and_then(syntax::key_name);
        let target = match (&method, &receiver, &prefix) {
            (Some(method), Some(value), _) => state.field(value, &method.as_str().into()),
            (_, _, Some(expr)) => Some(self.value(expr, state)),
            _ => None,
        }
        .unwrap_or_default();
        let name = target
            .native
            .as_deref()
            .or(path.as_deref())
            .unwrap_or("<dynamic call>");
        let expressions = syntax::args(call);
        let explicit = name.rsplit_once('.').filter(|(owner, _)| {
            member.is_none()
                && expressions.first().and_then(syntax::path).as_deref() == Some(owner)
                && !self.calls.contains_key(name)
        });
        let mut args = self.values(expressions, state);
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
            return self.method_call(owner, &method, &receiver, &args, state, &location);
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
        if let Some(results) = self.builtin_call(name, &args, state, &location) {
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
                for &id in &table.objects {
                    state.write_field(id, FieldKey::ArrayElement, value.clone(), true);
                    if let [_, pos, _] = args {
                        if let Some(i) = pos
                            .integer
                            .filter(|i| *i > 0 && pos.state == ValueState::Clean)
                        {
                            state.insert_at(id, i, value, table.objects.len() > 1);
                        } else {
                            state.permute_array(id);
                        }
                    }
                }
                Vec::new()
            }
            "table.sort" | "sort" => {
                if let Some(table) = args.first() {
                    for &id in &table.objects {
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
                    for &id in &table.objects {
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
                let value = self.widget_object(info);
                if let Some(global) = literal(1) {
                    state.set_global(global.into(), value.clone());
                }
                vec![value]
            }
            "CreateFromMixins" | "Mixin" => self.mix(name, args, state, location),
            "loadstring" | "load" | "getmetatable" | "setfenv" | "getfenv" | "rawset"
            | "rawget" | "pcall" | "xpcall" => self.dynamic_call(state, location, name, args),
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
                    ..Abstract::derived(std::slice::from_ref(v), location, name)
                })
                .collect(),
            "string.find" | "string.match" | "string.gsub" | "string.gmatch" | "string.split"
            | "strfind" | "strmatch" | "gsub" | "gmatch" | "strsplit" => {
                vec![Abstract::derived(args, location, &format!("{name} result")); 4]
            }
            "tostring" | "tonumber" | "string.format" | "format" | "string.lower"
            | "string.upper" | "string.sub" | "string.rep" | "string.reverse" | "string.len"
            | "string.byte" | "string.char" | "string.trim" | "string.join" | "string.utf8len"
            | "strlower" | "strupper" | "strsub" | "strlen" | "strlenutf8" | "strtrim"
            | "strjoin" | "strconcat" | "strrep" | "strrev" | "strbyte" | "strchar"
            | "math.floor" | "math.ceil" | "math.abs" | "math.max" | "math.min" | "math.sqrt"
            | "math.fmod" | "math.modf" | "floor" | "ceil" | "abs" | "max" | "min" | "sqrt"
            | "mod" => {
                vec![Abstract::derived(args, location, &format!("{name} result"))]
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
        for &id in &table.objects {
            for ((_, key), value) in state.fields.object_fields(id) {
                match key {
                    FieldKey::Integer(n) => {
                        last = last.max(*n);
                        // Lua's sequence length can end at any hole. Different possible
                        // tables can also have different final slots.
                        if *n > 0
                            && n.checked_add(1)
                                .and_then(|i| state.fields.get(&(id, FieldKey::Integer(i))))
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
            if let Some(value) = state.opaque_objects.get(&id) {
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
            return vec![Abstract::derived(&[element], location, name)];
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
            for &id in &table.objects {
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
                        position.is_none() || table.objects.len() > 1,
                    );
                }
            }
            return vec![removed.step(location, name)];
        }
        let start = args.get(1).map_or(Some(1), |v| v.integer);
        let end = args.get(2).map_or((!open).then_some(last), |v| v.integer);
        match (start, end) {
            (Some(first), Some(last)) if last.saturating_sub(first) < MAX_STEPS as i64 => {
                (first..=last).map(at).collect()
            }
            _ => vec![element.step(location, name).repeated()],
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
            let qualified = widgets::resolve_method(widget, method, |q| {
                self.calls.get(q).is_some_and(Option::is_some)
            })?;
            self.calls.get(qualified.as_str()).copied().flatten()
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
        self.creation_result(method, args, info.protected)
            .or(result)
            .unwrap_or_else(|| {
                let inputs: Vec<_> = std::iter::once(receiver_value.clone())
                    .chain(args.iter().cloned())
                    .collect();
                self.dynamic_call(state, location, &format!("{owner}:{method}"), &inputs)
            })
    }

    /// Objects returned by widget factory methods.
    fn creation_result(
        &mut self,
        method: &str,
        args: &[Abstract],
        protected: bool,
    ) -> Option<Vec<Abstract>> {
        let widget = match method {
            "CreateFontString" => "FontString",
            "CreateTexture" => "Texture",
            "CreateMaskTexture" => "MaskTexture",
            "CreateLine" => "Line",
            "CreateAnimationGroup" => "AnimationGroup",
            "CreateControlPoint" => "ControlPoint",
            "CreateAnimation" => args
                .first()
                .and_then(Abstract::string)
                .and_then(widgets::canonical_widget)
                .unwrap_or("Animation"),
            _ => return None,
        };
        Some(vec![self.widget_object(ObjectInfo {
            widget: Some(widget),
            protected: protected
                && matches!(widget, "FontString" | "Texture" | "Line" | "MaskTexture"),
        })])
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
            (Abstract::object(self.object()), args)
        };
        if target.objects.is_empty() {
            return self.dynamic_call(state, location, name, args);
        }
        for source in sources {
            let snapshot = state.fields.clone();
            for &object in &target.objects {
                if source.objects.is_empty() && source.state != ValueState::Clean {
                    let unknown = self.boundary(location, "unresolved mixin source");
                    state.opaque_objects.insert(object, unknown);
                }
                for &source_id in &source.objects {
                    let weak = target.objects.len() > 1 || source.objects.len() > 1;
                    for ((_, field), value) in snapshot.object_fields(source_id) {
                        state.write_field(
                            object,
                            field.clone(),
                            value.clone().step(location, "mix in field"),
                            weak,
                        );
                    }
                    if let Some(opaque) = state.opaque_objects.get(&source_id).cloned() {
                        state.write_field(object, FieldKey::Any, opaque, true);
                    }
                }
            }
        }
        vec![target]
    }

    fn dynamic_call(
        &mut self,
        state: &mut State,
        location: &Location,
        name: &str,
        args: &[Abstract],
    ) -> Vec<Abstract> {
        let detail = format!("dynamic or unmodeled call {name}");
        let boundary = self.boundary(location, &detail);
        for id in args.iter().flat_map(|value| value.objects.iter().copied()) {
            if !self.objects.contains_key(&id) {
                state.opaque_objects.insert(id, boundary.clone());
            }
        }
        let value = match args.iter().find(|value| value.state != ValueState::Clean) {
            Some(origin) => Abstract {
                state: ValueState::Unknown,
                chain: origin.chain.clone(),
                omitted_steps: origin.omitted_steps,
                ..Abstract::default()
            }
            .step(location, &detail),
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
                .then(|| base.step(location, &format!("{} secret return", record.name)))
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
                    base.clone().step(location, &label)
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
            let id = self.object();
            for field in &record.fields {
                let field_value = if active(&field.security, "NeverSecret") {
                    Abstract::default()
                } else if active(&field.security, "SecretValue")
                    || active(&field.security, "ConditionalSecret")
                {
                    secret(location, &format!("{ty}.{} secret field", field.name))
                } else {
                    value
                        .clone()
                        .step(location, &format!("field {ty}.{}", field.name))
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
            let id = self.object();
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
    match predicate {
        "SecretWhenUnitIdentityRestricted"
        | "SecretWhenUnitNameIdentityRestricted"
        | "SecretWhenUnitHealthMaxRestricted"
        | "SecretWhenUnitPossessionRestricted"
            if token.eq_ignore_ascii_case("player")
                || token.eq_ignore_ascii_case("pet")
                || token.eq_ignore_ascii_case("vehicle") =>
        {
            ValueState::Clean
        }
        "SecretWhenLossOfControlInfoRestricted" if token.eq_ignore_ascii_case("player") => {
            ValueState::Clean
        }
        "SecretWhenUnitSpellCastRestricted"
            if token.eq_ignore_ascii_case("player") || token.eq_ignore_ascii_case("pet") =>
        {
            ValueState::Unknown
        }
        "SecretWhenUnitPowerMaxRestricted"
            if token.eq_ignore_ascii_case("player")
                || token.eq_ignore_ascii_case("pet")
                || token.eq_ignore_ascii_case("vehicle") =>
        {
            ValueState::Unknown
        }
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
    function: &Function,
    mut current_path: String,
    declarations: &mut BTreeMap<(usize, usize, usize), BlockDeclarations>,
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
        let (root, suffix) = match current_path.split_once('.') {
            Some((root, suffix)) => (root, Some(suffix)),
            None => (current_path.as_str(), None),
        };
        let mut aliased = None;
        for ancestor in &ancestors {
            if let Some(block) = LuaBlock::cast(ancestor.clone()) {
                let scope = declarations
                    .entry((function.unit, syntax::start(&block), syntax::end(&block)))
                    .or_insert_with(|| block_declarations(&block));
                if let Some(entries) = scope.get(root) {
                    let visible =
                        entries.partition_point(|entry| entry.visible_from <= search_before);
                    if let Some(entry) = entries[..visible].last() {
                        aliased = Some((entry.target.clone()?, entry.start));
                    }
                }
            }
            if aliased.is_some() {
                break;
            }
            if ancestor == body_syntax {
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
                && func_stat.get_func_name().is_some_and(|name| {
                    matches!(name.to_expr(), LuaExpr::IndexExpr(index) if index.get_index_token().is_some_and(|t| t.get_text() == ":"))
                })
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
        return (!function.params.iter().any(|param| param == root)).then_some(current_path);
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
    .step(location, label)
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
        narrow.remove(&(1, FieldKey::Integer(0)));
        narrow.insert((1, FieldKey::Integer(7)), Abstract::object(3));

        for (mut left, right) in [(wide.clone(), narrow.clone()), (narrow, wide)] {
            left.merge(right);
            let mut fields = left.object_fields(1);
            for i in 0..1024 {
                let ((_, key), value) = fields.next().unwrap();
                assert_eq!(key, &FieldKey::Integer(i));
                if i == 7 {
                    assert_eq!(value.objects, [2, 3].into());
                    assert_eq!(value.truthy, Some(true));
                } else {
                    assert_eq!(value.objects, [2].into());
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
}
