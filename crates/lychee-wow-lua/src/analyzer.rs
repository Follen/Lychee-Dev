//! WoW syntax facts and in-memory Lua 5.1 semantic analysis.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt::Write,
    ops::Range,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use emmylua_code_analysis::{
    DiagnosticCode, DiagnosticSeveritySetting, EmmyLuaAnalysis, Emmyrc, EmmyrcLuaVersion, FileId,
    LuaSemanticDeclId, RenderLevel, file_path_to_uri, humanize_type,
};
use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaBlock, LuaCallExpr, LuaClosureExpr, LuaExpr, LuaFuncStat,
    LuaLocalFuncStat, LuaLocalName, LuaStat, LuaSyntaxTree,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    api_doc::{ApiRecord, ApiUses, analysis_definitions, export_api_definitions, is_lua_name},
    encoding::{Document, EncodingWarning},
    syntax,
    xml::Frame,
};

/// Original source location, with a one-based line and optional raw byte position.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct Location {
    pub path: String,
    pub line: usize,
    pub byte: Option<usize>,
}

/// Static declaration kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DeclarationKind {
    Function,
    LocalFunction,
    Table,
    Assignment,
    Frame,
    Template,
}

/// A declaration and its original line extent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Declaration {
    pub name: String,
    pub kind: DeclarationKind,
    pub location: Location,
    pub end_line: usize,
}

/// Meaning of an edge in the source graph.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipKind {
    Call,
    EventRegistration,
    Hook,
    Mixin,
    XmlInheritance,
    XmlHandler,
    Load,
}

/// How a target was identified.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Exact,
    Inferred,
    Ambiguous,
}

/// Originating scope and target for a syntactic or resolved relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Relationship {
    pub from: String,
    pub to: String,
    pub kind: RelationshipKind,
    pub confidence: Confidence,
    /// Byte offset in the decoded Lua unit, before mapping to XML or original encoding.
    #[serde(skip)]
    pub parser_offset: Option<usize>,
    pub location: Location,
}

/// Parser or EmmyLua diagnostic tied to original source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Diagnostic {
    pub location: Location,
    pub code: String,
    pub message: String,
    pub severity: Option<u8>,
}

/// Compact facts obtained without building a semantic workspace.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LuaFacts {
    pub declarations: Vec<Declaration>,
    pub relationships: Vec<Relationship>,
    pub diagnostics: Vec<Diagnostic>,
    pub encoding: Option<EncodingWarning>,
    /// Lexical guards from the same syntax tree as the relationships during validation.
    #[serde(skip)]
    pub guards: ExistenceGuards,
}

/// One virtual Lua source unit in TOC order, including inline handlers when present.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LuaUnit {
    pub path: String,
    pub bytes: Vec<u8>,
    pub namespace: Option<String>,
    pub inline_lines: Vec<usize>,
    pub owner: Option<String>,
    pub handler: Option<String>,
}

impl LuaUnit {
    /// Create a regular Lua file input.
    pub fn file(path: String, bytes: Vec<u8>) -> Self {
        Self {
            path,
            bytes,
            ..Self::default()
        }
    }
}

/// Semantic hover and definition information for an original source use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SymbolInfo {
    pub name: String,
    pub location: Location,
    pub type_display: String,
    pub definition: Option<Location>,
}

/// File diagnostics, symbols, and source graph in execution order.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Analysis {
    pub facts: Vec<LuaFacts>,
    pub symbols: Vec<SymbolInfo>,
    pub unresolved: Vec<Relationship>,
}

impl Analysis {
    /// Enumerate uses resolving to a declaration in this analysis.
    pub fn references<'a>(
        &'a self,
        declaration: &'a Location,
    ) -> impl Iterator<Item = &'a SymbolInfo> {
        self.symbols
            .iter()
            .filter(move |symbol| symbol.definition.as_ref() == Some(declaration))
    }
}

/// Scan Lua declarations, calls, events, hooks, mixins and parser errors.
pub fn scan_lua(path: &str, doc: &Document) -> LuaFacts {
    scan(
        path,
        doc,
        &[],
        None,
        false,
        syntax::parse(doc.text()).as_ref(),
    )
}

fn bindings(
    chunk: &emmylua_parser::LuaChunk,
    mut declare: impl FnMut(&LuaStat, String, DeclarationKind),
) -> BTreeMap<String, Vec<Range<usize>>> {
    let mut locals = BTreeMap::<String, Vec<Range<usize>>>::new();
    let mut bind = |name: &str, start, end| {
        locals.entry(name.into()).or_default().push(start..end);
    };
    for stat in chunk.descendants::<LuaStat>() {
        let scope_end = || {
            stat.syntax().parent().and_then(LuaBlock::cast).map_or_else(
                || syntax::end(&stat),
                |block| {
                    if let Some(repeat) = block.syntax().parent().and_then(LuaStat::cast)
                        && matches!(repeat, LuaStat::RepeatStat(_))
                    {
                        return syntax::end(&repeat);
                    }
                    syntax::end(&block)
                },
            )
        };
        let mut add = |name, kind| declare(&stat, name, kind);
        match &stat {
            LuaStat::FuncStat(fun) => {
                if let Some(name) = fun
                    .get_func_name()
                    .and_then(|var| syntax::path(&var.to_expr()))
                {
                    add(name, DeclarationKind::Function);
                }
            }
            LuaStat::LocalFuncStat(fun) => {
                if let Some(name) = fun.get_local_name().and_then(|name| name.get_name_token()) {
                    bind(name.get_text(), syntax::start(&stat), scope_end());
                    add(name.get_text().into(), DeclarationKind::LocalFunction);
                }
            }
            LuaStat::AssignStat(assign) => {
                let (vars, exprs) = assign.get_var_and_expr_list();
                for (index, var) in vars.into_iter().enumerate() {
                    if let Some(name) = syntax::path(&var.to_expr()) {
                        add(
                            name,
                            declaration_kind(exprs.get(index), DeclarationKind::Function),
                        );
                    }
                }
            }
            LuaStat::LocalStat(local) => {
                let exprs: Vec<_> = local.get_value_exprs().collect();
                for (index, name) in local.get_local_name_list().enumerate() {
                    if let Some(token) = name.get_name_token() {
                        bind(token.get_text(), syntax::end(&stat), scope_end());
                        add(
                            token.get_text().into(),
                            declaration_kind(exprs.get(index), DeclarationKind::LocalFunction),
                        );
                    }
                }
            }
            LuaStat::ForStat(numeric) => {
                if let (Some(name), Some(body)) = (numeric.get_var_name(), numeric.get_block()) {
                    bind(name.get_text(), syntax::start(&body), syntax::end(&body));
                }
            }
            LuaStat::ForRangeStat(generic) => {
                if let Some(body) = generic.get_block() {
                    for name in generic.get_var_name_list() {
                        bind(name.get_text(), syntax::start(&body), syntax::end(&body));
                    }
                }
            }
            _ => {}
        }
    }
    for closure in chunk.descendants::<LuaClosureExpr>() {
        let Some(body) = closure.get_block() else {
            continue;
        };
        let (start, end) = (syntax::start(&body), syntax::end(&body));
        if let Some(params) = closure.get_params_list() {
            for name in params
                .get_params()
                .filter_map(|param| param.get_name_token())
            {
                bind(name.get_text(), start, end);
            }
        }
        if let Some(function) = closure.syntax().parent().and_then(LuaFuncStat::cast)
            && let Some(LuaExpr::IndexExpr(index)) =
                function.get_func_name().map(|var| var.to_expr())
            && index
                .get_index_token()
                .is_some_and(|token| token.get_text() == ":")
        {
            bind("self", start, end);
        }
    }
    locals
}

fn scan(
    path: &str,
    doc: &Document,
    lines: &[usize],
    handler: Option<&str>,
    collect_guards: bool,
    tree: Result<&LuaSyntaxTree, &usize>,
) -> LuaFacts {
    let location = |offset| source_location(path, doc, lines, offset);
    let mut output = LuaFacts {
        encoding: doc.warning(),
        ..LuaFacts::default()
    };
    let tree = match tree {
        Ok(tree) => tree,
        Err(offset) => {
            output.diagnostics.push(Diagnostic {
                location: location(*offset),
                code: "syntax-limit".into(),
                message: syntax::COMPLEXITY_LIMIT.into(),
                severity: Some(1),
            });
            return output;
        }
    };
    for err in tree.get_errors() {
        output.diagnostics.push(Diagnostic {
            location: location(u32::from(err.range.start()) as usize),
            code: "syntax-error".into(),
            message: err.message.clone(),
            severity: Some(1),
        });
    }
    let chunk = tree.get_chunk_node();
    if collect_guards {
        output.guards = ExistenceGuards::collect(&chunk);
    }
    let locals = bindings(&chunk, |stat, name, kind| {
        output.declarations.push(Declaration {
            name,
            kind,
            location: location(syntax::start(stat)),
            end_line: location(syntax::end(stat)).line,
        });
    });
    for call in chunk.descendants::<LuaCallExpr>() {
        let offset = syntax::start(&call);
        let local_receiver = |target: &str| {
            let root = target.split('.').next().unwrap_or(target);
            locals
                .get(root)
                .is_some_and(|ranges| ranges.iter().any(|range| range.contains(&offset)))
        };
        let callee = call.get_prefix_expr().and_then(|expr| syntax::path(&expr));
        let from = call
            .syntax()
            .ancestors()
            .skip(1)
            .find_map(scope_name)
            .unwrap_or_else(|| handler.unwrap_or("<file>").into());
        let mut edge = |to, kind, confidence| {
            output.relationships.push(Relationship {
                from: from.clone(),
                to,
                kind,
                confidence,
                location: location(offset),
                parser_offset: (kind == RelationshipKind::Call).then_some(offset),
            })
        };
        let Some(callee) = callee else {
            edge(
                call.get_prefix_expr()
                    .map_or_else(|| "<dynamic>".into(), |e| e.syntax().text().to_string()),
                RelationshipKind::Call,
                Confidence::Ambiguous,
            );
            continue;
        };
        let leaf = callee.rsplit('.').next().unwrap_or(&callee);
        let confidence = if matches!(
            callee.as_str(),
            "loadstring" | "load" | "getfenv" | "setfenv" | "setmetatable" | "getmetatable"
        ) {
            Confidence::Ambiguous
        } else if call.is_colon_call() || local_receiver(&callee) {
            Confidence::Inferred
        } else {
            Confidence::Exact
        };
        edge(callee.clone(), RelationshipKind::Call, confidence);
        let args = syntax::args(&call);
        let string = |index: usize| args.get(index).and_then(syntax::literal_string);
        match leaf {
            "RegisterEvent" | "RegisterUnitEvent" => {
                if let Some(event) = string(0) {
                    edge(
                        event,
                        RelationshipKind::EventRegistration,
                        Confidence::Exact,
                    );
                } else {
                    edge(
                        "<dynamic event>".into(),
                        RelationshipKind::EventRegistration,
                        Confidence::Ambiguous,
                    );
                }
            }
            "hooksecurefunc" => {
                if let Some(target) = string(0) {
                    edge(target, RelationshipKind::Hook, Confidence::Exact);
                } else if let Some(method) = string(1)
                    && let Some(owner) = args.first().and_then(syntax::path)
                {
                    let confidence = if local_receiver(&owner) {
                        Confidence::Inferred
                    } else {
                        Confidence::Exact
                    };
                    edge(
                        format!("{owner}.{method}"),
                        RelationshipKind::Hook,
                        confidence,
                    );
                } else {
                    edge(
                        "<dynamic hook>".into(),
                        RelationshipKind::Hook,
                        Confidence::Ambiguous,
                    );
                }
            }
            "HookScript" => {
                edge(
                    string(0).map_or_else(
                        || "<dynamic hook>".into(),
                        |script| {
                            callee
                                .strip_suffix(".HookScript")
                                .map_or(script.clone(), |owner| format!("{owner}.{script}"))
                        },
                    ),
                    RelationshipKind::Hook,
                    if string(0).is_some() {
                        Confidence::Inferred
                    } else {
                        Confidence::Ambiguous
                    },
                );
            }
            "CreateFromMixins" | "Mixin" => {
                let assignee = if leaf == "Mixin" {
                    args.first().and_then(syntax::path)
                } else {
                    call.syntax()
                        .parent()
                        .and_then(LuaStat::cast)
                        .and_then(first_binding)
                };
                let origin = assignee.unwrap_or_else(|| from.clone());
                for base in args.iter().skip(usize::from(leaf == "Mixin")) {
                    output.relationships.push(Relationship {
                        from: origin.clone(),
                        to: syntax::path(base).unwrap_or_else(|| "<dynamic mixin>".into()),
                        kind: RelationshipKind::Mixin,
                        confidence: if syntax::path(base).is_some() {
                            Confidence::Inferred
                        } else {
                            Confidence::Ambiguous
                        },
                        location: location(offset),
                        parser_offset: None,
                    });
                }
            }
            _ => {}
        }
    }
    output
}

fn declaration_kind(expr: Option<&LuaExpr>, function: DeclarationKind) -> DeclarationKind {
    match expr {
        Some(LuaExpr::ClosureExpr(_)) => function,
        Some(LuaExpr::TableExpr(_)) => DeclarationKind::Table,
        _ => DeclarationKind::Assignment,
    }
}

fn scope_name(node: emmylua_parser::LuaSyntaxNode) -> Option<String> {
    if let Some(fun) = LuaFuncStat::cast(node.clone()) {
        return fun
            .get_func_name()
            .and_then(|var| syntax::path(&var.to_expr()));
    }
    if let Some(fun) = LuaLocalFuncStat::cast(node.clone()) {
        return fun
            .get_local_name()?
            .get_name_token()
            .map(|token| token.get_text().into());
    }
    if emmylua_parser::LuaClosureExpr::cast(node.clone()).is_some() {
        return node
            .parent()
            .and_then(LuaStat::cast)
            .and_then(first_binding);
    }
    None
}

fn first_binding(stat: LuaStat) -> Option<String> {
    match stat {
        LuaStat::LocalStat(local) => local
            .get_local_name_list()
            .next()?
            .get_name_token()
            .map(|name| name.get_text().into()),
        LuaStat::AssignStat(assign) => {
            syntax::path(&assign.get_var_and_expr_list().0.first()?.to_expr())
        }
        _ => None,
    }
}

pub(crate) fn source_location(
    path: &str,
    doc: &Document,
    lines: &[usize],
    offset: usize,
) -> Location {
    let line = doc.line(offset);
    Location {
        path: path.into(),
        line: lines.get(line - 1).copied().unwrap_or(line),
        byte: lines.is_empty().then(|| doc.raw_offset(offset)),
    }
}

mod environment;
pub use environment::{GlobalEnv, collect_global_writes, lua_environment};

/// Direct existence tests, keyed by the source ranges where they apply.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExistenceGuards(Vec<(Range<usize>, String)>);

impl ExistenceGuards {
    /// Whether the exact path was tested before this source position.
    pub fn is_guarded(&self, offset: usize, path: &str) -> bool {
        self.0
            .iter()
            .any(|(range, name)| name == path && range.contains(&offset))
    }

    fn record(&mut self, expr: &LuaExpr, range: Range<usize>) {
        if let Some(path) = syntax::path(expr) {
            self.0
                .push((syntax::start(expr)..syntax::end(expr), path.clone()));
            self.0.push((range, path));
        } else if let LuaExpr::BinaryExpr(bin) = expr
            && let (Some(op), Some((left, right))) = (bin.get_op_token(), bin.get_exprs())
        {
            if op.get_text() == "and" {
                self.record(&left, range.clone());
                self.record(&right, range);
            } else if op.get_text() == "=="
                && syntax::literal_string(&right).as_deref() == Some("function")
                && let LuaExpr::CallExpr(call) = left
                && call
                    .get_prefix_expr()
                    .and_then(|p| syntax::path(&p))
                    .as_deref()
                    == Some("type")
                && let [arg] = syntax::args(&call).as_slice()
                && let Some(path) = syntax::path(arg)
            {
                self.0
                    .push((syntax::start(arg)..syntax::end(arg), path.clone()));
                self.0.push((range, path));
            }
        }
    }

    fn collect(chunk: &emmylua_parser::LuaChunk) -> Self {
        let mut guards = Self::default();
        for stat in chunk.descendants::<emmylua_parser::LuaIfStat>() {
            for (cond, block) in std::iter::once((stat.get_condition_expr(), stat.get_block()))
                .chain(
                    stat.get_all_clause()
                        .map(|c| (c.get_condition_expr(), c.get_block())),
                )
            {
                if let (Some(cond), Some(body)) = (cond, block) {
                    guards.record(&cond, syntax::start(&body)..syntax::end(&body));
                }
            }
            if let Some(LuaExpr::UnaryExpr(test)) = stat.get_condition_expr()
                && test.get_op_token().is_some_and(|op| op.get_text() == "not")
                && let Some(path) = test.get_expr().as_ref().and_then(syntax::path)
                && stat.get_block().is_some_and(|body| {
                    matches!(body.get_stats().last(), Some(LuaStat::ReturnStat(_)))
                })
                && let Some(parent) = stat.syntax().parent().and_then(LuaBlock::cast)
            {
                guards
                    .0
                    .push((syntax::start(&test)..syntax::end(&test), path.clone()));
                guards
                    .0
                    .push((syntax::end(&stat)..syntax::end(&parent), path));
            }
        }
        for bin in chunk.descendants::<emmylua_parser::LuaBinaryExpr>() {
            if bin.get_op_token().is_some_and(|op| op.get_text() == "and")
                && let Some((left, right)) = bin.get_exprs()
            {
                guards.record(&left, syntax::start(&right)..syntax::end(&right));
            }
        }
        guards
    }
}

fn lexical_binding(
    locals: &BTreeMap<String, Vec<Range<usize>>>,
    name: &str,
    at: usize,
) -> Option<usize> {
    locals
        .get(name)?
        .iter()
        .filter(|r| r.contains(&at))
        .map(|r| r.start)
        .max()
}

/// Policy for unresolved bare Lua names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GlobalsMode {
    #[default]
    Advisory,
    Strict,
}

/// Decoded addon units and their original (pre-rewrite) syntax trees in load order.
pub struct ParsedLua<'a> {
    units: &'a [LuaUnit],
    docs: Vec<Document>,
    trees: Vec<Result<LuaSyntaxTree, usize>>,
}

impl<'a> ParsedLua<'a> {
    pub fn new(units: &'a [LuaUnit]) -> Self {
        let docs: Vec<_> = units
            .iter()
            .map(|unit| Document::new(unit.bytes.clone()))
            .collect();
        let trees = docs.iter().map(|doc| syntax::parse(doc.text())).collect();
        Self { units, docs, trees }
    }

    pub fn referenced_names(&self, frames: &[Frame]) -> BTreeSet<String> {
        collect_referenced_idents(&self.trees, frames)
    }

    fn unit_facts(&self, index: usize) -> LuaFacts {
        let unit = &self.units[index];
        scan(
            &unit.path,
            &self.docs[index],
            &unit.inline_lines,
            unit.handler.as_deref(),
            true,
            self.trees[index].as_ref(),
        )
    }

    pub fn check_load_order(&self, include: impl Fn(&LuaUnit) -> bool) -> Vec<LoadOrderIssue> {
        check_parsed_load_order(self, include)
    }
}

fn unit_facts_key(unit: &LuaUnit) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(unit.path.as_bytes());
    hasher.update(&[0]);
    if let Some(handler) = &unit.handler {
        hasher.update(handler.as_bytes());
    }
    hasher.update(&[0]);
    for &line in &unit.inline_lines {
        hasher.update(&(line as u64).to_le_bytes());
    }
    hasher.update(&[0]);
    hasher.update(&unit.bytes);
    hasher.finalize()
}

struct UnitFactsCache {
    map: HashMap<blake3::Hash, Arc<LuaFacts>>,
    order: VecDeque<blake3::Hash>,
}

impl UnitFactsCache {
    const MAX_ENTRIES: usize = 512;

    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: &blake3::Hash) -> Option<Arc<LuaFacts>> {
        self.map.get(key).map(Arc::clone)
    }

    fn insert(&mut self, key: blake3::Hash, facts: Arc<LuaFacts>) {
        if self.map.contains_key(&key) {
            return;
        }
        if self.order.len() >= Self::MAX_ENTRIES
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(key);
        self.map.insert(key, facts);
    }
}

static UNIT_FACTS_CACHE: OnceLock<Mutex<UnitFactsCache>> = OnceLock::new();

/// Original declarations, relationships and guards for a standalone or inline load unit.
pub fn scan_unit_facts(unit: &LuaUnit) -> LuaFacts {
    let key = unit_facts_key(unit);
    let cache = UNIT_FACTS_CACHE.get_or_init(|| Mutex::new(UnitFactsCache::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&key)
    {
        return (*hit).clone();
    }
    let doc = Document::new(unit.bytes.clone());
    let facts = scan(
        &unit.path,
        &doc,
        &unit.inline_lines,
        unit.handler.as_deref(),
        true,
        syntax::parse(doc.text()).as_ref(),
    );
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, Arc::new(facts.clone()));
    }
    facts
}

/// Immutable API records and the complete EmmyLua definitions generated from them.
#[derive(Debug, Default)]
pub struct PreparedApi {
    records: Vec<ApiRecord>,
    definitions: OnceLock<String>,
    locations: OnceLock<HashMap<String, usize>>,
}

impl PreparedApi {
    pub fn new(records: Vec<ApiRecord>) -> Self {
        Self {
            records,
            definitions: OnceLock::new(),
            locations: OnceLock::new(),
        }
    }

    pub fn records(&self) -> &[ApiRecord] {
        &self.records
    }

    fn record_by_name(&self, name: &str) -> Option<&ApiRecord> {
        let index = self.locations.get_or_init(|| {
            let mut map = HashMap::with_capacity(self.records.len());
            for (i, rec) in self.records.iter().enumerate() {
                map.insert(rec.name.clone(), i);
            }
            map
        });
        self.records.get(*index.get(name)?)
    }
}

struct ReusableEmmyEngine {
    engine: EmmyLuaAnalysis,
    root: PathBuf,
    api_id: Option<FileId>,
    last_api_hash: Option<blake3::Hash>,
    last_sources: Vec<(PathBuf, blake3::Hash, FileId)>,
}

impl ReusableEmmyEngine {
    fn new() -> Self {
        let mut engine = EmmyLuaAnalysis::new();
        let mut config = Emmyrc::default();
        config.runtime.version = EmmyrcLuaVersion::Lua51;
        engine.update_config(Arc::new(config));
        engine.init_std_lib(None);
        let root = std::env::temp_dir().join("lycheedev-virtual");
        engine.add_main_workspace(root.clone());
        Self {
            engine,
            root,
            api_id: None,
            last_api_hash: None,
            last_sources: Vec::new(),
        }
    }
}

static EMMY_POOL: OnceLock<Mutex<Vec<ReusableEmmyEngine>>> = OnceLock::new();

fn acquire_emmy_engine() -> ReusableEmmyEngine {
    let pool = EMMY_POOL.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut guard) = pool.lock()
        && let Some(engine) = guard.pop()
    {
        return engine;
    }
    ReusableEmmyEngine::new()
}

fn release_emmy_engine(engine: ReusableEmmyEngine) {
    let pool = EMMY_POOL.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut guard) = pool.lock()
        && guard.len() < 2
    {
        guard.push(engine);
    }
}

/// Original source uses whose declarations belong to this addon's load closure.
pub type AddonBindings = BTreeMap<Location, BTreeSet<String>>;

/// Analyze addon units against a snapshot in an in-memory workspace.
#[derive(Debug, Default)]
pub struct WowLuaAnalyzer {
    api: Arc<PreparedApi>,
    frames: Vec<Frame>,
    env: GlobalEnv,
    globals_mode: GlobalsMode,
}

impl WowLuaAnalyzer {
    /// Prepare the metadata used by each analysis.
    pub fn new(api: Vec<ApiRecord>, frames: Vec<Frame>) -> Self {
        Self::with_environment(api, frames, GlobalEnv::default())
    }

    /// Prepare an analyzer with additional snapshot and addon globals.
    pub fn with_environment(api: Vec<ApiRecord>, frames: Vec<Frame>, env: GlobalEnv) -> Self {
        Self::with_prepared_api(Arc::new(PreparedApi::new(api)), frames, env)
    }

    /// Share an immutable API across independent semantic workspaces.
    pub fn with_prepared_api(api: Arc<PreparedApi>, frames: Vec<Frame>, env: GlobalEnv) -> Self {
        Self {
            api,
            frames,
            env,
            globals_mode: GlobalsMode::default(),
        }
    }

    /// Select the reporting severity for an unresolved bare global.
    pub fn with_globals_mode(mut self, mode: GlobalsMode) -> Self {
        self.globals_mode = mode;
        self
    }

    /// Replace the snapshot and addon globals supplied to the analyzer.
    pub fn with_env(self, env: GlobalEnv) -> Self {
        Self { env, ..self }
    }

    pub fn environment(&self) -> &GlobalEnv {
        &self.env
    }

    /// Recover ownership of the environment after compiling the addon.
    pub fn into_environment(self) -> GlobalEnv {
        self.env
    }

    /// Run the parser and EmmyLua in virtual files without writing a workspace.
    pub fn analyze(&self, units: &[LuaUnit]) -> Analysis {
        let parsed = ParsedLua::new(units);
        let referenced = parsed.referenced_names(&self.frames);
        self.analyze_parsed(&parsed, &referenced, None).0
    }

    /// Full analysis renders hover records. A binding filter requests only the matching
    /// addon-defined uses needed to check API shadowing, alongside the same facts and diagnostics.
    pub fn analyze_parsed(
        &self,
        parsed: &ParsedLua<'_>,
        referenced: &BTreeSet<String>,
        binding_filter: Option<&dyn Fn(&str) -> bool>,
    ) -> (Analysis, AddonBindings) {
        let mut bindings = AddonBindings::new();
        let units = parsed.units;
        if units.is_empty() {
            return (Analysis::default(), bindings);
        }
        let addon_paths: BTreeSet<_> = units.iter().map(|u| u.path.as_str()).collect();
        let docs = &parsed.docs;
        let mut output = Analysis::default();
        let mut slot = acquire_emmy_engine();
        let mut config = Emmyrc::default();
        config.runtime.version = EmmyrcLuaVersion::Lua51;
        config
            .diagnostics
            .globals
            .extend(referenced.intersection(&self.env.global_strings).cloned());
        config.diagnostics.severity.insert(
            DiagnosticCode::UndefinedGlobal,
            match self.globals_mode {
                GlobalsMode::Advisory => DiagnosticSeveritySetting::Information,
                GlobalsMode::Strict => DiagnosticSeveritySetting::Error,
            },
        );
        use DiagnosticCode as D;
        config.diagnostics.disable = D::all()
            .iter()
            .copied()
            .filter(|code| {
                !matches!(
                    code,
                    D::UndefinedGlobal | D::SyntaxError | D::EnumValueMismatch
                )
            })
            .collect();
        slot.engine.update_config(Arc::new(config));
        let root = slot.root.clone();
        let api = self.api.records();
        let mut extra_defs = String::new();
        self.env
            .append_definitions(api, referenced, &mut extra_defs);
        let mut sources = semantic_sources(parsed, &self.frames, api, &self.env, &mut extra_defs);
        let mut defs = if binding_filter.is_some() {
            let uses = ApiUses::new(
                docs.iter()
                    .map(Document::text)
                    .chain(
                        units
                            .iter()
                            .flat_map(|unit| unit.owner.iter().chain(&unit.handler))
                            .map(String::as_str),
                    )
                    .chain([extra_defs.as_str()]),
                referenced,
            );
            analysis_definitions(api, &uses)
        } else {
            self.api
                .definitions
                .get_or_init(|| export_api_definitions(api))
                .clone()
        };
        defs.push_str(&extra_defs);
        let api_hash = blake3::hash(defs.as_bytes());
        if slot.last_api_hash != Some(api_hash) {
            slot.api_id = slot
                .engine
                .update_file_by_path(&root.join("api.d.lua"), Some(defs));
            slot.last_api_hash = Some(api_hash);
        }
        let api_id = slot.api_id;
        let paths: Vec<PathBuf> = (0..units.len())
            .map(|i| root.join(format!("source_{i}.lua")))
            .collect();
        let mut ids = HashMap::with_capacity(units.len());
        let mut stale_ids = Vec::new();
        let mut changed_ids = Vec::new();
        let mut new_sources = Vec::with_capacity(units.len());
        for (index, (path, source)) in paths.iter().zip(&mut sources).enumerate() {
            let text_hash = blake3::hash(source.text.as_bytes());
            if let Some((prev_path, prev_hash, prev_id)) = slot.last_sources.get(index)
                && prev_path == path
                && *prev_hash == text_hash
            {
                ids.insert(*prev_id, index);
                new_sources.push((prev_path.clone(), *prev_hash, *prev_id));
                source.text.clear();
                continue;
            }
            if let Some((_, _, prev_id)) = slot.last_sources.get(index) {
                stale_ids.push(*prev_id);
            }
            if let Some(uri) = file_path_to_uri(path) {
                let id = slot
                    .engine
                    .compilation
                    .get_db_mut()
                    .get_vfs_mut()
                    .set_file_content(&uri, Some(std::mem::take(&mut source.text)));
                ids.insert(id, index);
                changed_ids.push(id);
                new_sources.push((path.clone(), text_hash, id));
            }
        }
        for (old_path, _, old_id) in slot.last_sources.iter().skip(units.len()) {
            if let Some(uri) = file_path_to_uri(old_path) {
                slot.engine
                    .compilation
                    .get_db_mut()
                    .get_vfs_mut()
                    .set_file_content(&uri, None);
                stale_ids.push(*old_id);
            }
        }
        slot.last_sources = new_sources;
        if !stale_ids.is_empty() {
            slot.engine.compilation.remove_index(stale_ids);
        }
        if !changed_ids.is_empty() {
            slot.engine.compilation.update_index(changed_ids);
        }
        let engine = &slot.engine;
        for (index, (unit, doc)) in units.iter().zip(docs).enumerate() {
            let mut facts = parsed.unit_facts(index);

            let Some(id) = file_path_to_uri(&paths[index]).and_then(|uri| engine.get_file_id(&uri))
            else {
                output.facts.push(facts);
                continue;
            };
            let location_at = |offset| {
                source_location(
                    &unit.path,
                    doc,
                    &unit.inline_lines,
                    sources[index].original(offset),
                )
            };
            let Some(model) = engine.compilation.get_semantic_model(id) else {
                output.facts.push(facts);
                continue;
            };
            let document = model.get_document();
            for diag in engine
                .diagnose_file(id, Default::default())
                .unwrap_or_default()
            {
                let position = diag.range.start;
                let Some(offset) =
                    document.get_offset(position.line as usize, position.character as usize)
                else {
                    continue;
                };
                let offset = u32::from(offset) as usize;
                if sources[index].generated(offset) {
                    continue;
                }
                let orig_offset = sources[index].original(offset);
                let location = source_location(&unit.path, doc, &unit.inline_lines, orig_offset);
                let code = serde_json::to_value(diag.code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default();
                if !matches!(
                    code.as_str(),
                    "undefined-global" | "syntax-error" | "enum-value-mismatch"
                ) {
                    continue;
                }
                if code == "syntax-error"
                    && facts
                        .diagnostics
                        .iter()
                        .any(|diag| diag.code == code && diag.location.line == location.line)
                {
                    continue;
                }
                facts.diagnostics.push(Diagnostic {
                    location,
                    code,
                    message: diag.message,
                    severity: diag.severity.and_then(|level| {
                        serde_json::to_value(level)
                            .ok()?
                            .as_u64()
                            .and_then(|n| u8::try_from(n).ok())
                    }),
                });
            }
            let undefined_lines: BTreeSet<_> = facts
                .diagnostics
                .iter()
                .filter(|diag| diag.code == "undefined-global")
                .map(|diag| diag.location.line)
                .collect();
            let mut resolved_calls = BTreeSet::new();
            for expr in model.get_root().descendants::<LuaExpr>() {
                let Some(name) = (match &expr {
                    LuaExpr::NameExpr(_) | LuaExpr::IndexExpr(_) => syntax::path(&expr),
                    _ => None,
                }) else {
                    continue;
                };
                let offset = syntax::start(&expr);
                if sources[index].generated(offset) {
                    continue;
                }
                let location = location_at(offset);
                let want_binding = binding_filter.is_some_and(|filter| filter(&name));
                if binding_filter.is_some()
                    && !want_binding
                    && !undefined_lines.contains(&location.line)
                {
                    continue;
                }
                let Some(info) = model.get_semantic_info(expr.syntax().clone().into()) else {
                    continue;
                };
                if info.semantic_decl.is_some() && undefined_lines.contains(&location.line) {
                    resolved_calls.insert((location.line, name.clone()));
                }
                if binding_filter.is_some() && !want_binding {
                    continue;
                }
                let definition = info.semantic_decl.and_then(|decl| {
                    let (fid, offset) = declaration_offset(decl)?;
                    if Some(fid) == api_id {
                        let api = self.api.record_by_name(name.as_str())?;
                        return Some(Location {
                            path: api.path.clone(),
                            line: api.line,
                            byte: None,
                        });
                    }
                    let target = *ids.get(&fid)?;
                    let target_unit = &units[target];
                    Some(source_location(
                        &target_unit.path,
                        &docs[target],
                        &target_unit.inline_lines,
                        sources[target].original(offset),
                    ))
                });
                if binding_filter.is_some() {
                    if definition.is_some_and(|loc| addon_paths.contains(loc.path.as_str())) {
                        bindings.entry(location).or_default().insert(name);
                    }
                } else {
                    output.symbols.push(SymbolInfo {
                        name,
                        location,
                        definition,
                        type_display: humanize_type(model.get_db(), &info.typ, RenderLevel::Brief),
                    });
                }
            }
            for decl in model.get_root().descendants::<LuaLocalName>() {
                if let Some(token) = decl.get_name_token()
                    && binding_filter.is_none_or(|filter| filter(token.get_text()))
                    && let Some(info) = model.get_semantic_info(token.syntax().clone().into())
                    && !sources[index].generated(syntax::start(&decl))
                {
                    let location =
                        location_at(u32::from(token.syntax().text_range().start()) as usize);
                    if binding_filter.is_some() {
                        bindings
                            .entry(location)
                            .or_default()
                            .insert(token.get_text().into());
                    } else {
                        output.symbols.push(SymbolInfo {
                            name: token.get_text().into(),
                            definition: Some(location.clone()),
                            location,
                            type_display: humanize_type(
                                model.get_db(),
                                &info.typ,
                                RenderLevel::Brief,
                            ),
                        });
                    }
                }
            }
            output.unresolved.extend(
                facts
                    .relationships
                    .iter()
                    .filter(|edge| {
                        edge.confidence == Confidence::Ambiguous
                            || (edge.kind == RelationshipKind::Call
                                && !resolved_calls.contains(&(edge.location.line, edge.to.clone()))
                                && undefined_lines.contains(&edge.location.line))
                    })
                    .cloned(),
            );
            output.facts.push(facts);
        }
        release_emmy_engine(slot);
        (output, bindings)
    }
}

fn collect_referenced_idents(
    trees: &[Result<LuaSyntaxTree, usize>],
    frames: &[Frame],
) -> BTreeSet<String> {
    let mut idents = BTreeSet::new();
    for frame in frames {
        if let Some(name) = &frame.name {
            idents.insert(name.clone());
        }
        if let Some(parent) = &frame.parent {
            idents.insert(parent.clone());
        }
        idents.extend(frame.inherits.iter().cloned());
        idents.extend(frame.mixins.iter().cloned());
    }
    for tree in trees.iter().flatten() {
        for expr in tree.get_chunk_node().descendants::<LuaExpr>() {
            match &expr {
                LuaExpr::NameExpr(name) => {
                    if let Some(text) = name.get_name_text() {
                        idents.insert(text);
                    }
                }
                LuaExpr::LiteralExpr(_) => {
                    if let Some(s) = syntax::literal_string(&expr) {
                        for part in s.split(',').map(str::trim) {
                            if is_lua_name(part) {
                                idents.insert(part.to_owned());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    idents
}

/// A top-level read or call that runs before the target is assigned in TOC load order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadOrderIssue {
    pub path: String,
    pub line: usize,
    pub detail: String,
}

/// Check top-level execution across Lua units in TOC order for reads of `ns` fields
/// or calls to addon globals before they are defined.
pub fn check_load_order(units: &[LuaUnit]) -> Vec<LoadOrderIssue> {
    ParsedLua::new(units).check_load_order(|_| true)
}

fn check_parsed_load_order(
    parsed: &ParsedLua<'_>,
    include: impl Fn(&LuaUnit) -> bool,
) -> Vec<LoadOrderIssue> {
    let mut accesses = Vec::new();
    let mut definitions = vec![BTreeMap::new()];
    for (index, ((unit, doc), tree)) in parsed
        .units
        .iter()
        .zip(&parsed.docs)
        .zip(&parsed.trees)
        .enumerate()
        .filter(|(_, ((unit, _), _))| include(unit))
    {
        let Ok(tree) = tree else {
            continue;
        };
        let chunk = tree.get_chunk_node();
        let Some(block) = chunk.get_block() else {
            continue;
        };
        let mut ctx = LoadOrderCtx {
            unit,
            index,
            doc,
            accesses: &mut accesses,
            definitions: &mut definitions,
            ns_var: find_ns_var(&block),
            guards: ExistenceGuards::collect(&chunk),
            locals: bindings(&chunk, |_, _, _| {}),
        };
        ctx.walk_block(&block);
    }
    let mut first_write = BTreeMap::new();
    for access in accesses
        .iter()
        .filter(|a| matches!(a.kind, AccessKind::Write(_)))
    {
        first_write.entry(&access.name).or_insert(access);
    }
    let mut reported = BTreeSet::new();
    let mut issues = Vec::new();
    for read in accesses.iter().filter(|a| a.kind == AccessKind::Read) {
        let Some(write) = first_write.get(&read.name) else {
            continue;
        };
        let path = &parsed.units[read.unit].path;
        if !reported.insert((path, read.line, &read.name)) {
            continue;
        }
        let problem = match &read.name {
            LoadName::Global(name) => format!("{name} called before definition"),
            LoadName::Field(_, field) => format!("ns.{field} read before assignment"),
        };
        issues.push(LoadOrderIssue {
            path: path.clone(),
            line: read.line,
            detail: format!(
                "{problem} (defined in {}:{})",
                parsed.units[write.unit].path, write.line
            ),
        });
    }
    issues
}

fn find_ns_var(block: &LuaBlock) -> Option<(String, usize)> {
    for stat in block.get_stats() {
        if let LuaStat::LocalStat(local) = stat {
            let names: Vec<_> = local.get_local_name_list().collect();
            let mut values = local.get_value_exprs();
            if let (2, Some(rhs), None) = (names.len(), values.next(), values.next())
                && rhs.syntax().text() == "..."
            {
                return names[1]
                    .get_name_token()
                    .map(|tok| (tok.get_text().to_owned(), syntax::end(&local)));
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum LoadName {
    Global(String),
    Field(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessKind {
    Read,
    Write(usize),
}

struct LoadAccess {
    unit: usize,
    line: usize,
    name: LoadName,
    kind: AccessKind,
}

struct LoadOrderCtx<'a> {
    unit: &'a LuaUnit,
    index: usize,
    doc: &'a Document,
    ns_var: Option<(String, usize)>,
    guards: ExistenceGuards,
    locals: BTreeMap<String, Vec<Range<usize>>>,
    accesses: &'a mut Vec<LoadAccess>,
    definitions: &'a mut Vec<BTreeMap<LoadName, (usize, usize)>>,
}

impl LoadOrderCtx<'_> {
    fn walk_block(&mut self, block: &LuaBlock) {
        for stat in block.get_stats() {
            match stat {
                LuaStat::LocalStat(local) => {
                    for expr in local.get_value_exprs() {
                        self.walk_expr(&expr, None);
                    }
                }
                LuaStat::AssignStat(assign) => {
                    let (vars, exprs) = assign.get_var_and_expr_list();
                    let assigned_fields: Vec<Option<String>> = vars
                        .iter()
                        .map(|var| {
                            let path = syntax::path(&var.to_expr())?;
                            self.ns_field(&path).map(str::to_owned)
                        })
                        .collect();
                    for (idx, expr) in exprs.iter().enumerate() {
                        let self_init = assigned_fields.get(idx).and_then(|f| f.as_deref());
                        self.walk_expr(expr, self_init);
                    }
                    for var in vars {
                        let expr = var.to_expr();
                        if let LuaExpr::IndexExpr(index) = &expr
                            && let Some(prefix) = index.get_prefix_expr()
                            && let Some(prefix_path) = syntax::path(&prefix)
                            && self.ns_var.as_ref().is_some_and(|(v, _)| &prefix_path != v)
                        {
                            self.walk_expr(&prefix, None);
                        }
                        if let Some(path) = syntax::path(&expr) {
                            self.access(
                                &path,
                                syntax::start(&expr),
                                AccessKind::Write(syntax::end(&assign)),
                            );
                        }
                    }
                }
                LuaStat::FuncStat(fun) => {
                    if let Some(path) = fun
                        .get_func_name()
                        .and_then(|var| syntax::path(&var.to_expr()))
                    {
                        self.access(
                            &path,
                            syntax::start(&fun),
                            AccessKind::Write(syntax::end(&fun)),
                        );
                    }
                }
                LuaStat::CallExprStat(stat) => {
                    if let Some(call) = stat.get_call_expr() {
                        self.walk_expr(&LuaExpr::CallExpr(call), None);
                    }
                }
                LuaStat::IfStat(if_stat) => {
                    if let Some(cond) = if_stat.get_condition_expr() {
                        self.walk_expr(&cond, None);
                    }
                    if let Some(b) = if_stat.get_block() {
                        self.walk_block(&b);
                    }
                    for clause in if_stat.get_all_clause() {
                        if let Some(cond) = clause.get_condition_expr() {
                            self.walk_expr(&cond, None);
                        }
                        if let Some(b) = clause.get_block() {
                            self.walk_block(&b);
                        }
                    }
                }
                LuaStat::ForStat(stat) => {
                    for expr in stat.get_iter_expr() {
                        self.walk_expr(&expr, None);
                    }
                    self.walk_optional_loop(stat.get_block());
                }
                LuaStat::ForRangeStat(stat) => {
                    for expr in stat.get_expr_list() {
                        self.walk_expr(&expr, None);
                    }
                    self.walk_optional_loop(stat.get_block());
                }
                LuaStat::WhileStat(stat) => {
                    if let Some(cond) = stat.get_condition_expr() {
                        self.walk_expr(&cond, None);
                    }
                    self.walk_optional_loop(stat.get_block());
                }
                LuaStat::RepeatStat(stat) => {
                    if let Some(body) = stat.get_block() {
                        self.walk_block(&body);
                    }
                    if let Some(cond) = stat.get_condition_expr() {
                        self.walk_expr(&cond, None);
                    }
                }
                LuaStat::DoStat(do_stat) => {
                    if let Some(b) = do_stat.get_block() {
                        self.walk_block(&b);
                    }
                }
                LuaStat::ReturnStat(ret) => {
                    for expr in ret.get_expr_list() {
                        self.walk_expr(&expr, None);
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_optional_loop(&mut self, body: Option<LuaBlock>) {
        if let Some(body) = body {
            self.definitions.push(BTreeMap::new());
            self.walk_block(&body);
            self.definitions.pop();
        }
    }

    fn ns_field<'b>(&self, path: &'b str) -> Option<&'b str> {
        let (ns_var, _) = self.ns_var.as_ref()?;
        let rest = path.strip_prefix(ns_var)?.strip_prefix('.')?;
        let field = rest.split('.').next()?;
        (!field.is_empty()).then_some(field)
    }

    fn access(&mut self, path: &str, offset: usize, kind: AccessKind) {
        if kind == AccessKind::Read && self.guards.is_guarded(offset, path) {
            return;
        }
        let name = if let (Some(ns), Some(field)) = (&self.unit.namespace, self.ns_field(path)) {
            let Some((root, binding)) = &self.ns_var else {
                return;
            };
            if lexical_binding(&self.locals, root, offset) != Some(*binding) {
                return;
            }
            LoadName::Field(ns.clone(), field.into())
        } else if !path.contains('.') && lexical_binding(&self.locals, path, offset).is_none() {
            LoadName::Global(path.into())
        } else {
            return;
        };
        // A write takes effect after its whole assignment. Writes in an optional
        // loop can satisfy later reads in that iteration, even in a nested loop.
        match kind {
            AccessKind::Read
                if self.definitions.iter().rev().any(|scope| {
                    scope
                        .get(&name)
                        .is_some_and(|&at| at <= (self.index, offset))
                }) =>
            {
                return;
            }
            AccessKind::Write(after) => {
                self.definitions
                    .last_mut()
                    .expect("root load scope")
                    .entry(name.clone())
                    .or_insert((self.index, after));
            }
            _ => {}
        }
        let line = source_location(&self.unit.path, self.doc, &self.unit.inline_lines, offset).line;
        self.accesses.push(LoadAccess {
            unit: self.index,
            line,
            name,
            kind,
        });
    }

    fn is_direct_namespace_absence_check(
        &self,
        unary: &emmylua_parser::LuaUnaryExpr,
        inner: &LuaExpr,
    ) -> bool {
        unary
            .get_op_token()
            .is_some_and(|op| op.get_text() == "not")
            && syntax::path(inner).is_some_and(|path| {
                self.ns_field(&path).is_some() && path.matches('.').count() == 1
            })
    }

    fn walk_expr(&mut self, expr: &LuaExpr, self_init_field: Option<&str>) {
        match expr {
            LuaExpr::ClosureExpr(_) => {}
            LuaExpr::ParenExpr(p) => {
                if let Some(inner) = p.get_expr() {
                    self.walk_expr(&inner, self_init_field);
                }
            }
            LuaExpr::UnaryExpr(u) => {
                if let Some(inner) = u.get_expr() {
                    if self.is_direct_namespace_absence_check(u, &inner) {
                        return;
                    }
                    self.walk_expr(&inner, None);
                }
            }
            LuaExpr::BinaryExpr(b) => {
                let is_or = b.get_op_token().is_some_and(|t| t.get_text() == "or");
                if let Some((left, right)) = b.get_exprs() {
                    self.walk_expr(&left, if is_or { self_init_field } else { None });
                    self.walk_expr(&right, None);
                }
            }
            LuaExpr::TableExpr(t) => {
                for field in t.get_fields() {
                    if let Some(v) = field.get_value_expr() {
                        self.walk_expr(&v, None);
                    }
                }
            }
            LuaExpr::CallExpr(call) => {
                if let Some(prefix) = call.get_prefix_expr() {
                    if let Some(name) = syntax::path(&prefix)
                        && !name.contains('.')
                    {
                        self.access(&name, syntax::start(&prefix), AccessKind::Read);
                    }
                    self.walk_expr(&prefix, None);
                }
                for arg in syntax::args(call) {
                    self.walk_expr(&arg, None);
                }
            }
            LuaExpr::IndexExpr(_) => {
                if let Some(path) = syntax::path(expr)
                    && let Some(field) = self.ns_field(&path)
                    && self_init_field != Some(field)
                {
                    self.access(&path, syntax::start(expr), AccessKind::Read);
                }
            }
            _ => {}
        }
    }
}

fn declaration_offset(declaration: LuaSemanticDeclId) -> Option<(FileId, usize)> {
    let (id, offset) = match declaration {
        LuaSemanticDeclId::LuaDecl(id) => (id.file_id, id.position),
        LuaSemanticDeclId::Member(id) => (id.file_id, id.get_position()),
        _ => return None,
    };
    Some((id, u32::from(offset) as usize))
}

struct FrameSchema {
    defs: String,
    /// Template/frame name -> generated class name (`LycheeXml_N`).
    layouts: BTreeMap<String, String>,
    /// Mixin name -> extra base classes & parentKey fields inherited from XML frames mixing it in.
    mixin_extras: BTreeMap<String, (BTreeSet<String>, BTreeMap<String, String>)>,
}

fn frame_definitions(
    frames: &[Frame],
    api: &[ApiRecord],
    mixin_types: &BTreeMap<String, String>,
    env: &GlobalEnv,
) -> FrameSchema {
    let types: BTreeSet<_> = api
        .iter()
        .filter(|record| record.kind == crate::api_doc::ApiKind::ScriptObject)
        .map(|record| record.name.as_str())
        .collect();
    let mut out = String::new();
    let owner_name = |frame: &Frame| {
        frame.name.clone().or_else(|| {
            Some(format!(
                "{}.{}",
                frame.parent.as_ref()?,
                frame.parent_key.as_ref()?
            ))
        })
    };
    let mut layouts = BTreeMap::new();
    for frame in frames {
        if let Some(owner) = owner_name(frame) {
            let next = layouts.len();
            layouts
                .entry(owner)
                .or_insert_with(|| (format!("LycheeXml_{next}"), frame));
        }
    }
    let mut keys = BTreeMap::<&str, BTreeMap<&str, &str>>::new();
    for (class, frame) in layouts.values() {
        if let (Some(parent), Some(key)) = (
            frame.parent.as_deref(),
            frame.parent_key.as_deref().filter(|key| is_lua_name(key)),
        ) {
            keys.entry(parent).or_default().insert(key, class);
        }
    }
    let mut mixin_extras: BTreeMap<String, (BTreeSet<String>, BTreeMap<String, String>)> =
        BTreeMap::new();
    for (owner, (class, frame)) in &layouts {
        let widget_base = if frame.tag == "FontFamily" {
            "Font"
        } else {
            crate::widgets::canonical_widget(&frame.tag).unwrap_or("Frame")
        };
        let mut bases = vec![widget_base.to_owned()];
        let native = format!("Simple{}API", frame.tag);
        for base in [frame.tag.as_str(), native.as_str()] {
            if types.contains(base) && !bases.iter().any(|existing| existing == base) {
                bases.push(base.to_owned());
            }
        }
        let mut template_bases = Vec::new();
        for name in &frame.inherits {
            if let Some((base, _)) = layouts.get(name)
                && base != class
            {
                bases.push(base.clone());
                template_bases.push(base.clone());
            }
        }
        for mixin in &frame.mixins {
            if let Some(mclass) = mixin_types.get(mixin) {
                bases.push(mclass.clone());
                let entry = mixin_extras.entry(mixin.clone()).or_default();
                entry.0.insert(widget_base.to_owned());
                entry.0.extend(template_bases.iter().cloned());
                if let Some(fields) = keys.get(owner.as_str()) {
                    for (k, ty) in fields {
                        entry.1.insert((*k).to_owned(), (*ty).to_owned());
                    }
                }
            } else if env.members.contains_key(mixin) && is_lua_name(mixin) {
                bases.push(mixin.clone());
            }
        }
        let _ = writeln!(out, "\n---@class {class}: {}", bases.join(", "));
        if let Some(fields) = keys.get(owner.as_str()) {
            for (key, ty) in fields {
                let _ = writeln!(out, "---@field {key} {ty}");
            }
        }
        if (!frame.virtual_template || matches!(frame.tag.as_str(), "Font" | "FontFamily"))
            && is_lua_name(owner)
        {
            let _ = writeln!(out, "{owner} = {{}}");
        }
    }
    FrameSchema {
        defs: out,
        layouts: layouts
            .into_iter()
            .map(|(owner, (class, _))| (owner, class))
            .collect(),
        mixin_extras,
    }
}

struct SemanticSource {
    text: String,
    edits: Vec<Edit>,
}
struct Edit {
    start: usize,
    end: usize,
    original: usize,
    original_end: usize,
}

impl SemanticSource {
    fn original(&self, offset: usize) -> usize {
        let index = self.edits.partition_point(|edit| edit.start <= offset);
        let Some(edit) = index.checked_sub(1).and_then(|i| self.edits.get(i)) else {
            return offset;
        };
        if offset < edit.end {
            edit.original
        } else {
            edit.original_end + offset - edit.end
        }
    }

    fn generated(&self, offset: usize) -> bool {
        self.edits
            .iter()
            .any(|edit| (edit.start..edit.end).contains(&offset))
    }
}

fn semantic_sources(
    parsed: &ParsedLua<'_>,
    frames: &[Frame],
    api: &[ApiRecord],
    env: &GlobalEnv,
    defs: &mut String,
) -> Vec<SemanticSource> {
    let mut namespaces = BTreeMap::new();
    let trees = &parsed.trees;
    // Collect names that are actually bound inside the addon's own Lua units so snapshot
    // mixins (e.g. `ItemMixin`, `BackdropTemplateMixin`) keep their real snapshot class,
    // and collect methods/fields defined on addon tables/mixins so `CreateFromMixins`
    // targets are never sealed against subsequent `function M:Method()` definitions.
    let mut addon_defined = BTreeSet::new();
    let mut addon_methods: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for tree in trees.iter().flatten() {
        for stat in tree.get_chunk_node().descendants::<LuaStat>() {
            if let Some(name) = first_binding(stat.clone()) {
                addon_defined.insert(name);
            }
            if let LuaStat::FuncStat(fun) = &stat
                && let Some(path) = fun
                    .get_func_name()
                    .and_then(|var| syntax::path(&var.to_expr()))
                && let Some((owner, member)) = path.rsplit_once('.')
                && is_lua_name(member)
            {
                addon_methods
                    .entry(owner.to_owned())
                    .or_default()
                    .insert(member.to_owned());
            }
        }
    }
    let mut local_mixin_names: BTreeSet<String> = frames
        .iter()
        .flat_map(|frame| &frame.mixins)
        .filter(|name| name.split('.').all(is_lua_name))
        .filter(|name| addon_defined.contains(*name) || !env.members.contains_key(*name))
        .cloned()
        .collect();
    for tree in trees.iter().flatten() {
        for call in tree.get_chunk_node().descendants::<LuaCallExpr>() {
            if let Some(name) = call.get_prefix_expr().and_then(|expr| syntax::path(&expr))
                && matches!(name.as_str(), "CreateFromMixins" | "Mixin")
            {
                local_mixin_names.extend(
                    syntax::args(&call)
                        .iter()
                        .skip(usize::from(name == "Mixin"))
                        .filter_map(syntax::path)
                        .filter(|name| name.split('.').all(is_lua_name))
                        .filter(|name| {
                            addon_defined.contains(name) || !env.members.contains_key(name)
                        }),
                );
            }
        }
    }
    let mixin_types: BTreeMap<_, _> = local_mixin_names
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, format!("LycheeMixin_{index}")))
        .collect();
    let schema = frame_definitions(frames, api, &mixin_types, env);
    defs.push_str(&schema.defs);
    let mut mixin_id = 0;
    let mut frame_id = 0;
    let mut global_widget_bases: BTreeMap<String, Vec<String>> = BTreeMap::new();
    parsed.units
        .iter()
        .zip(&parsed.docs)
        .zip(trees)
        .map(|((unit, doc), tree)| {
            let Ok(tree) = tree else {
                return SemanticSource {
                    text: String::new(),
                    edits: Vec::new(),
                };
            };
            let mut patches = Vec::new();
            let mut unit_widget_bases: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let chunk = tree.get_chunk_node();
            if let Some(namespace) = &unit.namespace
                && let Some(block) = chunk.get_block()
            {
                let next = namespaces.len();
                let class = namespaces.entry(namespace).or_insert_with(|| {
                    let class = format!("LycheeAddon_{next}");
                    let _ = writeln!(defs, "\n---@class {class}\n__{class} = {{}}");
                    class
                });
                for local in block.get_stats().filter_map(|stat| {
                    if let LuaStat::LocalStat(local) = stat {
                        Some(local)
                    } else {
                        None
                    }
                }) {
                    let names: Vec<_> = local.get_local_name_list().collect();
                    let mut values = local.get_value_exprs();
                    if let (2, Some(rhs), None) = (names.len(), values.next(), values.next())
                        && rhs.syntax().text() == "..."
                    {
                        patches.push((
                            syntax::start(&rhs),
                            syntax::end(&rhs),
                            format!("..., __{class}"),
                        ));
                    }
                }
            }
            for stat in chunk.descendants::<LuaStat>() {
                if let Some(name) = first_binding(stat.clone())
                    && let Some(class) = mixin_types.get(&name)
                {
                    let primary = match &stat {
                        LuaStat::LocalStat(local) => local.get_value_exprs().next(),
                        LuaStat::AssignStat(assign) => {
                            assign.get_var_and_expr_list().1.into_iter().next()
                        }
                        _ => None,
                    };
                    if primary.is_some_and(|expr| matches!(expr, LuaExpr::TableExpr(_))) {
                        let at = syntax::start(&stat);
                        let mut annot = String::from("\n---@class (partial) ");
                        annot.push_str(class);
                        if let Some((bases, fields)) = schema.mixin_extras.get(&name) {
                            if !bases.is_empty() {
                                let base_list: Vec<_> = bases.iter().cloned().collect();
                                let _ = write!(annot, ": {}", base_list.join(", "));
                            }
                            annot.push('\n');
                            for (k, ty) in fields {
                                let _ = writeln!(annot, "---@field {k} {ty}");
                            }
                        } else {
                            annot.push('\n');
                        }
                        defs.push_str(&annot);
                        patches.push((at, at, format!("\n---@class (partial) {class}\n")));
                    }
                }
            }
            let locals = bindings(&chunk, |_, _, _| {});
            for call in chunk.descendants::<LuaCallExpr>() {
                let Some(prefix) = call.get_prefix_expr() else {
                    continue;
                };
                let Some(callee) = syntax::path(&prefix) else {
                    continue;
                };
                if callee == "CreateFrame" && lexical_binding(&locals, &callee, syntax::start(&call)).is_none() {
                    let args = syntax::args(&call);
                    let widget = args
                        .first()
                        .and_then(syntax::literal_string)
                        .as_deref()
                        .and_then(crate::widgets::canonical_widget)
                        .unwrap_or("Frame");
                    let mut created_class = widget.to_owned();
                    if let Some(template_str) = args.get(3).and_then(syntax::literal_string) {
                        let template_classes: Vec<String> = template_str
                            .split(',')
                            .map(str::trim)
                            .filter_map(|tpl| schema.layouts.get(tpl).cloned())
                            .collect();
                        if !template_classes.is_empty() {
                            let mut bases = vec![widget.to_owned()];
                            bases.extend(template_classes);
                            let class = format!("LycheeCreatedFrame_{frame_id}");
                            let factory = format!("__LycheeCreateFrame_{frame_id}");
                            frame_id += 1;
                            let _ = writeln!(
                                defs,
                                "\n---@class {class}: {}\n---@return {class}\nfunction {factory}(...) end",
                                bases.join(", ")
                            );
                            patches.push((syntax::start(&prefix), syntax::end(&prefix), factory));
                            created_class = class;
                        }
                    }
                    let parent_stat = call.syntax().parent().and_then(LuaStat::cast);
                    if let Some(binding) = parent_stat.clone().and_then(first_binding) {
                        unit_widget_bases.insert(binding.clone(), vec![created_class.clone()]);
                        if matches!(parent_stat, Some(LuaStat::AssignStat(_))) {
                            global_widget_bases.insert(binding, vec![created_class.clone()]);
                        }
                    }
                    if let Some(global_name) = args
                        .get(1)
                        .and_then(syntax::literal_string)
                        .filter(|name| is_lua_name(name))
                    {
                        let _ = writeln!(defs, "---@type {created_class}\n{global_name} = {global_name}");
                        global_widget_bases.insert(global_name, vec![created_class]);
                    }
                    continue;
                }
                if call.is_colon_call()
                    && let Some((_, method)) = callee.rsplit_once('.')
                    && let Some(widget) = match method {
                        "CreateFontString" => Some("FontString"),
                        "CreateTexture" => Some("Texture"),
                        "CreateMaskTexture" => Some("MaskTexture"),
                        "CreateLine" => Some("Line"),
                        "CreateAnimationGroup" => Some("AnimationGroup"),
                        "CreateControlPoint" => Some("ControlPoint"),
                        "CreateAnimation" => Some("Animation"),
                        _ => None,
                    }
                {
                    let parent_stat = call.syntax().parent().and_then(LuaStat::cast);
                    if let Some(binding) = parent_stat.clone().and_then(first_binding) {
                        unit_widget_bases.insert(binding.clone(), vec![widget.to_owned()]);
                        if matches!(parent_stat, Some(LuaStat::AssignStat(_))) {
                            global_widget_bases.insert(binding, vec![widget.to_owned()]);
                        }
                    }
                    continue;
                }
                if !matches!(callee.as_str(), "CreateFromMixins" | "Mixin") {
                    continue;
                }
                let args = syntax::args(&call);
                let bases: Vec<_> = args
                    .iter()
                    .skip(usize::from(callee == "Mixin"))
                    .filter_map(syntax::path)
                    .filter_map(|name| {
                        mixin_types.get(&name).cloned().or_else(|| {
                            (env.members.contains_key(&name) && is_lua_name(&name)).then_some(name)
                        })
                    })
                    .collect();
                if bases.is_empty() {
                    continue;
                }
                let factory = format!("__LycheeMix_{mixin_id}");
                let assigned = (callee == "CreateFromMixins")
                    .then(|| {
                        call.syntax()
                            .parent()
                            .and_then(LuaStat::cast)
                            .and_then(first_binding)
                    })
                    .flatten();
                let mixin_target = (callee == "Mixin")
                    .then(|| args.first().and_then(syntax::path))
                    .flatten();
                let class = assigned
                    .as_ref()
                    .and_then(|name| mixin_types.get(name).cloned())
                    .unwrap_or_else(|| format!("LycheeCombined_{mixin_id}"));
                let mut all_bases = Vec::new();
                if let Some(ref target) = mixin_target {
                    let existing = unit_widget_bases
                        .get(target)
                        .or_else(|| global_widget_bases.get(target))
                        .cloned()
                        .or_else(|| schema.layouts.get(target).map(|c| vec![c.clone()]));
                    if let Some(existing) = existing {
                        for base in existing {
                            if base != class && !all_bases.contains(&base) {
                                all_bases.push(base);
                            }
                        }
                    }
                }
                for base in bases {
                    if base != class && !all_bases.contains(&base) {
                        all_bases.push(base);
                    }
                }
                let mut extra_fields = Vec::new();
                if let Some(ref name) = assigned {
                    if let Some((xbases, xfields)) = schema.mixin_extras.get(name) {
                        for base in xbases {
                            if base != &class && !all_bases.contains(base) {
                                all_bases.push(base.clone());
                            }
                        }
                        extra_fields.extend(xfields.iter().map(|(k, v)| (k.clone(), v.clone())));
                    }
                    if let Some(methods) = addon_methods.get(name) {
                        for m in methods {
                            extra_fields.push((m.clone(), "function".into()));
                        }
                    }
                }
                mixin_id += 1;
                let _ = writeln!(defs, "\n---@class {class}: {}", all_bases.join(", "));
                for (k, ty) in extra_fields {
                    let _ = writeln!(defs, "---@field {k} {ty}");
                }
                let _ = writeln!(defs, "---@return {class}\nfunction {factory}(...) end");
                patches.push((syntax::start(&prefix), syntax::end(&prefix), factory));
                if let Some(ref target) = mixin_target {
                    unit_widget_bases.insert(target.clone(), vec![class.clone()]);
                    if global_widget_bases.contains_key(target) {
                        global_widget_bases.insert(target.clone(), vec![class.clone()]);
                    }
                }
                if callee == "Mixin"
                    && let Some(target) = mixin_target
                        .as_deref()
                        .filter(|target| is_lua_name(target))
                    && call
                        .syntax()
                        .parent()
                        .and_then(LuaStat::cast)
                        .is_some_and(|stat| matches!(stat, LuaStat::CallExprStat(_)))
                {
                    let at = syntax::end(&call);
                    patches.push((at, at, format!("\n---@cast {target} {class}\n")));
                }
            }
            if let Some(owner) = unit.owner.as_deref() {
                let mut handler = String::new();
                if owner.split('.').all(is_lua_name) {
                    let _ = writeln!(handler, "local self = {owner}");
                } else {
                    handler.push_str("---@type Frame\nlocal self\n");
                }
                let params: &[(&str, &str)] = match unit.handler.as_deref().and_then(|tag| tag.rsplit('.').next()) {
                    Some("OnMouseDown" | "OnMouseUp" | "OnClick" | "OnDragStart" | "OnReceiveDrag") => &[("button", "string")],
                    Some("OnEvent") => &[("event", "string")],
                    Some("OnUpdate") => &[("elapsed", "number")],
                    Some("OnEnter" | "OnLeave") => &[("motion", "boolean")],
                    Some("OnMouseWheel") => &[("delta", "number")],
                    Some("OnKeyDown" | "OnKeyUp") => &[("key", "string")],
                    Some("OnChar") => &[("text", "string")],
                    Some("OnValueChanged") => &[("value", "number"), ("userInput", "boolean")],
                    Some("OnSizeChanged") => &[("width", "number"), ("height", "number")],
                    Some("OnAttributeChanged") => &[("name", "string"), ("value", "any")],
                    Some("OnHyperlinkClick" | "OnHyperlinkEnter" | "OnHyperlinkLeave") => &[("link", "string"), ("text", "string"), ("button", "string")],
                    _ => &[],
                };
                for (name, ty) in params {
                    let _ = writeln!(handler, "---@type {ty}\nlocal {name}");
                }

                patches.push((0, 0, handler));
            }
            patches.sort_by_key(|&(start, end, _)| (start, end));
            let mut source = SemanticSource {
                text: String::new(),
                edits: Vec::new(),
            };
            let mut copied = 0;
            for (start, end, replacement) in patches {
                if start < copied {
                    continue;
                }
                source.text.push_str(&doc.text()[copied..start]);
                let at = source.text.len();
                source.text.push_str(&replacement);
                source.edits.push(Edit {
                    start: at,
                    end: source.text.len(),
                    original: start,
                    original_end: end,
                });
                copied = end;
            }
            source.text.push_str(&doc.text()[copied..]);
            source
        })
        .collect()
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    #[test]
    fn pooled_emmy_engine_evicts_globals_from_edited_and_removed_files() {
        let analyzer =
            WowLuaAnalyzer::new(Vec::new(), Vec::new()).with_globals_mode(GlobalsMode::Strict);

        // Run 1: two files where file 1 defines EditedGlobal and file 2 defines OnlyInFile2.
        let addon_a = vec![
            LuaUnit::file("A/One.lua".into(), b"EditedGlobal = 1\n".to_vec()),
            LuaUnit::file("A/Two.lua".into(), b"OnlyInFile2 = 2\n".to_vec()),
        ];
        let a_res = analyzer.analyze(&addon_a);
        assert!(
            a_res
                .facts
                .iter()
                .flat_map(|f| &f.diagnostics)
                .all(|d| d.code != "undefined-global"),
            "unexpected diagnostics in first run: {:?}",
            a_res.facts
        );

        // Run 2: single file referencing both previous globals must flag BOTH as undefined-global.
        let addon_b = vec![LuaUnit::file(
            "B/One.lua".into(),
            b"local x = EditedGlobal + OnlyInFile2\n".to_vec(),
        )];
        let b_res = analyzer.analyze(&addon_b);
        let undef_msgs: Vec<_> = b_res
            .facts
            .iter()
            .flat_map(|f| &f.diagnostics)
            .filter(|d| d.code == "undefined-global")
            .map(|d| d.message.clone())
            .collect();
        assert!(
            undef_msgs.iter().any(|m| m.contains("EditedGlobal")),
            "stale global from edited file leaked into pooled engine: {undef_msgs:?}"
        );
        assert!(
            undef_msgs.iter().any(|m| m.contains("OnlyInFile2")),
            "stale global from removed trailing file leaked into pooled engine: {undef_msgs:?}"
        );
    }
}
