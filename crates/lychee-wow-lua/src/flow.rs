//! Bounded, path-sensitive abstract execution for secret values and combat restrictions.
//!
//! The model follows the 12.0 secret-value rules for tainted (addon) code:
//! secrets may be stored, passed to functions that accept them
//! (`SecretArguments = "AllowedWhenTainted"`), concatenated and formatted (the result
//! stays secret). Boolean tests, comparisons, arithmetic, length and indexing on a
//! secret, and secrets passed to `NotAllowed`/`AllowedWhenUntainted` functions are
//! errors. Protected frames reject layout and attribute changes during combat.
use std::collections::{BTreeMap, BTreeSet};

use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaBlock, LuaCallExpr, LuaClosureExpr, LuaExpr, LuaIndexKey,
    LuaLiteralToken, LuaStat,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    analyzer::{Location, LuaUnit, source_location},
    api_doc::{ApiKind, ApiRecord},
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
// Heap key for an arbitrary array element in a documented or growing sequence.
const ARRAY_ELEMENT: &str = "\0array-element";
const MAX_STRUCT_DEPTH: usize = 3;

/// Predicates whose true result proves the argument is accessible.
const ACCESS_WHEN_TRUE: &[&str] = &["canaccessvalue", "canaccesstable", "canaccessallvalues"];
/// Predicates whose false result proves the argument is accessible.
const ACCESS_WHEN_FALSE: &[&str] = &["issecretvalue", "issecrettable", "hasanysecretvalues"];

/// Lua and WoW helpers that accept secrets and return values derived from them.
const PROPAGATING: &[&str] = &[
    "tostring",
    "tonumber",
    "tostringall",
    "string.format",
    "format",
    "string.lower",
    "string.upper",
    "string.sub",
    "string.rep",
    "string.reverse",
    "string.len",
    "string.byte",
    "string.char",
    "string.trim",
    "string.join",
    "string.split",
    "string.find",
    "string.match",
    "string.gsub",
    "string.gmatch",
    "string.utf8len",
    "strlower",
    "strupper",
    "strsub",
    "strlen",
    "strlenutf8",
    "strtrim",
    "strsplit",
    "strjoin",
    "strconcat",
    "strrep",
    "strrev",
    "strbyte",
    "strchar",
    "strfind",
    "strmatch",
    "gsub",
    "gmatch",
    "math.floor",
    "math.ceil",
    "math.abs",
    "math.max",
    "math.min",
    "math.sqrt",
    "math.fmod",
    "math.modf",
    "floor",
    "ceil",
    "abs",
    "max",
    "min",
    "sqrt",
    "mod",
];

/// Helpers with no secret restriction and no effect on tracked tables.
const NEUTRAL: &[&str] = &[
    "print",
    "error",
    "type",
    "tinsert",
    "table.insert",
    "tremove",
    "table.remove",
    "wipe",
    "table.wipe",
    "sort",
    "table.sort",
    "rawequal",
    "collectgarbage",
    "GetTime",
    "debugprofilestop",
    "hooksecurefunc",
    "geterrorhandler",
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Abstract {
    state: ValueState,
    truthy: Option<bool>,
    object: Option<usize>,
    callable: Option<usize>,
    literal: Option<String>,
    native: Option<String>,
    event_parameter: bool,
    protected: bool,
    chain: Vec<FlowStep>,
    omitted_steps: usize,
}

impl Abstract {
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
        if self.object != other.object {
            self.object = None;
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
            object: Some(id),
            ..Self::default()
        }
    }

    /// A value derived from inputs: clean unless one of them is not.
    fn derived(inputs: &[Self], location: &Location, detail: &str) -> Self {
        inputs
            .iter()
            .filter(|value| value.state != ValueState::Clean)
            .max_by_key(|value| value.state)
            .map_or_else(Self::default, |origin| Self {
                state: origin.state,
                chain: origin.chain.clone(),
                omitted_steps: origin.omitted_steps,
                ..Self::default()
            })
            .step(location, detail)
    }
}

enum AssignmentTarget {
    Name(String),
    Field(Option<usize>, Option<String>),
    Unsupported,
}

type Scope = BTreeMap<String, usize>;

// Branches share unchanged pages of the Lua heap. Joining two branches only visits
// pages written since their common ancestor.
type Page<K> = std::rc::Rc<BTreeMap<K, Abstract>>;

#[derive(Debug, Clone, Default)]
struct Heap<K>(std::rc::Rc<BTreeMap<usize, Page<K>>>);

trait HeapKey {
    fn object(&self) -> usize;
}
impl HeapKey for usize {
    fn object(&self) -> usize {
        *self
    }
}
impl HeapKey for (usize, String) {
    fn object(&self) -> usize {
        self.0
    }
}
impl<K: HeapKey + Ord + Clone> Heap<K> {
    fn page(&self, object: usize) -> Option<&BTreeMap<K, Abstract>> {
        self.0.get(&(object / 32)).map(AsRef::as_ref)
    }
    fn page_mut(&mut self, object: usize) -> &mut BTreeMap<K, Abstract> {
        let pages = std::rc::Rc::make_mut(&mut self.0);
        std::rc::Rc::make_mut(pages.entry(object / 32).or_default())
    }
    fn get(&self, key: &K) -> Option<&Abstract> {
        self.page(key.object())?.get(key)
    }
    fn insert(&mut self, key: K, value: Abstract) {
        self.page_mut(key.object()).insert(key, value);
    }
    fn merge(&mut self, other: Self) {
        if std::rc::Rc::ptr_eq(&self.0, &other.0) {
            return;
        }
        let pages = std::rc::Rc::make_mut(&mut self.0);
        for (id, right) in std::rc::Rc::unwrap_or_clone(other.0) {
            if let Some(left) = pages.get_mut(&id) {
                if !std::rc::Rc::ptr_eq(left, &right) {
                    merge_values_map(
                        std::rc::Rc::make_mut(left),
                        std::rc::Rc::unwrap_or_clone(right),
                    );
                }
            } else {
                pages.insert(id, right);
            }
        }
    }
}
impl Heap<(usize, String)> {
    fn object_fields(&self, id: usize) -> impl Iterator<Item = (&(usize, String), &Abstract)> {
        self.page(id).into_iter().flat_map(move |page| {
            page.range((id, String::new())..)
                .take_while(move |((obj, _), _)| *obj == id)
        })
    }
}

#[derive(Debug, Clone, Default)]
struct State {
    scopes: Vec<Scope>,
    locals: Heap<usize>,
    globals: BTreeMap<String, Abstract>,
    fields: Heap<(usize, String)>,
    opaque_objects: BTreeMap<usize, Abstract>,
    varargs: Vec<Abstract>,
    safe_combat: bool,
    combat_possible: bool,
}

fn merge_values_map<K: Ord>(left: &mut BTreeMap<K, Abstract>, right: BTreeMap<K, Abstract>) {
    for (key, value) in right {
        if let Some(existing) = left.get_mut(&key) {
            *existing = existing.clone().join(value);
        } else {
            left.insert(key, value);
        }
    }
}

impl State {
    fn read(&self, name: &str) -> Option<Abstract> {
        self.binding(name)
            .and_then(|id| self.locals.get(&id))
            .or_else(|| self.globals.get(name))
            .cloned()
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
            scope.insert(name, id);
            self.locals.insert(id, value);
        }
    }

    fn assign(&mut self, name: String, value: Abstract) {
        if let Some(id) = self.binding(&name) {
            self.locals.insert(id, value);
        } else {
            self.globals.insert(name, value);
        }
    }

    fn join(mut self, other: Self) -> Self {
        self.locals.merge(other.locals);
        merge_values_map(&mut self.globals, other.globals);
        self.fields.merge(other.fields);
        merge_values_map(&mut self.opaque_objects, other.opaque_objects);
        self.safe_combat &= other.safe_combat;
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
    closure: LuaClosureExpr,
    captured: Vec<Scope>,
    implicit_self: bool,
}

#[derive(Default)]
struct Control {
    continues: bool,
    returns: Option<Vec<Abstract>>,
    exit_state: Option<State>,
}

impl Control {
    fn next() -> Self {
        Self {
            continues: true,
            returns: None,
            exit_state: None,
        }
    }
    fn returned(values: Vec<Abstract>, state: &State) -> Self {
        Self {
            continues: false,
            returns: Some(values),
            exit_state: Some(state.clone()),
        }
    }

    fn merge_exits(&mut self, other: Self) {
        if let Some(other) = other.returns {
            self.returns = Some(match self.returns.take() {
                Some(left) => merge_values(left, other),
                None => other,
            });
        }
        if let Some(exited) = other.exit_state {
            self.exit_state = Some(match self.exit_state.take() {
                Some(previous) => previous.join(exited),
                None => exited,
            });
        }
    }

    fn finish(&mut self, state: &mut State) {
        if let Some(exited) = self.exit_state.take() {
            *state = if self.continues {
                std::mem::take(state).join(exited)
            } else {
                exited
            };
        }
    }
}

fn merge_values(mut left: Vec<Abstract>, mut right: Vec<Abstract>) -> Vec<Abstract> {
    let length = left.len().max(right.len());
    left.resize(length, Abstract::default());
    right.resize(length, Abstract::default());
    left.into_iter()
        .zip(right)
        .map(|(a, b)| a.join(b))
        .collect()
}

fn join_paths(left: Option<State>, right: Option<State>) -> Option<State> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.join(right)),
        (left, right) => left.or(right),
    }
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
    let report = analyze_all(units, api, &options.frames);
    if options.include_unknown {
        report
    } else {
        report.confirmed()
    }
}

/// Static facts about a native widget object.
#[derive(Debug, Clone, Copy, Default)]
struct ObjectInfo {
    widget: Option<&'static str>,
    protected: bool,
}

fn frame_environment(frames: &[Frame]) -> (BTreeMap<String, ObjectInfo>, BTreeSet<String>) {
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
    let mut protected_templates = BTreeSet::new();
    for frame in frames {
        if frame.virtual_template {
            if !frame.template_child
                && let Some(name) = &frame.name
                && protected(frame, &by_name, &mut BTreeSet::new())
            {
                protected_templates.insert(name.clone());
            }
            continue;
        }
        let owner = frame.name.clone().or_else(|| {
            Some(format!(
                "{}.{}",
                frame.parent.as_ref()?,
                frame.parent_key.as_ref()?
            ))
        });
        if let Some(owner) = owner {
            environment.entry(owner).or_insert_with(|| ObjectInfo {
                widget: widgets::canonical_widget(&frame.tag),
                protected: protected(frame, &by_name, &mut BTreeSet::new()),
            });
        }
    }
    (environment, protected_templates)
}

fn analyze_all(units: &[LuaUnit], api: &[ApiRecord], frames: &[Frame]) -> FlowReport {
    let docs: Vec<_> = units
        .iter()
        .map(|unit| Document::new(unit.bytes.clone()))
        .collect();
    let documented: BTreeSet<_> = api.iter().map(|record| record.name.as_str()).collect();
    let extra: Vec<_> = builtins::builtin_records()
        .into_iter()
        .filter(|record| !documented.contains(record.name.as_str()))
        .collect();
    let all: Vec<&ApiRecord> = api.iter().chain(&extra).collect();
    let mut structs = BTreeMap::new();
    for record in all.iter().filter(|r| r.kind == ApiKind::Structure) {
        structs.entry(record.name.as_str()).or_insert(*record);
    }
    let virtual_names: BTreeSet<_> = frames
        .iter()
        .filter(|f| f.virtual_template)
        .filter_map(|f| f.name.as_deref())
        .collect();
    let (frames, protected_templates) = frame_environment(frames);
    let mut analysis = Interpreter {
        units,
        docs: &docs,
        calls: rules(&all, ApiKind::Function),
        events: rules(&all, ApiKind::Event),
        structs,
        object_types: all
            .iter()
            .filter(|record| record.kind == ApiKind::ScriptObject)
            .map(|record| record.name.as_str())
            .collect(),
        frames,
        protected_templates,
        objects: BTreeMap::new(),
        aspects: BTreeMap::new(),
        functions: Vec::new(),
        executed: BTreeSet::new(),
        registrations: BTreeMap::new(),
        handlers: Vec::new(),
        script_handlers: Vec::new(),
        findings: BTreeMap::new(),
        unit: 0,
        // Keep a bounded work allowance for each file in a multi-file addon.
        step_limit: MAX_STEPS
            .saturating_add(units.iter().map(|unit| unit.bytes.len() / 4).sum::<usize>()),
        entry_start: 0,
        steps: 0,
        depth: 0,
        next_object: 0,
        limited: false,
    };
    let mut state = State::default();
    let mut namespaces = BTreeMap::new();
    let mut xml_objects = BTreeMap::new();
    let mut xml_callbacks = Vec::new();
    for (index, unit) in units.iter().enumerate() {
        analysis.entry_start = analysis.steps;
        analysis.unit = index;
        state.scopes = vec![Scope::new()];
        state.safe_combat = false;
        state.combat_possible = false;
        state.varargs = unit
            .namespace
            .as_ref()
            .map(|name| {
                let object = *namespaces.entry(name).or_insert_with(|| analysis.object());
                vec![Abstract::default(), Abstract::object(object)]
            })
            .unwrap_or_default();
        if let Some(owner) = &unit.owner {
            let id = if owner.is_empty() {
                analysis.object()
            } else {
                *xml_objects.entry(owner).or_insert_with(|| {
                    let id = state
                        .globals
                        .get(owner)
                        .and_then(|v| v.object)
                        .unwrap_or_else(|| analysis.object());
                    if let Some(info) = analysis.frames.get(owner).copied() {
                        analysis.objects.insert(id, info);
                    }
                    id
                })
            };
            let receiver = Receiver::Object(id);
            if !owner.contains('.') && !owner.is_empty() && !virtual_names.contains(owner.as_str())
            {
                state
                    .globals
                    .entry(owner.clone())
                    .or_insert_with(|| receiver.value());
            }
            state.local(analysis.object(), "self".into(), receiver.value());
            let tag = unit
                .handler
                .as_deref()
                .and_then(|handler| handler.rsplit('.').next())
                .unwrap_or_default();
            if tag.eq_ignore_ascii_case("OnEvent") {
                xml_callbacks.push((index, receiver));
                continue;
            }
            state.combat_possible = !tag.eq_ignore_ascii_case("OnLoad") && !tag.is_empty();
        }
        if let Some(block) = analysis.parse_block(index) {
            analysis.block(&block, &mut state).finish(&mut state);
        }
    }
    for (receiver, callback) in std::mem::take(&mut analysis.handlers) {
        let location = analysis.function_location(callback);
        for run in analysis.event_runs(&receiver) {
            analysis.entry_start = analysis.steps;
            let mut detached = state.clone();
            detached.safe_combat = false;
            detached.combat_possible = true;
            let (event, payload) = analysis.event_arguments(&run, &location, &mut detached);
            let mut args = vec![receiver.value(), event];
            args.extend(payload);
            analysis.run_function(callback, args, &location, &mut detached);
        }
    }
    for (receiver, callback) in std::mem::take(&mut analysis.script_handlers) {
        analysis.entry_start = analysis.steps;
        let location = analysis.function_location(callback);
        let mut detached = state.clone();
        detached.safe_combat = false;
        detached.combat_possible = true;
        let params = analysis.functions[callback]
            .closure
            .get_params_list()
            .map_or(0, |list| list.get_params().count());
        let mut args = vec![receiver.value()];
        if params > 1 {
            args.extend(std::iter::repeat_with(Abstract::default).take(params - 1));
        }
        analysis.run_function(callback, args, &location, &mut detached);
    }
    for (index, receiver) in xml_callbacks {
        analysis.entry_start = analysis.steps;
        analysis.unit = index;
        if let Some(block) = analysis.parse_block(index) {
            let location = analysis.location(&block);
            for run in analysis.event_runs(&receiver) {
                analysis.entry_start = analysis.steps;
                let mut detached = state.clone();
                detached.safe_combat = false;
                detached.combat_possible = true;
                let (event, payload) = analysis.event_arguments(&run, &location, &mut detached);
                detached.scopes = vec![Scope::new()];
                detached.local(analysis.object(), "self".into(), receiver.value());
                detached.local(analysis.object(), "event".into(), event);
                detached.varargs = payload;
                analysis.block(&block, &mut detached);
            }
        }
    }
    let mut callback = 0;
    while callback < analysis.functions.len() && analysis.steps <= analysis.step_limit {
        if !analysis.executed.contains(&callback) {
            analysis.entry_start = analysis.steps;
            let location = analysis.function_location(callback);
            let mut detached = state.clone();
            detached.safe_combat = false;
            detached.combat_possible = true;
            let params = analysis.functions[callback]
                .closure
                .get_params_list()
                .map_or(0, |list| list.get_params().count());
            let args = if params == 0 {
                Vec::new()
            } else {
                vec![analysis.boundary(&location, "callback arguments are unknown"); params + 1]
            };
            analysis.run_function(callback, args, &location, &mut detached);
        }
        callback += 1;
    }
    FlowReport {
        findings: analysis.findings.into_values().collect(),
        limited: analysis.limited,
        unknown_count: 0,
    }
}

fn rules<'a>(api: &[&'a ApiRecord], kind: ApiKind) -> BTreeMap<&'a str, Option<&'a ApiRecord>> {
    let mut rules = BTreeMap::new();
    for record in api.iter().copied().filter(|record| record.kind == kind) {
        rules
            .entry(record.name.as_str())
            .and_modify(|rule| *rule = None)
            .or_insert(Some(record));
    }
    rules
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Receiver {
    Object(usize),
    Unresolved { unit: usize, name: String },
}

impl Receiver {
    fn value(&self) -> Abstract {
        match self {
            Self::Object(id) => Abstract::object(*id),
            Self::Unresolved { .. } => Abstract::default(),
        }
    }
}

type FindingKey = (
    FindingKind,
    String,
    usize,
    Option<usize>,
    String,
    ValueState,
);

struct Interpreter<'a> {
    units: &'a [LuaUnit],
    docs: &'a [Document],
    calls: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    events: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    structs: BTreeMap<&'a str, &'a ApiRecord>,
    object_types: BTreeSet<&'a str>,
    frames: BTreeMap<String, ObjectInfo>,
    protected_templates: BTreeSet<String>,
    objects: BTreeMap<usize, ObjectInfo>,
    aspects: BTreeMap<usize, BTreeSet<String>>,
    functions: Vec<Function>,
    executed: BTreeSet<usize>,
    registrations: BTreeMap<Receiver, BTreeSet<String>>,
    handlers: Vec<(Receiver, usize)>,
    script_handlers: Vec<(Receiver, usize)>,
    findings: BTreeMap<FindingKey, FlowFinding>,
    unit: usize,
    step_limit: usize,
    entry_start: usize,
    steps: usize,
    depth: usize,
    next_object: usize,
    limited: bool,
}

impl Interpreter<'_> {
    fn parse_block(&mut self, index: usize) -> Option<LuaBlock> {
        match syntax::parse(self.docs[index].text()) {
            Ok(tree) => tree.get_chunk_node().get_block(),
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
        self.location_in(self.unit, node)
    }

    fn location_in(&self, unit: usize, node: &impl LuaAstNode) -> Location {
        let input = &self.units[unit];
        source_location(
            &input.path,
            &self.docs[unit],
            &input.inline_lines,
            syntax::start(node),
        )
    }

    fn function_location(&self, index: usize) -> Location {
        let function = &self.functions[index];
        self.location_in(function.unit, &function.closure)
    }

    fn object(&mut self) -> usize {
        self.next_object += 1;
        self.next_object
    }

    fn widget_object(&mut self, info: ObjectInfo) -> Abstract {
        let id = self.object();
        self.objects.insert(id, info);
        Abstract {
            protected: info.protected,
            ..Abstract::object(id)
        }
    }

    /// Record one finding per sink, keeping the shortest propagation chain.
    fn finding(&mut self, location: &Location, kind: FindingKind, subject: &str, value: &Abstract) {
        let mut chain = value.chain.clone();
        let last = FlowStep {
            location: location.clone(),
            detail: subject.into(),
        };
        if chain.last() != Some(&last) {
            chain.push(last);
        }
        let key = (
            kind,
            location.path.clone(),
            location.line,
            location.byte,
            subject.to_owned(),
            value.state,
        );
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

    fn tick(&mut self, location: &Location) -> bool {
        self.steps += 1;
        let entry_steps = self.steps - self.entry_start;
        if entry_steps <= MAX_STEPS && self.steps <= self.step_limit {
            return true;
        }
        if entry_steps == MAX_STEPS + 1 || self.steps == self.step_limit + 1 {
            self.boundary(location, "flow step limit");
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
            let location = self.location(&stat);
            if !self.tick(&location) {
                self.boundary(&location, "remaining statements are unknown");
                break;
            }
            let next = self.statement(stat, state, &location);
            result.continues = next.continues;
            result.merge_exits(next);
        }
        result
    }

    fn scoped(&mut self, block: Option<LuaBlock>, state: &mut State) -> Control {
        state.scopes.push(Scope::new());
        let mut result = block.map_or_else(Control::next, |block| self.block(&block, state));
        state.scopes.pop();
        if let Some(exited) = &mut result.exit_state {
            exited.scopes.pop();
        }
        result
    }

    fn statement(&mut self, stat: LuaStat, state: &mut State, location: &Location) -> Control {
        match stat {
            LuaStat::LocalStat(local) => {
                let values = self.values(local.get_value_exprs().collect(), state);
                for (index, name) in local
                    .get_local_name_list()
                    .filter_map(|n| n.get_name_token())
                    .enumerate()
                {
                    let name = name.get_text();
                    state.local(
                        self.object(),
                        name.into(),
                        values
                            .get(index)
                            .cloned()
                            .unwrap_or_default()
                            .step(location, &format!("assign {name}")),
                    );
                }
            }
            LuaStat::AssignStat(assign) => {
                let (vars, exprs) = assign.get_var_and_expr_list();
                let targets: Vec<_> = vars
                    .into_iter()
                    .map(|var| {
                        let expr = var.to_expr();
                        (self.assignment_target(&expr, state), syntax::path(&expr))
                    })
                    .collect();
                let values = self.values(exprs, state);
                for (index, (target, label)) in targets.into_iter().enumerate().rev() {
                    self.store(
                        target,
                        label.as_deref(),
                        values.get(index).cloned().unwrap_or_default(),
                        state,
                        location,
                    );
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
                return Control::returned(
                    self.values(stat.get_expr_list().collect(), state)
                        .into_iter()
                        .map(|value| value.step(location, "return"))
                        .collect(),
                    state,
                );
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
                    self.value(&expr, state);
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
                let bindings = stat
                    .get_var_name_list()
                    .enumerate()
                    .map(|(index, name)| {
                        let value = if index == 0 {
                            Abstract::default()
                        } else {
                            element.clone()
                        };
                        (name.get_text().to_owned(), value)
                    })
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
        let Some(id) = iterated.object else {
            return iterated.step(location, "iterate");
        };
        let mut element = state
            .fields
            .object_fields(id)
            .map(|(_, value)| value.clone())
            .reduce(Abstract::join)
            .unwrap_or_default();
        if let Some(opaque) = state.opaque_objects.get(&id) {
            element = element.join_state(opaque);
        }
        element.step(location, "iterate")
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

    /// Run a loop body twice from the joined entry state, so loop-carried values reach
    /// a second iteration without widening every later read.
    fn loop_block(
        &mut self,
        block: Option<LuaBlock>,
        condition: Option<LuaExpr>,
        repeat: bool,
        bindings: Vec<(String, Abstract)>,
        state: &mut State,
    ) -> Control {
        let mut exits = Control::next();
        for pass in 0..2 {
            let mut iteration = state.clone();
            iteration.scopes.push(Scope::new());
            for (name, value) in &bindings {
                iteration.local(self.object(), name.clone(), value.clone());
            }
            if !repeat
                && let Some(condition) = &condition
                && self.condition(condition, &mut iteration) == Some(false)
            {
                iteration.scopes.pop();
                *state = iteration;
                break;
            }
            let mut result = block
                .as_ref()
                .map_or_else(Control::next, |b| self.block(b, &mut iteration));
            let finished = !result.continues
                || (repeat
                    && condition
                        .as_ref()
                        .and_then(|c| self.condition(c, &mut iteration))
                        == Some(true));
            iteration.scopes.pop();
            if let Some(exited) = &mut result.exit_state {
                exited.scopes.pop();
            }
            *state = if repeat && pass == 0 {
                iteration
            } else {
                std::mem::take(state).join(iteration)
            };
            if repeat && pass == 0 && !result.continues {
                return result;
            }
            exits.merge_exits(result);
            if finished {
                break;
            }
            if pass == 1 {
                self.limited = true;
            }
        }
        exits.continues = true;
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
        match expr {
            LuaExpr::ParenExpr(paren) => {
                if let Some(inner) = paren.get_expr() {
                    return self.branch_states(&inner, state);
                }
            }
            LuaExpr::UnaryExpr(unary)
                if unary
                    .get_op_token()
                    .is_some_and(|token| token.get_text() == "not") =>
            {
                if let Some(inner) = unary.get_expr() {
                    let (yes, no) = self.branch_states(&inner, state);
                    return (no, yes);
                }
            }
            LuaExpr::BinaryExpr(binary) => {
                if let (Some(token), Some((left, right))) =
                    (binary.get_op_token(), binary.get_exprs())
                    && matches!(token.get_text(), "and" | "or")
                {
                    let and = token.get_text() == "and";
                    if and && is_secret_predicate_existence(&left, &state) {
                        return self.branch_states(&right, state);
                    }
                    let (yes, no) = self.branch_states(&left, state);
                    let (continuing, skipped) = if and { (yes, no) } else { (no, yes) };
                    let (yes, no) = continuing
                        .map(|state| self.branch_states(&right, state))
                        .unwrap_or_default();
                    return if and {
                        (yes, join_paths(skipped, no))
                    } else {
                        (join_paths(skipped, yes), no)
                    };
                }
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

    fn guard(&mut self, condition: &LuaExpr, state: &mut State, when_true: bool) {
        match condition {
            LuaExpr::ParenExpr(paren) => {
                if let Some(expr) = paren.get_expr() {
                    self.guard(&expr, state, when_true);
                }
            }
            LuaExpr::UnaryExpr(unary)
                if unary
                    .get_op_token()
                    .is_some_and(|token| token.get_text() == "not") =>
            {
                if let Some(expr) = unary.get_expr() {
                    self.guard(&expr, state, !when_true);
                }
            }
            LuaExpr::BinaryExpr(binary) => {
                let Some((left, right)) = binary.get_exprs() else {
                    return;
                };
                let operator = binary
                    .get_op_token()
                    .map(|token| token.get_text().to_owned());
                match operator.as_deref() {
                    Some("and") if is_secret_predicate_existence(&left, state) => {
                        self.guard(&right, state, when_true);
                        return;
                    }
                    Some("and") if when_true => {
                        self.guard(&left, state, true);
                        self.guard(&right, state, true);
                        return;
                    }
                    Some("or") if !when_true => {
                        self.guard(&left, state, false);
                        self.guard(&right, state, false);
                        return;
                    }
                    _ => {}
                }
                let equal = match operator.as_deref() {
                    Some("==") => when_true,
                    Some("~=") => !when_true,
                    _ => return,
                };
                let bool_lit = |expr: &LuaExpr| match expr {
                    LuaExpr::LiteralExpr(lit) => match lit.get_literal() {
                        Some(LuaLiteralToken::Bool(tok)) => Some(tok.get_text() == "true"),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(flag) = bool_lit(&right) {
                    self.guard(&left, state, equal == flag);
                    return;
                }
                if let Some(flag) = bool_lit(&left) {
                    self.guard(&right, state, equal == flag);
                    return;
                }
                let regen = [(&left, &right), (&right, &left)]
                    .iter()
                    .any(|(literal, param)| {
                        syntax::literal_string(literal).as_deref() == Some("PLAYER_REGEN_ENABLED")
                            && Self::bound_target(Some(param), state)
                                .is_some_and(|v| v.event_parameter)
                    });
                if equal && regen {
                    state.safe_combat = true;
                }
            }
            LuaExpr::CallExpr(call) => {
                let Some(callee) = call.get_prefix_expr().and_then(|expr| syntax::path(&expr))
                else {
                    return;
                };
                if state.read(&callee).is_some() {
                    return;
                }
                if callee == "InCombatLockdown" && !when_true {
                    state.safe_combat = true;
                    return;
                }
                let accessible = (ACCESS_WHEN_TRUE.contains(&callee.as_str()) && when_true)
                    || (ACCESS_WHEN_FALSE.contains(&callee.as_str()) && !when_true);
                if accessible {
                    let args = syntax::args(call);
                    let variadic =
                        matches!(callee.as_str(), "hasanysecretvalues" | "canaccessallvalues");
                    if args.len() == 1 || variadic {
                        for arg in &args {
                            self.declassify(
                                arg,
                                state,
                                matches!(callee.as_str(), "canaccesstable" | "issecrettable"),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Narrow a guarded path to clean without inventing writes through unknown tables.
    fn declassify(&mut self, arg: &LuaExpr, state: &mut State, contents: bool) {
        let Some(path) = syntax::path(arg) else {
            return;
        };
        let current = Self::bound_target(Some(arg), state);
        if contents && let Some(id) = current.as_ref().and_then(|value| value.object) {
            state.declassify(id);
        }
        let mut value = current.unwrap_or_default();
        value.state = ValueState::Clean;
        value.chain.clear();
        value.omitted_steps = 0;
        match arg {
            LuaExpr::NameExpr(_) => state.assign(path, value),
            LuaExpr::IndexExpr(index) => {
                let owner = index
                    .get_prefix_expr()
                    .and_then(|owner| Self::bound_target(Some(&owner), state))
                    .and_then(|owner| owner.object);
                let key = index.get_index_key().and_then(syntax::key_name);
                if let (Some(owner), Some(key)) = (owner, key) {
                    state.fields.insert((owner, key), value);
                }
            }
            _ => {}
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

    fn value(&mut self, expr: &LuaExpr, state: &mut State) -> Abstract {
        let location = self.location(expr);
        if !self.tick(&location) {
            return self.boundary(&location, "unvisited expression");
        }
        match expr {
            LuaExpr::LiteralExpr(lit)
                if matches!(lit.get_literal(), Some(LuaLiteralToken::Dots(_))) =>
            {
                state.varargs.first().cloned().unwrap_or_default()
            }
            LuaExpr::LiteralExpr(lit) => Abstract {
                truthy: match lit.get_literal() {
                    Some(LuaLiteralToken::Nil(_)) => Some(false),
                    Some(LuaLiteralToken::Bool(token)) => Some(token.get_text() == "true"),
                    Some(LuaLiteralToken::Number(_) | LuaLiteralToken::String(_)) => Some(true),
                    _ => None,
                },
                literal: syntax::literal_string(expr),
                ..Abstract::default()
            },
            LuaExpr::NameExpr(name) => {
                let Some(name) = name.get_name_text() else {
                    return Abstract::default();
                };
                if let Some(mut value) = state.read(&name) {
                    value.protected |= value
                        .object
                        .and_then(|id| self.objects.get(&id))
                        .is_some_and(|info| info.protected);
                    return value;
                }
                // An undefined global is client or Blizzard state, never a secret.
                if let Some(info) = self.frames.get(&name).copied() {
                    let value = self.widget_object(info);
                    state.globals.insert(name, value.clone());
                    return value;
                }
                Abstract {
                    native: self.calls.contains_key(name.as_str()).then_some(name),
                    ..Abstract::default()
                }
            }
            LuaExpr::IndexExpr(index) => {
                let owner = index
                    .get_prefix_expr()
                    .map(|owner| self.value(&owner, state))
                    .unwrap_or_default();
                let key = self.index_key(index.get_index_key(), state);
                if owner.state == ValueState::Secret {
                    self.finding(&location, FindingKind::SecretOperation, "index", &owner);
                }
                let element = owner
                    .object
                    .and_then(|id| state.fields.get(&(id, ARRAY_ELEMENT.into())));
                let Some(key) = key else {
                    if let Some(item) = element {
                        return item.clone().join_state(&owner);
                    }
                    if owner.object.is_none() && owner.state == ValueState::Clean {
                        return Abstract::default();
                    }
                    return self
                        .boundary(&location, "dynamic table index")
                        .join_state(&owner);
                };
                if let Some(id) = owner.object {
                    let existing_field = state.fields.get(&(id, key.clone())).cloned();
                    if key.parse::<usize>().is_ok()
                        && let Some(item) = element
                    {
                        return existing_field
                            .map_or_else(|| item.clone(), |v| v.join(item.clone()))
                            .join_state(&owner);
                    }
                    let had_explicit = existing_field.is_some();
                    let field = match existing_field {
                        Some(field) => field,
                        None => self
                            .frames
                            .get(&format!(
                                "{}.{key}",
                                self.object_name(id, state).unwrap_or_default()
                            ))
                            .copied()
                            .map(|info| {
                                let value = self.widget_object(info);
                                state.fields.insert((id, key.clone()), value.clone());
                                value
                            })
                            .unwrap_or_default(),
                    };
                    let field = match state.opaque_objects.get(&id) {
                        Some(opaque) if !had_explicit => field.join_state(opaque),
                        _ => field,
                    };
                    return field
                        .join_state(&owner)
                        .step(&location, &format!("read field {key}"));
                }
                if owner.state == ValueState::Clean {
                    let native = syntax::path(expr).filter(|path| {
                        self.calls.contains_key(path.as_str())
                            && path
                                .split_once('.')
                                .is_some_and(|(root, _)| state.read(root).is_none())
                    });
                    return Abstract {
                        native,
                        ..Abstract::default()
                    };
                }
                let detail = format!("read {key} on an unresolved object");
                self.boundary(&location, &detail);
                Abstract {
                    state: owner.state,
                    chain: owner.chain,
                    omitted_steps: owner.omitted_steps,
                    ..Abstract::default()
                }
                .step(&location, &detail)
            }
            LuaExpr::ParenExpr(paren) => paren
                .get_expr()
                .map_or_else(Abstract::default, |expr| self.value(&expr, state)),
            LuaExpr::CallExpr(call) => self
                .call(call, state)
                .into_iter()
                .next()
                .unwrap_or_default(),
            LuaExpr::ClosureExpr(closure) => self.function(closure.clone(), state, false),
            LuaExpr::TableExpr(table) => {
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
                                (id, sequence.to_string()),
                                value.step(&location, "construct table field"),
                            );
                        }
                        continue;
                    }
                    let key = field.get_field_key().and_then(syntax::key_name);
                    let value = self.value(&expr, state);
                    if let Some(key) = key {
                        state
                            .fields
                            .insert((id, key), value.step(&location, "construct table field"));
                    } else if value.state != ValueState::Clean {
                        let unknown = self
                            .boundary(&location, "dynamic table constructor key")
                            .join_state(&value);
                        state.opaque_objects.insert(id, unknown);
                    }
                }
                Abstract::object(id)
            }
            LuaExpr::UnaryExpr(unary) => {
                let operand = unary
                    .get_expr()
                    .map(|expr| self.value(&expr, state))
                    .unwrap_or_default();
                self.operation(
                    operand,
                    &location,
                    unary
                        .get_op_token()
                        .map_or_else(|| "unary operator".into(), |token| token.get_text().into()),
                )
            }
            LuaExpr::BinaryExpr(binary) => {
                let Some((left, right)) = binary.get_exprs() else {
                    return self.boundary(&location, "incomplete binary expression");
                };
                let lhs = self.value(&left, state);
                let operator = binary.get_op_token().map_or_else(
                    || "binary operator".into(),
                    |token| token.get_text().to_owned(),
                );
                if matches!(operator.as_str(), "and" | "or") {
                    let and = operator == "and";
                    if lhs.state != ValueState::Clean {
                        self.finding(&location, FindingKind::SecretOperation, &operator, &lhs);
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
                let both_clean = lhs.state == ValueState::Clean && rhs.state == ValueState::Clean;
                let equality = match (operator.as_str(), &lhs.literal, &rhs.literal) {
                    ("==", Some(a), Some(b)) if both_clean => Some(a == b),
                    ("~=", Some(a), Some(b)) if both_clean => Some(a != b),
                    _ => None,
                };
                let mut result = self.operation(lhs.join(rhs), &location, operator);
                if equality.is_some() {
                    result.truthy = equality;
                }
                result
            }
            _ => self.boundary(&location, "unsupported expression"),
        }
    }

    fn object_name(&self, id: usize, state: &State) -> Option<String> {
        state
            .globals
            .iter()
            .find(|(_, value)| value.object == Some(id))
            .map(|(name, _)| name.clone())
    }

    fn operation(
        &mut self,
        mut value: Abstract,
        location: &Location,
        operator: String,
    ) -> Abstract {
        if value.state != ValueState::Clean {
            self.finding(location, FindingKind::SecretOperation, &operator, &value);
        }
        value.truthy = match operator.as_str() {
            "not" => value.truthy.map(|truthy| !truthy),
            _ => None,
        };
        value.protected = false;
        value.event_parameter = false;
        value.native = None;
        value.object = None;
        value.callable = None;
        value.literal = None;
        value.step(location, &operator)
    }

    fn write(&mut self, target: &LuaExpr, value: Abstract, state: &mut State, location: &Location) {
        let label = syntax::path(target);
        let target = self.assignment_target(target, state);
        self.store(target, label.as_deref(), value, state, location);
    }

    fn assignment_target(&mut self, target: &LuaExpr, state: &mut State) -> AssignmentTarget {
        match target {
            LuaExpr::NameExpr(name) => name
                .get_name_text()
                .map_or(AssignmentTarget::Unsupported, AssignmentTarget::Name),
            LuaExpr::IndexExpr(index) => {
                let object = index
                    .get_prefix_expr()
                    .and_then(|owner| self.value(&owner, state).object);
                let key = self.index_key(index.get_index_key(), state);
                AssignmentTarget::Field(object, key)
            }
            _ => AssignmentTarget::Unsupported,
        }
    }

    fn index_key(&mut self, key: Option<LuaIndexKey>, state: &mut State) -> Option<String> {
        match key? {
            LuaIndexKey::Expr(expr) => {
                let value = self.value(&expr, state);
                value.literal.filter(|_| value.state == ValueState::Clean)
            }
            key => syntax::key_name(key),
        }
    }

    fn store(
        &mut self,
        target: AssignmentTarget,
        label: Option<&str>,
        value: Abstract,
        state: &mut State,
        location: &Location,
    ) {
        let label = label.unwrap_or("dynamic target");
        let value = value.step(location, &format!("assign {label}"));
        match target {
            AssignmentTarget::Name(name) => state.assign(name, value),
            AssignmentTarget::Field(Some(id), Some(key)) => {
                state.fields.insert((id, key), value);
            }
            AssignmentTarget::Field(Some(id), None) => {
                if value.state != ValueState::Clean {
                    let unknown = self
                        .boundary(location, "dynamic table write")
                        .join_state(&value);
                    state.opaque_objects.insert(id, unknown);
                }
            }
            AssignmentTarget::Field(None, _) => {
                if value.state != ValueState::Clean {
                    self.boundary(location, "write through an unresolved object");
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
        let index = self.functions.len();
        self.functions.push(Function {
            unit: self.unit,
            closure,
            captured: state.scopes.clone(),
            implicit_self,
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
            return vec![unknown];
        }
        let function = self.functions[index].clone();
        self.executed.insert(index);
        self.depth += 1;
        let previous_unit = std::mem::replace(&mut self.unit, function.unit);
        let previous_scopes = std::mem::replace(&mut state.scopes, function.captured);
        let previous_varargs = std::mem::take(&mut state.varargs);
        state.scopes.push(Scope::new());
        let mut args = args.into_iter();
        if function.implicit_self {
            state.local(
                self.object(),
                "self".into(),
                args.next().unwrap_or_default(),
            );
        }
        if let Some(params) = function.closure.get_params_list() {
            for param in params.get_params() {
                if param.is_dots() {
                    state.varargs.extend(&mut args);
                    break;
                }
                if let Some(name) = param.get_name_token() {
                    let value = args
                        .next()
                        .unwrap_or_default()
                        .step(location, &format!("pass parameter {}", name.get_text()));
                    state.local(self.object(), name.get_text().into(), value);
                }
            }
        }
        let mut result = function
            .closure
            .get_block()
            .map_or_else(Control::next, |block| self.block(&block, state));
        result.finish(state);
        state.scopes = previous_scopes;
        state.varargs = previous_varargs;
        self.unit = previous_unit;
        self.depth -= 1;
        result.returns.unwrap_or_default()
    }

    fn call(&mut self, call: &LuaCallExpr, state: &mut State) -> Vec<Abstract> {
        let location = self.location(call);
        if !self.tick(&location) {
            return vec![self.boundary(&location, "unvisited call")];
        }
        let prefix = call.get_prefix_expr();
        let name = prefix.as_ref().and_then(syntax::path);
        let expressions = syntax::args(call);
        let mut args = self.values(expressions.clone(), state);
        let Some(mut name) = name else {
            if let Some(prefix) = &prefix {
                self.value(prefix, state);
            }
            return self.dynamic_call(state, &location, "<dynamic call>", &args);
        };
        let receiver_expr = call
            .is_colon_call()
            .then(|| match &prefix {
                Some(LuaExpr::IndexExpr(member)) => member.get_prefix_expr(),
                _ => None,
            })
            .flatten();
        if let Some(target) = Self::bound_target(prefix.as_ref(), state) {
            if let Some(index) = target.callable {
                if let Some(owner) = &receiver_expr {
                    args.insert(0, self.value(owner, state));
                }
                return self.run_function(index, args, &location, state);
            }
            if let Some(native) = target.native {
                name = native;
            } else if target.object.is_some() || target.state != ValueState::Clean {
                args.insert(0, target);
                return self.dynamic_call(state, &location, &name, &args);
            }
        }
        let explicit_self = !call.is_colon_call()
            && expressions
                .first()
                .and_then(syntax::path)
                .is_some_and(|arg| name.rsplit_once('.').is_some_and(|(owner, _)| owner == arg));
        let receiver_value = if explicit_self {
            args.first().cloned()
        } else {
            receiver_expr.as_ref().map(|owner| self.value(owner, state))
        }
        .unwrap_or_default();
        let receiver = receiver_value.object;
        let first_arg = usize::from(explicit_self);
        if (call.is_colon_call() || explicit_self)
            && let Some((receiver_name, method)) = name.rsplit_once('.')
            && matches!(
                method,
                "RegisterEvent" | "RegisterUnitEvent" | "SetScript" | "HookScript"
            )
        {
            let receiver = receiver.map_or_else(
                || Receiver::Unresolved {
                    unit: self.unit,
                    name: receiver_name.into(),
                },
                Receiver::Object,
            );
            let args = &args[first_arg..];
            let expressions = &expressions[first_arg..];
            match method {
                "RegisterEvent" | "RegisterUnitEvent" => {
                    if let Some(event) = expressions.first().and_then(syntax::literal_string) {
                        self.registrations
                            .entry(receiver)
                            .or_default()
                            .insert(event);
                    } else {
                        self.boundary(&location, "dynamic event registration");
                    }
                }
                "SetScript" | "HookScript" => {
                    let script = expressions.first().and_then(syntax::literal_string);
                    if script.as_deref() == Some("OnEvent") {
                        if let Some(callback) = args.get(1).and_then(|value| value.callable) {
                            self.handlers.push((receiver, callback));
                        } else {
                            self.boundary(&location, "unresolved OnEvent handler");
                        }
                    } else if script.is_some()
                        && let Some(callback) = args.get(1).and_then(|value| value.callable)
                    {
                        self.script_handlers.push((receiver, callback));
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        if let Some(results) = self.builtin_call(&name, &args, &expressions, state, &location) {
            return results;
        }
        if builtins::PROTECTED_LUA_FUNCTIONS.contains(&name.as_str()) {
            self.combat_check(state, &location, &name);
        }
        if let Some(rule) = self.calls.get(name.as_str()).copied() {
            return match rule {
                Some(rule) => self.api_call(rule, &args, state, &location, None),
                None => {
                    self.dynamic_call(state, &location, &format!("ambiguous API {name}"), &args)
                }
            };
        }
        if (call.is_colon_call() || explicit_self)
            && let Some((_, method)) = name.rsplit_once('.')
        {
            return self.method_call(
                &receiver_value,
                method,
                &args[first_arg..],
                &expressions[first_arg..],
                state,
                &location,
                &name,
            );
        }
        self.dynamic_call(state, &location, &name, &args)
    }

    /// Modeled Lua and WoW functions that are not API records.
    fn builtin_call(
        &mut self,
        name: &str,
        args: &[Abstract],
        expressions: &[LuaExpr],
        state: &mut State,
        location: &Location,
    ) -> Option<Vec<Abstract>> {
        if state.read(name.split('.').next().unwrap_or(name)).is_some() && !name.contains('.') {
            return None;
        }
        let results = match name {
            _ if ACCESS_WHEN_TRUE.contains(&name) || ACCESS_WHEN_FALSE.contains(&name) => {
                vec![Abstract::default()]
            }
            "InCombatLockdown" => vec![Abstract::default()],
            "scrubsecretvalues" => vec![Abstract::default(); args.len().max(1)],
            "secretwrap" => args
                .iter()
                .map(|_| secret(location, "secretwrap result"))
                .collect(),
            "table.insert" if (2..=3).contains(&args.len()) && state.binding("table").is_none() => {
                if let (Some(id), Some(value)) = (args[0].object, args.last()) {
                    let key = (id, ARRAY_ELEMENT.into());
                    let element = state
                        .fields
                        .get(&key)
                        .cloned()
                        .map_or_else(|| value.clone(), |old| old.join(value.clone()));
                    state.fields.insert(key, element);
                }
                Vec::new()
            }
            "setmetatable" => {
                let mut unknown = self.boundary(location, "unknown metatable");
                if let Some(object) = args.first().and_then(|arg| arg.object) {
                    state.opaque_objects.insert(object, unknown.clone());
                    unknown.object = Some(object);
                }
                vec![unknown]
            }
            "CreateFrame" => {
                let widget = expressions.first().and_then(syntax::literal_string);
                let template = expressions.get(3).and_then(syntax::literal_string);
                let protected = template.as_deref().is_some_and(|template| {
                    template.split(',').map(str::trim).any(|base| {
                        widgets::is_protected_template(base)
                            || self.protected_templates.contains(base)
                    })
                });
                let info = ObjectInfo {
                    widget: widget.as_deref().and_then(widgets::canonical_widget),
                    protected,
                };
                let value = self.widget_object(info);
                if let Some(global) = expressions.get(1).and_then(syntax::literal_string) {
                    state.globals.insert(global, value.clone());
                }
                vec![value]
            }
            "CreateFromMixins" | "Mixin" => self.mix(name, args, state, location),
            "loadstring" | "load" | "getmetatable" | "setfenv" | "getfenv" | "rawset"
            | "rawget" | "pcall" | "xpcall" => self.dynamic_call(state, location, name, args),
            "select" => match expressions.first().and_then(syntax::literal_string) {
                Some(_) => vec![Abstract::default()],
                None => args.iter().skip(1).cloned().collect(),
            },
            "ipairs" | "pairs" | "next" => vec![
                Abstract::default(),
                args.first().cloned().unwrap_or_default(),
                Abstract::default(),
            ],
            "unpack" | "table.unpack" | "table.concat" => {
                let fields: Vec<_> = args
                    .first()
                    .and_then(|arg| arg.object)
                    .map(|id| {
                        state
                            .fields
                            .object_fields(id)
                            .map(|(_, value)| value.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let joined = Abstract::derived(&fields, location, name);
                if name == "table.concat" {
                    vec![joined]
                } else {
                    vec![joined; fields.len().max(1)]
                }
            }
            _ if PROPAGATING.contains(&name) => {
                let value = Abstract::derived(args, location, &format!("{name} result"));
                let count = if name.contains("find")
                    || name.contains("match")
                    || name.contains("split")
                    || name.contains("gsub")
                {
                    4
                } else {
                    1
                };
                vec![value; count]
            }
            _ if NEUTRAL.contains(&name) => {
                if matches!(
                    name,
                    "tremove" | "table.remove" | "GetTime" | "debugprofilestop" | "type"
                ) {
                    vec![Abstract::default()]
                } else {
                    Vec::new()
                }
            }
            _ => return None,
        };
        Some(results)
    }

    #[allow(clippy::too_many_arguments)]
    fn method_call(
        &mut self,
        receiver_value: &Abstract,
        method: &str,
        args: &[Abstract],
        expressions: &[LuaExpr],
        state: &mut State,
        location: &Location,
        name: &str,
    ) -> Vec<Abstract> {
        let receiver = receiver_value.object;
        let mut info = receiver
            .and_then(|id| self.objects.get(&id))
            .copied()
            .unwrap_or_default();
        info.protected |= receiver_value.protected;
        let records: Vec<&ApiRecord> = match info.widget {
            Some(widget) => widgets::resolve_method(widget, method, |qualified| {
                self.calls.get(qualified).is_some_and(Option::is_some)
            })
            .and_then(|qualified| self.calls.get(qualified.as_str()).copied().flatten())
            .into_iter()
            .collect(),
            None => {
                let suffix = format!(".{method}");
                self.calls
                    .iter()
                    .filter(|(qualified, _)| qualified.ends_with(&suffix))
                    .filter_map(|(_, rule)| *rule)
                    .filter(|record| {
                        record
                            .namespace
                            .as_deref()
                            .is_some_and(|ns| self.object_types.contains(ns))
                    })
                    .collect()
            }
        };
        let checked_by_api_call = matches!(records.as_slice(), [record] if info.widget.is_some() && active(&record.security, "IsProtectedFunction"));
        if info.protected
            && !checked_by_api_call
            && (builtins::PROTECTED_FRAME_METHODS.contains(&method)
                || records
                    .iter()
                    .any(|r| active(&r.security, "IsProtectedFunction")))
        {
            self.combat_check(state, location, &format!("{name} on a protected frame"));
        }
        let mut results = match records.as_slice() {
            [] => {
                return self
                    .creation_result(method, expressions, info.protected)
                    .unwrap_or_else(|| self.dynamic_call(state, location, name, args));
            }
            [record] if info.widget.is_some() => {
                self.api_call(record, args, state, location, receiver.map(|id| (id, info)))
            }
            candidates => {
                let shared = SharedRule::new(candidates);
                self.check_arguments(&shared.restricted, args, location, &shared.label);
                candidates
                    .iter()
                    .map(|record| self.api_results(record, args, state, location, receiver))
                    .reduce(merge_values)
                    .unwrap_or_default()
            }
        };
        if let Some(created) = self.creation_result(method, expressions, info.protected) {
            results = created;
        }
        results
    }

    /// Objects returned by widget factory methods.
    fn creation_result(
        &mut self,
        method: &str,
        expressions: &[LuaExpr],
        protected: bool,
    ) -> Option<Vec<Abstract>> {
        let widget = match method {
            "CreateFontString" => "FontString",
            "CreateTexture" => "Texture",
            "CreateMaskTexture" => "MaskTexture",
            "CreateLine" => "Line",
            "CreateAnimationGroup" => "AnimationGroup",
            "CreateControlPoint" => "ControlPoint",
            "CreateAnimation" => expressions
                .first()
                .and_then(syntax::literal_string)
                .as_deref()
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

    fn bound_target(prefix: Option<&LuaExpr>, state: &State) -> Option<Abstract> {
        match prefix? {
            LuaExpr::NameExpr(name) => state.read(&name.get_name_text()?),
            LuaExpr::IndexExpr(index) => {
                let owner = index.get_prefix_expr()?;
                let value = Self::bound_target(Some(&owner), state)?;
                let id = value.object?;
                let key = index.get_index_key().and_then(syntax::key_name)?;
                if let Some(unknown) = state.opaque_objects.get(&id) {
                    return Some(unknown.clone());
                }
                state.fields.get(&(id, key)).cloned()
            }
            LuaExpr::ParenExpr(paren) => Self::bound_target(paren.get_expr().as_ref(), state),
            _ => None,
        }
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
        let Some(object) = target.object else {
            return self.dynamic_call(state, location, name, args);
        };
        for source in sources {
            if let Some(source_id) = source.object {
                let fields: Vec<_> = state
                    .fields
                    .object_fields(source_id)
                    .map(|((_, field), value)| {
                        (
                            (object, field.clone()),
                            value.clone().step(location, &format!("mix in {field}")),
                        )
                    })
                    .collect();
                for (key, value) in fields {
                    state.fields.insert(key, value);
                }
                if let Some(opaque) = state.opaque_objects.get(&source_id) {
                    state.opaque_objects.insert(object, opaque.clone());
                }
            } else if source.state != ValueState::Clean {
                let unknown = self.boundary(location, "unresolved mixin source");
                state.opaque_objects.insert(object, unknown);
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
        for id in args.iter().filter_map(|value| value.object) {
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
        // An unmodeled call contributes one value; never expand it into many arguments.
        vec![value]
    }

    fn combat_check(&mut self, state: &State, location: &Location, subject: &str) {
        if state.combat_possible && !state.safe_combat {
            self.finding(
                location,
                FindingKind::Combat,
                &format!("{subject} without a combat guard"),
                &Abstract::default(),
            );
        }
    }

    fn check_arguments(
        &mut self,
        restricted: &[bool],
        args: &[Abstract],
        location: &Location,
        label: &str,
    ) {
        for (index, arg) in args.iter().enumerate() {
            if arg.state != ValueState::Clean && restricted.get(index).copied().unwrap_or(false) {
                self.finding(
                    location,
                    FindingKind::SecretArgument,
                    &format!("{label} argument {}", index + 1),
                    arg,
                );
            }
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
        let restricted = restricted_arguments(record, args.len());
        self.check_arguments(&restricted, args, location, &record.name);
        if active(&record.security, "IsProtectedFunction") {
            let method = record
                .namespace
                .as_deref()
                .is_some_and(|ns| self.object_types.contains(ns));
            match receiver {
                Some((_, info)) if method => {
                    if info.protected {
                        self.combat_check(
                            state,
                            location,
                            &format!("{} on a protected frame", record.name),
                        );
                    }
                }
                _ if method => {}
                _ if record.path == builtins::BUILTIN_PATH => {
                    self.combat_check(state, location, &record.name);
                }
                _ if !state.safe_combat => {
                    self.finding(
                        location,
                        FindingKind::Combat,
                        &format!("{} without a combat guard", record.name),
                        &Abstract::default(),
                    );
                }
                _ => {}
            }
        }
        if let Some((id, _)) = receiver
            && record.security.contains_key("SecretArgumentsAddAspect")
            && args.iter().any(|arg| arg.state == ValueState::Secret)
        {
            let aspects = self.aspects.entry(id).or_default();
            aspects.extend(aspect_names(&record.security["SecretArgumentsAddAspect"]));
        }
        self.api_results(record, args, state, location, receiver.map(|(id, _)| id))
    }

    /// Return values of a documented function, honoring per-slot and aspect secrecy.
    fn api_results(
        &mut self,
        record: &ApiRecord,
        args: &[Abstract],
        state: &mut State,
        location: &Location,
        receiver: Option<usize>,
    ) -> Vec<Abstract> {
        let secret_label = |slot: Option<usize>| match slot {
            Some(i) => format!("{} return {}", record.name, i + 1),
            None => format!("{} secret return", record.name),
        };
        let returns_secret = self.returns_secret(record, args, receiver);
        let base = |slot: Option<usize>| -> Option<Abstract> {
            match &returns_secret {
                Secrecy::Clean => None,
                Secrecy::Secret => Some(secret(location, &secret_label(slot))),
                Secrecy::Derived(origin) => {
                    Some(origin.clone().step(location, &secret_label(slot)))
                }
            }
        };
        if record.returns.is_empty() {
            return base(None).map(|value| vec![value]).unwrap_or_default();
        }
        let never = active(&record.security, "ReturnsNeverSecret");
        let mut results = Vec::with_capacity(record.returns.len());
        for (i, slot) in record.returns.iter().enumerate() {
            let explicit = active(&slot.security, "ConditionalSecretContents")
                || active(&slot.security, "ConditionalSecret")
                || active(&slot.security, "SecretValue");
            let secrecy = if never || active(&slot.security, "NeverSecret") {
                None
            } else if explicit {
                Some(secret(location, &secret_label(Some(i))))
            } else {
                base(Some(i))
            };
            let ty = slot
                .inner_type
                .as_deref()
                .filter(|_| slot.lua_type == "table");
            let value = if let Some(object) =
                self.struct_value(&slot.lua_type, secrecy.as_ref(), state, location, 0)
            {
                object
            } else if slot.lua_type == "AuraData" {
                let id = self.object();
                if let Some(sec) = secrecy {
                    state.opaque_objects.insert(id, sec);
                }
                Abstract::object(id)
            } else if let Some(inner) = ty {
                let item = self
                    .struct_value(inner, secrecy.as_ref(), state, location, 1)
                    .unwrap_or_else(|| secrecy.clone().unwrap_or_default());
                let arr = self.object();
                state.fields.insert((arr, ARRAY_ELEMENT.into()), item);
                Abstract::object(arr)
            } else if ty.is_none() && self.is_object_type(&slot.lua_type) {
                // Script object handles (duration, curve, formatter objects) are never
                // secret themselves; their accessors carry their own secrecy.
                Abstract::default()
            } else {
                secrecy.unwrap_or_default()
            };
            results.push(value);
        }
        results
    }

    fn is_object_type(&self, ty: &str) -> bool {
        self.object_types.contains(ty)
            || self.object_types.contains(format!("{ty}API").as_str())
            || (ty.starts_with("Lua") && ty.ends_with("Object"))
            || widgets::canonical_widget(ty).is_some()
            || ty.ends_with("ScriptObject")
    }

    /// Build a documented structure as a clean table with per-field secrecy.
    fn struct_value(
        &mut self,
        ty: &str,
        secrecy: Option<&Abstract>,
        state: &mut State,
        location: &Location,
        depth: usize,
    ) -> Option<Abstract> {
        let record = *self.structs.get(ty)?;
        if depth >= MAX_STRUCT_DEPTH {
            self.limited = true;
            return None;
        }
        let id = self.object();
        for field in &record.fields {
            let never = active(&field.security, "NeverSecret");
            let explicit = active(&field.security, "SecretValue")
                || active(&field.security, "ConditionalSecret");
            let field_secrecy = if never {
                None
            } else if explicit {
                Some(secret(
                    location,
                    &format!("{ty}.{} secret field", field.name),
                ))
            } else {
                secrecy
                    .cloned()
                    .map(|value| value.step(location, &format!("field {ty}.{}", field.name)))
            };
            let value = if let Some(nested) = self.struct_value(
                &field.lua_type,
                field_secrecy.as_ref(),
                state,
                location,
                depth + 1,
            ) {
                nested
            } else if field.lua_type == "table"
                && let Some(inner) = field.inner_type.as_deref()
                && let Some(item) =
                    self.struct_value(inner, field_secrecy.as_ref(), state, location, depth + 1)
            {
                let arr = self.object();
                state.fields.insert((arr, ARRAY_ELEMENT.into()), item);
                Abstract::object(arr)
            } else {
                field_secrecy.unwrap_or_default()
            };
            state.fields.insert((id, field.name.clone()), value);
        }
        Some(Abstract {
            truthy: None,
            ..Abstract::object(id)
        })
    }

    fn returns_secret(
        &self,
        record: &ApiRecord,
        args: &[Abstract],
        receiver: Option<usize>,
    ) -> Secrecy {
        let security = &record.security;
        if active(security, "ReturnsNeverSecret") {
            return Secrecy::Clean;
        }
        let mut unit_indices = record
            .arguments
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.lua_type.starts_with("UnitToken"))
            .map(|(i, _)| i)
            .peekable();
        let controlled = |i: usize| {
            args.get(i).is_some_and(|arg| {
                arg.state == ValueState::Clean
                    && arg
                        .literal
                        .as_deref()
                        .is_some_and(is_player_controlled_unit)
            })
        };
        let unit_identity_clean = if unit_indices.peek().is_some() {
            unit_indices.all(controlled)
        } else {
            let mut strings = record
                .arguments
                .iter()
                .enumerate()
                .filter(|(_, slot)| matches!(slot.lua_type.as_str(), "string" | "cstring"))
                .map(|(i, _)| i)
                .peekable();
            if strings.peek().is_some() {
                strings.all(controlled)
            } else {
                !args.is_empty() && (0..args.len()).all(controlled)
            }
        };
        let game_state = active(security, "SecretReturns")
            || security.iter().any(|(key, value)| {
                value != &Value::Bool(false)
                    && (key.starts_with("SecretWhen") || key.starts_with("SecretIn"))
                    && !INPUT_DEPENDENT.contains(&key.as_str())
                    && !(unit_identity_clean && UNIT_IDENTITY_PREDICATES.contains(&key.as_str()))
            });
        if game_state {
            return Secrecy::Secret;
        }
        if let Some(wanted) = security.get("SecretReturnsForAspect") {
            let held = receiver.and_then(|id| self.aspects.get(&id));
            let wanted: Vec<_> = aspect_names(wanted).collect();
            if held.is_some_and(|held| {
                held.contains("*")
                    || wanted
                        .iter()
                        .any(|aspect| aspect == "*" || held.contains(aspect))
            }) {
                return Secrecy::Secret;
            }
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
        {
            return Secrecy::Derived(origin.clone());
        }
        Secrecy::Clean
    }

    fn payload(&mut self, event: &str, location: &Location, state: &mut State) -> Vec<Abstract> {
        let Some(record) = self.events.get(event).copied().flatten() else {
            return vec![self.boundary(location, &format!("unknown event payload {event}")); 4];
        };
        let secret_event = record_secret(record);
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
            let secrecy = if active(&slot.security, "NeverSecret") || unit_token {
                None
            } else if flagged || secret_event {
                Some(secret(location, &format!("{event} payload {}", i + 1)))
            } else {
                None
            };
            let value =
                match self.struct_value(&slot.lua_type, secrecy.as_ref(), state, location, 0) {
                    Some(object) => object,
                    None => secrecy.unwrap_or_default(),
                };
            values.push(value);
        }
        values
    }

    /// One handler run per registered event, with `event` bound to its name. Many
    /// registrations fall back to a single run with merged payloads.
    fn event_runs(&self, receiver: &Receiver) -> Vec<EventRun> {
        let registered = self
            .registrations
            .get(receiver)
            .cloned()
            .unwrap_or_default();
        if registered.is_empty() {
            return vec![EventRun::Unresolved];
        }
        if registered.len() > MAX_EVENT_RUNS {
            return vec![EventRun::Merged(registered.into_iter().collect())];
        }
        registered.into_iter().map(EventRun::Single).collect()
    }

    /// The `event` argument, payload and combat safety of one handler run, with any
    /// structure payload fields written into the run's state.
    fn event_arguments(
        &mut self,
        run: &EventRun,
        location: &Location,
        state: &mut State,
    ) -> (Abstract, Vec<Abstract>) {
        let parameter = Abstract {
            event_parameter: true,
            ..Abstract::default()
        };
        match run {
            EventRun::Unresolved => (
                parameter,
                vec![self.boundary(location, "OnEvent payload cannot be resolved"); 4],
            ),
            EventRun::Merged(events) => {
                let payload = events
                    .iter()
                    .map(|event| self.payload(event, location, state))
                    .reduce(merge_values)
                    .unwrap_or_default();
                (parameter, payload)
            }
            EventRun::Single(event) => {
                let name = Abstract {
                    literal: Some(event.clone()),
                    truthy: Some(true),
                    ..parameter
                };
                (name, self.payload(event, location, state))
            }
        }
    }
}

enum EventRun {
    Unresolved,
    Single(String),
    Merged(Vec<String>),
}

/// Secrecy of a function's return values before per-slot overrides.
enum Secrecy {
    Clean,
    Secret,
    Derived(Abstract),
}

/// Keys whose secrecy depends on the secrecy of the inputs rather than game state.
const INPUT_DEPENDENT: &[&str] = &[
    "SecretWhenAnchoringSecret",
    "SecretWhenCurveSecret",
    "SecretWhenNumericFormatterSecret",
    "SecretWhenLuaTableHasSecretKeys",
];

/// Unit-identity secrecy predicates whose returns are non-secret for player-controlled units.
const UNIT_IDENTITY_PREDICATES: &[&str] = &[
    "SecretWhenUnitIdentityRestricted",
    "SecretWhenUnitNameIdentityRestricted",
];

/// Whether a literal unit token always refers to a player-controlled unit.
fn is_player_controlled_unit(token: &str) -> bool {
    token.eq_ignore_ascii_case("player")
        || token.eq_ignore_ascii_case("pet")
        || token.eq_ignore_ascii_case("vehicle")
}

/// Whether `expr` is a bare existence check on one or more known secret-predicate globals
/// (for example `issecretvalue and (...)`), which are always truthy whenever secret values exist.
fn is_secret_predicate_existence(expr: &LuaExpr, state: &State) -> bool {
    match expr {
        LuaExpr::ParenExpr(paren) => paren
            .get_expr()
            .is_some_and(|inner| is_secret_predicate_existence(&inner, state)),
        LuaExpr::NameExpr(name) => name.get_name_text().is_some_and(|text| {
            state.read(&text).is_none()
                && (ACCESS_WHEN_TRUE.contains(&text.as_str())
                    || ACCESS_WHEN_FALSE.contains(&text.as_str()))
        }),
        LuaExpr::BinaryExpr(bin)
            if bin
                .get_op_token()
                .is_some_and(|tok| tok.get_text() == "and") =>
        {
            bin.get_exprs().is_some_and(|(left, right)| {
                is_secret_predicate_existence(&left, state)
                    && is_secret_predicate_existence(&right, state)
            })
        }
        _ => false,
    }
}

/// Arguments that reject secrets for tainted callers when the receiver is unknown
/// and several widget classes document the same method: only restrictions shared by
/// every candidate are certain.
struct SharedRule {
    restricted: Vec<bool>,
    label: String,
}

impl SharedRule {
    fn new(candidates: &[&ApiRecord]) -> Self {
        let width = candidates
            .iter()
            .map(|record| record.arguments.len())
            .max()
            .unwrap_or(0);
        let restricted = (0..width)
            .map(|index| {
                candidates.iter().all(|record| {
                    restricted_arguments(record, width)
                        .get(index)
                        .copied()
                        .unwrap_or(false)
                })
            })
            .collect();
        let label = candidates
            .first()
            .map(|record| {
                if candidates.len() == 1 {
                    record.name.clone()
                } else {
                    let method = record.name.rsplit('.').next().unwrap_or(&record.name);
                    format!("*.{method}")
                }
            })
            .unwrap_or_default();
        Self { restricted, label }
    }
}

/// Which argument positions reject a secret from tainted addon code.
fn restricted_arguments(record: &ApiRecord, count: usize) -> Vec<bool> {
    let mode = record
        .security
        .get("SecretArguments")
        .and_then(Value::as_str);
    let all = matches!(mode, Some("NotAllowed" | "AllowedWhenUntainted"))
        || active(&record.security, "IsPreventingSecretValues");
    let variadic = record
        .arguments
        .last()
        .is_none_or(|slot| slot.security.contains_key("StrideIndex") || slot.name == "...");
    let width = if variadic {
        count
    } else {
        record.arguments.len().min(count)
    };
    let stride_start = record
        .arguments
        .iter()
        .position(|slot| slot.security.contains_key("StrideIndex") || slot.name == "...");
    (0..width)
        .map(|index| {
            let index = stride_start
                .filter(|&start| index >= start)
                .map_or(index, |start| {
                    start + (index - start) % (record.arguments.len() - start)
                });
            all || record
                .arguments
                .get(index)
                .is_some_and(|slot| active(&slot.security, "NeverSecret"))
        })
        .collect()
}

fn aspect_names(value: &Value) -> impl Iterator<Item = String> + '_ {
    let items: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) => map.values().collect(),
        other => vec![other],
    };
    items.into_iter().map(|item| match item {
        Value::String(name) => name.clone(),
        _ => "*".to_owned(),
    })
}

fn active(security: &BTreeMap<String, Value>, key: &str) -> bool {
    security
        .get(key)
        .is_some_and(|value| value != &Value::Bool(false))
}

/// Whether an event's payload is documented as secret, now or under a game state.
fn record_secret(record: &ApiRecord) -> bool {
    active(&record.security, "SecretPayloads")
        || record.security.iter().any(|(key, value)| {
            value != &Value::Bool(false)
                && (key.starts_with("SecretWhen") || key.starts_with("SecretIn"))
                && !INPUT_DEPENDENT.contains(&key.as_str())
        })
}

fn secret(location: &Location, label: &str) -> Abstract {
    Abstract {
        state: ValueState::Secret,
        ..Abstract::default()
    }
    .step(location, label)
}
