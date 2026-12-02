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
    rc::Rc,
};

use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaBlock, LuaCallExpr, LuaClosureExpr, LuaExpr, LuaForRangeStat,
    LuaForStat, LuaFuncStat, LuaIndexKey, LuaLiteralToken, LuaStat,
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
// Heap key for an arbitrary array element in a documented or growing sequence.
const ARRAY_ELEMENT: &str = "\0array-element";
const MAX_STRUCT_DEPTH: usize = 3;

/// Predicates whose true result proves the argument is accessible.
const ACCESS_WHEN_TRUE: &[&str] = &["canaccessvalue", "canaccesstable", "canaccessallvalues"];
/// Predicates whose false result proves the argument is accessible.
const ACCESS_WHEN_FALSE: &[&str] = &["issecretvalue", "issecrettable", "hasanysecretvalues"];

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
            .fold(Self::default(), |value, input| value.join_state(input))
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
type Page<K> = Rc<BTreeMap<(usize, K), Abstract>>;

#[derive(Debug, Clone, Default)]
struct Heap<K>(Rc<BTreeMap<usize, Page<K>>>);

impl<K: Ord + Clone> Heap<K> {
    fn get(&self, key: &(usize, K)) -> Option<&Abstract> {
        self.0.get(&(key.0 / 32))?.get(key)
    }
    fn insert(&mut self, key: (usize, K), value: Abstract) {
        let page = Rc::make_mut(&mut self.0).entry(key.0 / 32).or_default();
        Rc::make_mut(page).insert(key, value);
    }
    fn merge(&mut self, other: Self) {
        if Rc::ptr_eq(&self.0, &other.0) {
            return;
        }
        let pages = Rc::make_mut(&mut self.0);
        for (id, right) in Rc::unwrap_or_clone(other.0) {
            match pages.get_mut(&id) {
                Some(left) if !Rc::ptr_eq(left, &right) => {
                    merge_values_map(Rc::make_mut(left), Rc::unwrap_or_clone(right));
                }
                None => {
                    pages.insert(id, right);
                }
                _ => {}
            }
        }
    }
}
impl Heap<String> {
    fn object_fields(&self, id: usize) -> impl Iterator<Item = (&(usize, String), &Abstract)> {
        self.0.get(&(id / 32)).into_iter().flat_map(move |page| {
            page.range((id, String::new())..)
                .take_while(move |((obj, _), _)| *obj == id)
        })
    }
}

#[derive(Debug, Clone, Default)]
struct State {
    scopes: Vec<Scope>,
    locals: Heap<()>,
    globals: BTreeMap<String, Abstract>,
    fields: Heap<String>,
    opaque_objects: BTreeMap<usize, Abstract>,
    varargs: Vec<Abstract>,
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
            .copied()
            .and_then(|id| self.locals.get(&(id, ())))
            .or_else(|| self.globals.get(root))
            .cloned()?;
        for key in parts {
            let id = value.object?;
            value = self
                .opaque_objects
                .get(&id)
                .or_else(|| self.fields.get(&(id, key.into())))?
                .clone();
        }
        Some(value)
    }

    fn read(&self, name: &str) -> Option<Abstract> {
        self.binding(name)
            .and_then(|id| self.locals.get(&(id, ())))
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
            self.locals.insert((id, ()), value);
        }
    }

    fn assign(&mut self, name: String, value: Abstract) {
        if let Some(id) = self.binding(&name) {
            self.locals.insert((id, ()), value);
        } else {
            self.globals.insert(name, value);
        }
    }

    fn join(mut self, other: Self) -> Self {
        self.locals.merge(other.locals);
        merge_values_map(&mut self.globals, other.globals);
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
}

impl Control {
    fn next() -> Self {
        Self {
            continues: true,
            exit: None,
        }
    }

    fn merge_exits(&mut self, other: Self) {
        if let Some((state, values)) = other.exit {
            self.exit = Some(match self.exit.take() {
                Some((old, returned)) => (old.join(state), merge_values(returned, values)),
                None => (state, values),
            });
        }
    }

    fn pop_scope(&mut self, state: &mut State) {
        state.scopes.pop();
        if let Some((exited, _)) = &mut self.exit {
            exited.scopes.pop();
        }
    }

    fn finish(self, state: &mut State) -> Vec<Abstract> {
        let Some((exited, values)) = self.exit else {
            return Vec::new();
        };
        *state = if self.continues {
            std::mem::take(state).join(exited)
        } else {
            exited
        };
        values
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
    let mut namespaces = BTreeMap::new();
    let mut xml_objects = analysis.frame_environment(&options.frames, &mut state);
    for (index, unit) in units.iter().enumerate() {
        analysis.steps = 0;
        analysis.unit = index;
        state.scopes = vec![Scope::new()];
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
                        .and_then(|v| v.object)
                        .unwrap_or_else(|| analysis.object());
                    if !owner.contains('.') {
                        state
                            .globals
                            .entry(owner.clone())
                            .or_insert_with(|| Abstract::object(id));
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
    analysis.dispatch(&state, 0);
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
                state.globals.insert(owner, value.clone());
            }
            if let Some((parent, key)) = parent_key {
                let parent = *environment
                    .entry(parent.clone())
                    .or_insert_with(|| self.object());
                state.fields.insert((parent, key.clone()), value);
            }
        }
        environment
    }

    fn collect_deferred_registrations(&mut self, state: &State) {
        let count = self.functions.len();
        for index in 0..count {
            let Some(body) = self.functions[index].body.clone() else {
                continue;
            };
            let params = self.functions[index].params.clone();
            let captured = self.functions[index].captured.clone();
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
                    resolve_captured_path(&call, &body, &params, &path)
                else {
                    continue;
                };
                let Some(receiver) = state
                    .lookup_in(&captured, &resolved)
                    .and_then(|v| v.object)
                else {
                    continue;
                };
                let event = syntax::args(&call).first().and_then(syntax::literal_string);
                if let Some(event) = event {
                    self.registrations.entry(receiver).or_default().insert(event);
                } else {
                    self.dynamic_registrations.insert(receiver);
                }
            }
        }
    }

    fn dispatch(&mut self, inherited_state: &State, depth: usize) {
        let share_step_budget = depth > 0;
        for handler in std::mem::take(&mut self.handlers) {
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
                let mut detached = inherited_state.clone();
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
                            vec![self.boundary(&location, "OnEvent payload cannot be resolved"); 4]
                        });
                    args.extend(payload);
                }
                self.run_function(handler.id, args, &location, &mut detached);
                if !self.handlers.is_empty() {
                    self.dispatch(&detached, depth + 1);
                }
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

    fn tick(&mut self, location: &Location) -> bool {
        self.steps += 1;
        if self.steps <= MAX_STEPS {
            return true;
        }
        if self.steps == MAX_STEPS + 1 {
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
        result.pop_scope(state);
        result
    }

    fn statement(&mut self, stat: LuaStat, state: &mut State, location: &Location) -> Control {
        match stat {
            LuaStat::LocalStat(local) => {
                let mut values = self
                    .values(local.get_value_exprs().collect(), state)
                    .into_iter();
                for name in local
                    .get_local_name_list()
                    .filter_map(|n| n.get_name_token())
                {
                    let name = name.get_text();
                    let value = values
                        .next()
                        .unwrap_or_default()
                        .step(location, &format!("assign {name}"));
                    state.local(self.object(), name.into(), value);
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
                let mut values = self.values(exprs, state);
                values.resize_with(targets.len(), Abstract::default);
                for ((target, label), value) in targets.into_iter().zip(values).rev() {
                    self.store(target, label.as_deref(), value, state, location);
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
            result.pop_scope(&mut iteration);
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

    fn guard(&mut self, condition: &LuaExpr, state: &mut State, when_true: bool) {
        match Test::parse(condition) {
            Test::Truth(inner, positive) => self.guard(&inner, state, positive == when_true),
            Test::Logical(left, right, and) => {
                if and == when_true {
                    self.guard(&left, state, when_true);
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
        }
    }

    /// Narrow a guarded path to clean without inventing writes through unknown tables.
    fn declassify(&mut self, arg: &LuaExpr, state: &mut State, contents: bool) {
        let Some(path) = syntax::path(arg) else {
            return;
        };
        let Some(mut value) = state.lookup(&path) else {
            return;
        };
        if contents && let Some(id) = value.object {
            state.declassify(id);
        }
        value.state = ValueState::Clean;
        value.chain.clear();
        value.omitted_steps = 0;
        if let Some((parent, key)) = path.rsplit_once('.') {
            if let Some(id) = state.lookup(parent).and_then(|v| v.object) {
                state.fields.insert((id, key.into()), value);
            }
        } else {
            state.assign(path, value);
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
            LuaExpr::NameExpr(name) => name
                .get_name_text()
                .map(|name| {
                    state
                        .read(&name)
                        .unwrap_or_else(|| self.native_value(Some(name), state))
                })
                .unwrap_or_default(),
            LuaExpr::IndexExpr(index) => {
                let owner = index
                    .get_prefix_expr()
                    .map(|owner| self.value(&owner, state))
                    .unwrap_or_default();
                let key = self.index_key(index.get_index_key(), state);
                if owner.state == ValueState::Secret {
                    self.finding(&location, FindingKind::SecretOperation, "index", &owner);
                }
                let Some(id) = owner.object else {
                    if owner.state == ValueState::Clean {
                        return self.native_value(syntax::path(expr), state);
                    }
                    let detail = match key {
                        Some(k) => format!("read {k} on an unresolved object"),
                        None => "dynamic table index".into(),
                    };
                    self.boundary(&location, &detail);
                    return Abstract::default()
                        .join_state(&owner)
                        .step(&location, &detail);
                };
                let element = state.fields.get(&(id, ARRAY_ELEMENT.into()));
                let field = match key {
                    None => element
                        .cloned()
                        .unwrap_or_else(|| self.boundary(&location, "dynamic table index")),
                    Some(key) => {
                        let field = state.fields.get(&(id, key.clone())).cloned();
                        if let Some(item) = element.filter(|_| key.parse::<usize>().is_ok()) {
                            field.map_or_else(|| item.clone(), |v| v.join(item.clone()))
                        } else {
                            field
                                .or_else(|| state.opaque_objects.get(&id).cloned())
                                .unwrap_or_default()
                                .step(&location, &format!("read field {key}"))
                        }
                    }
                };
                field.join_state(&owner)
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
                let token = unary.get_op_token();
                self.operation(
                    operand,
                    &location,
                    token
                        .as_ref()
                        .map_or("unary operator", LuaAstToken::get_text),
                )
            }
            LuaExpr::BinaryExpr(binary) => {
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
            _ => self.boundary(&location, "unsupported expression"),
        }
    }

    fn operation(&mut self, value: Abstract, location: &Location, operator: &str) -> Abstract {
        if value.state != ValueState::Clean {
            self.finding(location, FindingKind::SecretOperation, operator, &value);
        }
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
            return vec![unknown];
        }
        let function = self.functions[index].clone();
        self.depth += 1;
        let previous_unit = std::mem::replace(&mut self.unit, function.unit);
        let previous_scopes = std::mem::replace(&mut state.scopes, function.captured);
        let previous_varargs = std::mem::take(&mut state.varargs);
        state.scopes.push(Scope::new());
        let mut args = args.into_iter();
        for name in function.params {
            let value = args
                .next()
                .unwrap_or_default()
                .step(location, &format!("pass parameter {name}"));
            state.local(self.object(), name, value);
        }
        if function.variadic {
            state.varargs.extend(args);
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
        let location = self.location(call);
        if !self.tick(&location) {
            return vec![self.boundary(&location, "unvisited call")];
        }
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
        let target = match (&method, &receiver, &path, &prefix) {
            (Some(method), Some(value), _, _) => value
                .object
                .and_then(|id| state.fields.get(&(id, method.clone())).cloned()),
            (_, _, Some(path), _) => state.lookup(path),
            (_, _, _, Some(expr)) => Some(self.value(expr, state)),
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
        if target.object.is_some() || target.state != ValueState::Clean {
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
        if target.native.is_none()
            && (state.binding(root).is_some() || state.globals.contains_key(root))
        {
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
            "scrubsecretvalues" if self.calls.contains_key(name) => {
                vec![Abstract::default(); args.len().max(1)]
            }
            "secretwrap" if self.calls.contains_key(name) => args
                .iter()
                .map(|_| secret(location, "secretwrap result"))
                .collect(),
            "table.insert" | "tinsert" if (2..=3).contains(&args.len()) => {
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
                    state.globals.insert(global.into(), value.clone());
                }
                vec![value]
            }
            "CreateFromMixins" | "Mixin" => self.mix(name, args, state, location),
            "loadstring" | "load" | "getmetatable" | "setfenv" | "getfenv" | "rawset"
            | "rawget" | "pcall" | "xpcall" => self.dynamic_call(state, location, name, args),
            "select" => match literal(0) {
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
            "string.find" | "string.match" | "string.gsub" | "string.gmatch" | "string.split"
            | "strfind" | "strmatch" | "gsub" | "gmatch" | "strsplit" => {
                vec![Abstract::derived(args, location, &format!("{name} result")); 4]
            }
            "tostring" | "tonumber" | "tostringall" | "string.format" | "format"
            | "string.lower" | "string.upper" | "string.sub" | "string.rep" | "string.reverse"
            | "string.len" | "string.byte" | "string.char" | "string.trim" | "string.join"
            | "string.utf8len" | "strlower" | "strupper" | "strsub" | "strlen" | "strlenutf8"
            | "strtrim" | "strjoin" | "strconcat" | "strrep" | "strrev" | "strbyte" | "strchar"
            | "math.floor" | "math.ceil" | "math.abs" | "math.max" | "math.min" | "math.sqrt"
            | "math.fmod" | "math.modf" | "floor" | "ceil" | "abs" | "max" | "min" | "sqrt"
            | "mod" => {
                vec![Abstract::derived(args, location, &format!("{name} result"))]
            }
            "tremove" | "table.remove" | "GetTime" | "debugprofilestop" | "type" => {
                vec![Abstract::default()]
            }
            "print" | "error" | "wipe" | "table.wipe" | "sort" | "table.sort" | "rawequal"
            | "collectgarbage" | "hooksecurefunc" | "geterrorhandler" => Vec::new(),
            _ => return None,
        };
        Some(results)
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
        let receiver = receiver_value.object;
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
            .unwrap_or_default()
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
        let Some(object) = target.object else {
            return self.dynamic_call(state, location, name, args);
        };
        for source in sources {
            if let Some(source_id) = source.object {
                let snapshot = state.fields.clone();
                for ((_, field), value) in snapshot.object_fields(source_id) {
                    let value = value.clone().step(location, &format!("mix in {field}"));
                    state.fields.insert((object, field.clone()), value);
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
        let base = self.return_origin(record, args, receiver.map(|(id, _)| id));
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
                state.fields.insert((id, field.name.clone()), field_value);
            }
            Abstract::object(id)
        } else if self.is_object_type(ty) {
            Abstract::default()
        } else {
            value
        };
        if inner.is_some() {
            let id = self.object();
            state.fields.insert((id, ARRAY_ELEMENT.into()), item);
            Abstract::object(id)
        } else {
            item
        }
    }

    fn return_origin(
        &self,
        record: &ApiRecord,
        args: &[Abstract],
        receiver: Option<usize>,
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
                    .map(|unit| unit_predicate_secrecy(key, unit))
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

fn resolve_captured_path(
    call: &LuaCallExpr,
    body: &LuaBlock,
    params: &[String],
    initial_path: &str,
) -> Option<String> {
    let mut current_path = initial_path.to_owned();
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
                for stat in block.get_stats().collect::<Vec<_>>().into_iter().rev() {
                    match stat {
                        LuaStat::LocalStat(local) if syntax::end(&local) <= search_before => {
                            if let Some(position) = local
                                .get_local_name_list()
                                .enumerate()
                                .find(|(_, n)| {
                                    n.get_name_token()
                                        .is_some_and(|token| token.get_text() == root)
                                })
                                .map(|(index, _)| index)
                            {
                                let target = local
                                    .get_value_exprs()
                                    .nth(position)
                                    .and_then(|expr| syntax::path(&expr))?;
                                aliased = Some((target, syntax::start(&local)));
                                break;
                            }
                        }
                        LuaStat::LocalFuncStat(func)
                            if syntax::start(&func) <= search_before
                                && func
                                    .get_local_name()
                                    .and_then(|n| n.get_name_token())
                                    .is_some_and(|token| token.get_text() == root) =>
                        {
                            return None;
                        }
                        _ => {}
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
        return (!params.iter().any(|param| param == root)).then_some(current_path);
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
