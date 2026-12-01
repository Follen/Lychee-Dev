//! Bounded, path-sensitive abstract execution for secret values and combat restrictions.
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
    encoding::Document,
    syntax,
};

/// Clean, may-be-secret, or unknown across an explicit boundary.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ValueState {
    #[default]
    Clean,
    Secret,
    Unknown,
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
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FlowReport {
    pub findings: Vec<FlowFinding>,
    pub limited: bool,
}

const MAX_STEPS: usize = 60_000;
const MAX_CALL_DEPTH: usize = 24;
const MAX_CHAIN: usize = 32;
const MAX_RESULTS: usize = 32;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Abstract {
    state: ValueState,
    truthy: Option<bool>,
    object: Option<usize>,
    callable: Option<usize>,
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
        if self.truthy != other.truthy {
            self.truthy = None;
        }
        if self.object != other.object {
            self.object = None;
        }
        if self.callable != other.callable {
            self.callable = None;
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
}

enum AssignmentTarget {
    Name(String),
    Field(Option<usize>, Option<String>),
    Unsupported,
}

type Scope = BTreeMap<String, usize>;

#[derive(Debug, Clone, Default)]
struct State {
    scopes: Vec<Scope>,
    locals: BTreeMap<usize, Abstract>,
    globals: BTreeMap<String, Abstract>,
    fields: BTreeMap<(usize, String), Abstract>,
    opaque_objects: BTreeMap<usize, Abstract>,
    opaque: Option<Abstract>,
    varargs: Vec<Abstract>,
    safe_combat: bool,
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
        fn merge<K: Ord>(left: &mut BTreeMap<K, Abstract>, right: BTreeMap<K, Abstract>) {
            for (key, value) in right {
                if let Some(existing) = left.get_mut(&key) {
                    *existing = existing.clone().join(value);
                } else {
                    left.insert(key, value);
                }
            }
        }
        merge(&mut self.locals, other.locals);
        merge(&mut self.globals, other.globals);
        merge(&mut self.fields, other.fields);
        merge(&mut self.opaque_objects, other.opaque_objects);
        if self.opaque.is_none() {
            self.opaque = other.opaque;
        }
        self.safe_combat &= other.safe_combat;
        self
    }

    fn widen(&self, value: Abstract) -> Abstract {
        match &self.opaque {
            Some(unknown) => value.join_state(unknown),
            None => value,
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

/// Analyze modeled function calls and event callbacks without executing Lua.
pub fn analyze_flow(units: &[LuaUnit], api: &[ApiRecord]) -> FlowReport {
    let docs: Vec<_> = units
        .iter()
        .map(|unit| Document::new(unit.bytes.clone()))
        .collect();
    let mut analysis = Interpreter {
        units,
        docs: &docs,
        calls: rules(api, ApiKind::Function),
        events: rules(api, ApiKind::Event),
        functions: Vec::new(),
        executed: BTreeSet::new(),
        registrations: BTreeMap::new(),
        handlers: Vec::new(),
        findings: BTreeSet::new(),
        unit: 0,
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
        analysis.unit = index;
        state.scopes = vec![Scope::new()];
        state.safe_combat = false;
        state.varargs = unit
            .namespace
            .as_ref()
            .map(|name| {
                let object = *namespaces.entry(name).or_insert_with(|| analysis.object());
                vec![
                    Abstract::default(),
                    Abstract {
                        object: Some(object),
                        ..Abstract::default()
                    },
                ]
            })
            .unwrap_or_default();
        if let Some(owner) = &unit.owner {
            let id = if owner.is_empty() {
                analysis.object()
            } else {
                *xml_objects
                    .entry(owner)
                    .or_insert_with(|| analysis.object())
            };
            let receiver = Receiver::Object(id);
            if !owner.contains('.') && !owner.is_empty() {
                state
                    .globals
                    .entry(owner.clone())
                    .or_insert_with(|| receiver.value());
            }
            state.local(analysis.object(), "self".into(), receiver.value());
            if unit.handler.as_ref().is_some_and(|handler| {
                handler
                    .rsplit('.')
                    .next()
                    .is_some_and(|tag| tag.eq_ignore_ascii_case("OnEvent"))
            }) {
                xml_callbacks.push((index, receiver));
                continue;
            }
        }
        if let Some(block) = analysis.parse_block(index) {
            analysis.block(&block, &mut state).finish(&mut state);
        }
    }
    for (receiver, callback) in std::mem::take(&mut analysis.handlers) {
        let location = analysis.function_location(callback);
        let mut args = vec![receiver.value(), Abstract::default()];
        args.extend(analysis.event_payload(&receiver, &location));
        let mut detached = state.clone();
        detached.safe_combat = false;
        analysis.run_function(callback, args, &location, &mut detached);
    }
    for (index, receiver) in xml_callbacks {
        analysis.unit = index;
        if let Some(block) = analysis.parse_block(index) {
            let location = analysis.location(&block);
            let mut detached = state.clone();
            detached.safe_combat = false;
            detached.scopes = vec![Scope::new()];
            detached.local(analysis.object(), "self".into(), receiver.value());
            detached.local(analysis.object(), "event".into(), Abstract::default());
            detached.varargs = analysis.event_payload(&receiver, &location);
            analysis.block(&block, &mut detached);
        }
    }
    let mut callback = 0;
    while callback < analysis.functions.len() && !analysis.limited {
        if !analysis.executed.contains(&callback) {
            let location = analysis.function_location(callback);
            let mut detached = state.clone();
            detached.safe_combat = false;
            let params = analysis.functions[callback]
                .closure
                .get_params_list()
                .map_or(0, |list| list.get_params().count());
            let args = if params == 0 {
                Vec::new()
            } else {
                vec![analysis.boundary(&location, "callback arguments are unknown"); MAX_RESULTS]
            };
            analysis.run_function(callback, args, &location, &mut detached);
        }
        callback += 1;
    }
    FlowReport {
        findings: analysis.findings.into_iter().collect(),
        limited: analysis.limited,
    }
}

fn rules(api: &[ApiRecord], kind: ApiKind) -> BTreeMap<&str, Option<&ApiRecord>> {
    let mut rules = BTreeMap::new();
    for record in api.iter().filter(|record| record.kind == kind) {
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
        let object = match self {
            Self::Object(id) => Some(*id),
            Self::Unresolved { .. } => None,
        };
        Abstract {
            object,
            ..Abstract::default()
        }
    }
}

struct Interpreter<'a> {
    units: &'a [LuaUnit],
    docs: &'a [Document],
    calls: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    events: BTreeMap<&'a str, Option<&'a ApiRecord>>,
    functions: Vec<Function>,
    executed: BTreeSet<usize>,
    registrations: BTreeMap<Receiver, BTreeSet<String>>,
    handlers: Vec<(Receiver, usize)>,
    findings: BTreeSet<FlowFinding>,
    unit: usize,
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

    fn finding(&mut self, location: &Location, kind: FindingKind, subject: &str, value: &Abstract) {
        let mut chain = value.chain.clone();
        let last = FlowStep {
            location: location.clone(),
            detail: subject.into(),
        };
        if chain.last() != Some(&last) {
            chain.push(last);
        }
        self.findings.insert(FlowFinding {
            kind,
            location: location.clone(),
            subject: subject.into(),
            state: value.state,
            chain,
            omitted_steps: value.omitted_steps,
        });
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
        if !self.limited {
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
                state.opaque = Some(self.boundary(&location, "remaining statements are unknown"));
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
                    state,
                    location,
                );
            }
            LuaStat::RepeatStat(stat) => {
                return self.loop_block(
                    stat.get_block(),
                    stat.get_condition_expr(),
                    state,
                    location,
                );
            }
            LuaStat::ForStat(stat) => {
                for expr in stat.get_iter_expr() {
                    self.value(&expr, state);
                }
                return self.loop_block(stat.get_block(), None, state, location);
            }
            LuaStat::ForRangeStat(stat) => {
                for expr in stat.get_expr_list() {
                    self.value(&expr, state);
                }
                return self.loop_block(stat.get_block(), None, state, location);
            }
            _ => {}
        }
        Control::next()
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

    fn loop_block(
        &mut self,
        block: Option<LuaBlock>,
        condition: Option<LuaExpr>,
        state: &mut State,
        location: &Location,
    ) -> Control {
        let unknown = self.boundary(location, "loop iterations are conservatively widened");
        let mut iteration = state.clone();
        iteration.opaque = Some(unknown.clone());
        if let Some(condition) = condition {
            self.condition(&condition, &mut iteration);
        }
        let result = self.scoped(block, &mut iteration);
        *state = std::mem::take(state).join(iteration);
        state.opaque = Some(unknown);
        Control {
            continues: true,
            returns: result.returns,
            exit_state: result.exit_state,
        }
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
                    let (yes, no) = self.branch_states(&left, state);
                    let and = token.get_text() == "and";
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
            LuaExpr::CallExpr(call) if !when_true => {
                let callee = call.get_prefix_expr().and_then(|expr| syntax::path(&expr));
                if callee.as_deref() == Some("InCombatLockdown")
                    && state.read("InCombatLockdown").is_none()
                {
                    state.safe_combat = true;
                } else if callee.as_deref() == Some("issecretvalue")
                    && state.read("issecretvalue").is_none()
                    && let Some(arg) = syntax::args(call).into_iter().next()
                    && syntax::path(&arg).is_some()
                {
                    let mut value = self.value(&arg, state);
                    value.state = ValueState::Clean;
                    value.chain.clear();
                    value.omitted_steps = 0;
                    self.write(&arg, value, state, &self.location(&arg));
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
                ..Abstract::default()
            },
            LuaExpr::NameExpr(name) => {
                let value = name.get_name_text().and_then(|name| state.read(&name));
                state.widen(
                    value.unwrap_or_else(|| self.boundary(&location, "unknown variable value")),
                )
            }
            LuaExpr::IndexExpr(index) => {
                let owner = index
                    .get_prefix_expr()
                    .map(|owner| self.value(&owner, state));
                let key = self.index_key(index.get_index_key(), state);
                if let (Some(owner), Some(key)) = (owner, key) {
                    if let Some(id) = owner.object {
                        let field = state
                            .fields
                            .get(&(id, key.clone()))
                            .cloned()
                            .unwrap_or_default();
                        let field = match state.opaque_objects.get(&id) {
                            Some(opaque) => field.join_state(opaque),
                            None => field,
                        };
                        return state.widen(
                            field
                                .join_state(&owner)
                                .step(&location, &format!("read field {key}")),
                        );
                    }
                    let detail = format!("read {key} on an unresolved object");
                    self.boundary(&location, &detail);
                    let mut value = owner;
                    value.state = ValueState::Unknown;
                    value.object = None;
                    value.callable = None;
                    return value.step(&location, &detail);
                }
                self.boundary(&location, "dynamic table index")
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
                    } else {
                        let unknown = self
                            .boundary(&location, "dynamic table constructor key")
                            .join_state(&value);
                        state.opaque_objects.insert(id, unknown);
                    }
                }
                Abstract {
                    object: Some(id),
                    ..Abstract::default()
                }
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
                self.operation(lhs.join(rhs), &location, operator)
            }
            _ => self.boundary(&location, "unsupported expression"),
        }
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
                self.value(&expr, state);
                None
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
                let unknown = self
                    .boundary(location, "dynamic table write")
                    .join_state(&value);
                state.opaque_objects.insert(id, unknown);
            }
            AssignmentTarget::Field(None, _) => {
                state.opaque = Some(
                    self.boundary(location, "write through an unresolved object")
                        .join_state(&value),
                );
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
            state.opaque = Some(unknown.clone());
            return vec![unknown; MAX_RESULTS];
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
            return vec![self.boundary(&location, "unvisited call"); MAX_RESULTS];
        }
        let prefix = call.get_prefix_expr();
        let name = prefix.as_ref().and_then(syntax::path);
        let expressions = syntax::args(call);
        let mut args = self.values(expressions.clone(), state);
        let Some(name) = name else {
            if let Some(prefix) = &prefix {
                self.value(prefix, state);
            }
            return self.dynamic_call(state, &location, "<dynamic call>", &args);
        };
        if let Some(target) = Self::bound_target(prefix.as_ref(), state) {
            if let Some(index) = target.callable {
                if call.is_colon_call()
                    && let Some(LuaExpr::IndexExpr(member)) = &prefix
                    && let Some(owner) = member.get_prefix_expr()
                {
                    args.insert(0, self.value(&owner, state));
                }
                return self.run_function(index, args, &location, state);
            }
            args.insert(0, target);
            return self.dynamic_call(state, &location, &name, &args);
        }
        if call.is_colon_call()
            && let Some((receiver, method)) = name.rsplit_once('.')
            && matches!(
                method,
                "RegisterEvent" | "RegisterUnitEvent" | "SetScript" | "HookScript"
            )
        {
            let object = prefix
                .as_ref()
                .and_then(|expr| match expr {
                    LuaExpr::IndexExpr(member) => member.get_prefix_expr(),
                    _ => None,
                })
                .and_then(|owner| Self::bound_target(Some(&owner), state))
                .and_then(|owner| owner.object);
            let receiver = object.map_or_else(
                || Receiver::Unresolved {
                    unit: self.unit,
                    name: receiver.into(),
                },
                Receiver::Object,
            );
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
                "SetScript" | "HookScript"
                    if expressions
                        .first()
                        .and_then(syntax::literal_string)
                        .as_deref()
                        == Some("OnEvent") =>
                {
                    if let Some(callback) = args.get(1).and_then(|value| value.callable) {
                        self.handlers.push((receiver, callback));
                    } else {
                        self.boundary(&location, "unresolved OnEvent handler");
                    }
                }
                _ => {}
            }
            return Vec::new();
        }
        match name.as_str() {
            "issecretvalue" | "InCombatLockdown" => return vec![Abstract::default()],
            "setmetatable" => {
                let mut unknown = self.boundary(&location, "unknown metatable");
                if let Some(object) = args.first().and_then(|arg| arg.object) {
                    state.opaque_objects.insert(object, unknown.clone());
                    unknown.object = Some(object);
                }
                return vec![unknown];
            }
            "CreateFrame" => {
                return vec![Abstract {
                    object: Some(self.object()),
                    ..Abstract::default()
                }];
            }
            "CreateFromMixins" | "Mixin" => return self.mix(&name, &args, state, &location),
            "loadstring" | "load" | "getmetatable" | "setfenv" | "getfenv" | "rawset"
            | "rawget" | "pcall" | "xpcall" => {
                return self.dynamic_call(state, &location, &name, &args);
            }
            _ => {}
        }
        if let Some(rule) = self.calls.get(name.as_str()).copied() {
            return match rule {
                Some(rule) => self.api_call(rule, &args, state, &location),
                None => {
                    self.dynamic_call(state, &location, &format!("ambiguous API {name}"), &args)
                }
            };
        }
        if call.is_colon_call()
            && let Some((_, method)) = name.rsplit_once('.')
        {
            let suffix = format!(".{method}");
            let candidates: Vec<_> = self
                .calls
                .iter()
                .filter(|(name, _)| name.ends_with(&suffix))
                .filter_map(|(_, rule)| *rule)
                .collect();
            if let Some(first) = candidates.first() {
                let mut results = self.api_call(first, &args, state, &location);
                for rule in &candidates[1..] {
                    results = merge_values(results, self.api_call(rule, &args, state, &location));
                }
                return results;
            }
        }
        self.dynamic_call(state, &location, &name, &args)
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
            (
                Abstract {
                    object: Some(self.object()),
                    ..Abstract::default()
                },
                args,
            )
        };
        let Some(object) = target.object else {
            return self.dynamic_call(state, location, name, args);
        };
        for source in sources {
            if let Some(source_id) = source.object {
                let fields: Vec<_> = state
                    .fields
                    .range((source_id, String::new())..)
                    .take_while(|((id, _), _)| *id == source_id)
                    .map(|((_, field), value)| {
                        (
                            (object, field.clone()),
                            value.clone().step(location, &format!("mix in {field}")),
                        )
                    })
                    .collect();
                state.fields.extend(fields);
                if let Some(opaque) = state.opaque_objects.get(&source_id) {
                    state.opaque_objects.insert(object, opaque.clone());
                }
            } else {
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
            state.opaque_objects.insert(id, boundary.clone());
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
        vec![value; MAX_RESULTS]
    }

    fn api_call(
        &mut self,
        record: &ApiRecord,
        args: &[Abstract],
        state: &State,
        location: &Location,
    ) -> Vec<Abstract> {
        let unrestricted = record
            .security
            .get("SecretArguments")
            .and_then(Value::as_str)
            .is_some_and(|mode| matches!(mode, "Allowed" | "AllowedAlways"));
        let restricted = (active(&record.security, "SecretArguments") && !unrestricted)
            || active(&record.security, "IsPreventingSecretValues")
            || active(&record.security, "SecretArgumentsAddAspect");
        for (index, arg) in args.iter().enumerate() {
            if arg.state != ValueState::Clean
                && (restricted
                    || record
                        .arguments
                        .get(index)
                        .is_some_and(|slot| active(&slot.security, "NeverSecret")))
            {
                self.finding(
                    location,
                    FindingKind::SecretArgument,
                    &format!("{} argument {}", record.name, index + 1),
                    arg,
                );
            }
        }
        if !state.safe_combat
            && ["IsProtectedFunction", "Restricted", "RequiresOutOfCombat"]
                .iter()
                .any(|key| active(&record.security, key))
        {
            self.finding(
                location,
                FindingKind::Combat,
                &format!("{} without a combat guard", record.name),
                &Abstract::default(),
            );
        }
        if record.returns.is_empty() && record_secret(record, "SecretReturns") {
            return vec![secret(location, &format!("{} secret return", record.name)); MAX_RESULTS];
        }
        record
            .returns
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                if !active(&slot.security, "NeverSecret")
                    && (record_secret(record, "SecretReturns")
                        || active(&slot.security, "ConditionalSecret"))
                {
                    secret(location, &format!("{} return {}", record.name, i + 1))
                } else {
                    Abstract::default()
                }
            })
            .collect()
    }

    fn payload(&mut self, event: &str, location: &Location) -> Vec<Abstract> {
        let Some(record) = self.events.get(event).copied().flatten() else {
            return vec![
                self.boundary(location, &format!("unknown event payload {event}"));
                MAX_RESULTS
            ];
        };
        if record.payload.is_empty() && record_secret(record, "SecretPayloads") {
            return vec![secret(location, &format!("{event} secret payload")); MAX_RESULTS];
        }
        record
            .payload
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                if !active(&slot.security, "NeverSecret")
                    && (record_secret(record, "SecretPayloads")
                        || active(&slot.security, "ConditionalSecret"))
                {
                    secret(location, &format!("{event} payload {}", i + 1))
                } else {
                    Abstract::default()
                }
            })
            .collect()
    }

    fn event_payload(&mut self, receiver: &Receiver, location: &Location) -> Vec<Abstract> {
        let registered = self
            .registrations
            .get(receiver)
            .cloned()
            .unwrap_or_default();
        if registered.is_empty() {
            return vec![
                self.boundary(location, "OnEvent payload cannot be resolved");
                MAX_RESULTS - 2
            ];
        }
        registered
            .iter()
            .map(|event| self.payload(event, location))
            .reduce(merge_values)
            .unwrap_or_default()
    }
}

fn active(security: &BTreeMap<String, Value>, key: &str) -> bool {
    security
        .get(key)
        .is_some_and(|value| value != &Value::Bool(false))
}

fn record_secret(record: &ApiRecord, label: &str) -> bool {
    active(&record.security, label)
        || active(&record.security, "SecretReturnsForAspect")
        || record.security.keys().any(|key| {
            (key.starts_with("SecretWhen") || key.starts_with("SecretIn"))
                && active(&record.security, key)
        })
}

fn secret(location: &Location, label: &str) -> Abstract {
    Abstract {
        state: ValueState::Secret,
        ..Abstract::default()
    }
    .step(location, label)
}
