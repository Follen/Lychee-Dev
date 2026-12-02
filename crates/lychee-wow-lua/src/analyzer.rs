//! WoW syntax facts and in-memory Lua 5.1 semantic analysis.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write,
    ops::Range,
    path::PathBuf,
    sync::Arc,
};

use emmylua_code_analysis::{
    EmmyLuaAnalysis, Emmyrc, EmmyrcLuaVersion, FileId, LuaSemanticDeclId, LuaType, RenderLevel,
    file_path_to_uri, humanize_type,
};
use emmylua_parser::{
    LuaAstNode, LuaAstToken, LuaBlock, LuaCallExpr, LuaClosureExpr, LuaExpr, LuaFuncStat,
    LuaLocalFuncStat, LuaLocalName, LuaStat,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    api_doc::{ApiRecord, export_api_definitions, is_lua_name},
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
    pub guards: GuardInfo,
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
    scan(path, doc, &[], None, false)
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
) -> LuaFacts {
    let location = |offset| source_location(path, doc, lines, offset);
    let mut output = LuaFacts {
        encoding: doc.warning(),
        ..LuaFacts::default()
    };
    let tree = match syntax::parse(doc.text()) {
        Ok(tree) => tree,
        Err(offset) => {
            output.diagnostics.push(Diagnostic {
                location: location(offset),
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
        output.guards = guards_from_chunk(&chunk);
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
pub(crate) use environment::is_global_string;
pub use environment::{GlobalEnv, collect_global_writes, lua_environment};

/// Existence guards collected from one Lua unit's AST.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GuardInfo {
    /// Byte ranges in the original unit text where a symbol path (or namespace prefix) is guarded.
    pub ranges: Vec<(Range<usize>, BTreeSet<String>)>,
    /// Fallback `A or B` groups: byte range -> alternative paths in the chain.
    pub fallbacks: Vec<(Range<usize>, Vec<String>)>,
    /// Byte ranges of `if`/`elseif` condition expressions that check existence of a global/API path.
    pub condition_ranges: Vec<Range<usize>>,
    // These branches run only on clients lacking the tested global(s).
    alternate_branches: Vec<(Range<usize>, BTreeSet<String>)>,
}

impl GuardInfo {
    /// Whether `path` at original byte `offset` is protected by an existence guard
    /// (`if X then`, `X and X()`, `if not X then return end`, or a valid `A or B` fallback).
    pub fn is_guarded(&self, offset: usize, path: &str, known: &impl Fn(&str) -> bool) -> bool {
        let prefix = path.split('.').next().unwrap_or(path);
        if self.ranges.iter().any(|(range, names)| {
            range.contains(&offset)
                && (names.contains(path) || (names.contains(prefix) && !known(prefix)))
        }) {
            return true;
        }
        self.fallbacks.iter().any(|(range, alts)| {
            range.contains(&offset)
                && alts.iter().any(|alt| {
                    alt == path && alt.rsplit_once('.').is_none_or(|(base, _)| known(base))
                })
                && alts.iter().any(|alt| known(alt))
        })
    }

    /// Whether this client supplies every API tested before a fallback branch.
    pub fn inactive_fallback(&self, offset: usize, env: &GlobalEnv) -> bool {
        self.alternate_branches.iter().any(|(range, names)| {
            range.contains(&offset) && names.iter().all(|name| env.client_api_available(name))
        })
    }

    /// Whether `offset` falls inside an existence-check condition (`if X then`).
    pub fn in_existence_condition(&self, offset: usize) -> bool {
        self.condition_ranges
            .iter()
            .any(|range| range.contains(&offset))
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

/// Scan a Lua source string for existence guards (`if X then`, `X and X()`, `A or B`).
pub fn scan_guards(text: &str) -> GuardInfo {
    syntax::parse(text).map_or_else(
        |_| GuardInfo::default(),
        |tree| guards_from_chunk(&tree.get_chunk_node()),
    )
}

fn guards_from_chunk(chunk: &emmylua_parser::LuaChunk) -> GuardInfo {
    let mut info = GuardInfo::default();
    let global_bindings = std::cell::OnceCell::new();
    let origins = |names: &BTreeSet<String>, at: usize| -> Option<BTreeSet<String>> {
        let (locals, aliases) = global_bindings.get_or_init(|| {
            let locals = bindings(chunk, |_, _, _| {});
            let mut aliases = BTreeMap::new();
            let mut assigned = BTreeSet::new();
            for stat in chunk.descendants::<LuaStat>() {
                match &stat {
                    LuaStat::LocalStat(local) => {
                        for (name, value) in
                            local.get_local_name_list().zip(local.get_value_exprs())
                        {
                            if let Some(name) = name.get_name_token()
                                && let Some(origin) = syntax::path(&value)
                                && lexical_binding(
                                    &locals,
                                    origin.split('.').next().unwrap_or(&origin),
                                    syntax::start(&stat),
                                )
                                .is_none()
                            {
                                aliases.insert(
                                    (syntax::end(&stat), name.get_text().to_owned()),
                                    origin,
                                );
                            }
                        }
                    }
                    LuaStat::AssignStat(assign) => {
                        for var in assign.get_var_and_expr_list().0 {
                            if let Some(name) = syntax::path(&var.to_expr())
                                && let Some(start) =
                                    lexical_binding(&locals, &name, syntax::start(&stat))
                            {
                                assigned.insert((start, name));
                            }
                        }
                    }
                    LuaStat::FuncStat(func) => {
                        if let Some(name) = func
                            .get_func_name()
                            .and_then(|v| syntax::path(&v.to_expr()))
                            && let Some(start) =
                                lexical_binding(&locals, &name, syntax::start(&stat))
                        {
                            assigned.insert((start, name));
                        }
                    }
                    _ => {}
                }
            }
            aliases.retain(|key, _| !assigned.contains(key));
            (locals, aliases)
        });
        names
            .iter()
            .map(|path| {
                let root = path.split('.').next().unwrap_or(path);
                match lexical_binding(locals, root, at) {
                    None => Some(path.clone()),
                    Some(start) => aliases
                        .get(&(start, root.into()))
                        .map(|origin| format!("{origin}{}", &path[root.len()..])),
                }
            })
            .collect()
    };
    fn pure_existence(expr: &LuaExpr) -> bool {
        if syntax::path(expr).is_some() {
            return true;
        }
        if let LuaExpr::BinaryExpr(bin) = expr
            && bin.get_op_token().is_some_and(|op| op.get_text() == "and")
            && let Some((a, b)) = bin.get_exprs()
        {
            return pure_existence(&a) && pure_existence(&b);
        }
        false
    }
    fn type_test(left: &LuaExpr, right: &LuaExpr, op: &str, present: bool) -> Option<String> {
        for (call, literal) in [(left, right), (right, left)] {
            if let LuaExpr::CallExpr(call) = call
                && call
                    .get_prefix_expr()
                    .and_then(|p| syntax::path(&p))
                    .as_deref()
                    == Some("type")
                && let Some(ty) = syntax::literal_string(literal)
                && matches!(
                    (op, ty.as_str(), present),
                    ("==", "function" | "table", true) | ("~=", "nil", true) | ("==", "nil", false)
                )
                && let [arg] = syntax::args(call).as_slice()
            {
                return syntax::path(arg);
            }
        }
        None
    }
    fn extract_tested(expr: &LuaExpr, out: &mut BTreeSet<String>) {
        match expr {
            LuaExpr::ParenExpr(paren) => {
                if let Some(inner) = paren.get_expr() {
                    extract_tested(&inner, out);
                }
            }
            LuaExpr::NameExpr(_) | LuaExpr::IndexExpr(_) => {
                if let Some(path) = syntax::path(expr) {
                    out.insert(path);
                }
            }
            LuaExpr::BinaryExpr(bin) => {
                if let (Some(op), Some((left, right))) = (bin.get_op_token(), bin.get_exprs()) {
                    out.extend(type_test(&left, &right, op.get_text(), true));
                    match op.get_text() {
                        "and" => {
                            extract_tested(&left, out);
                            extract_tested(&right, out);
                        }
                        "~=" => {
                            for (value, other) in [(&left, &right), (&right, &left)] {
                                if matches!(other,LuaExpr::LiteralExpr(l) if matches!(l.get_literal(),Some(emmylua_parser::LuaLiteralToken::Nil(_))))
                                    && let Some(path) = syntax::path(value)
                                {
                                    out.insert(path);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    fn extract_negated(expr: &LuaExpr, out: &mut BTreeSet<String>) {
        match expr {
            LuaExpr::ParenExpr(paren) => {
                if let Some(inner) = paren.get_expr() {
                    extract_negated(&inner, out);
                }
            }
            LuaExpr::UnaryExpr(unary)
                if unary
                    .get_op_token()
                    .is_some_and(|tok| tok.get_text() == "not") =>
            {
                if let Some(inner) = unary.get_expr() {
                    extract_tested(&inner, out);
                }
            }
            LuaExpr::BinaryExpr(bin) => {
                if let (Some(op), Some((left, right))) = (bin.get_op_token(), bin.get_exprs()) {
                    out.extend(type_test(&left, &right, op.get_text(), false));
                    match op.get_text() {
                        "or" => {
                            extract_negated(&left, out);
                            extract_negated(&right, out);
                        }
                        "==" => {
                            if matches!(
                                &right,
                                LuaExpr::LiteralExpr(lit)
                                    if matches!(
                                        lit.get_literal(),
                                        Some(emmylua_parser::LuaLiteralToken::Nil(_))
                                    )
                            ) && let Some(p) = syntax::path(&left)
                            {
                                out.insert(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    fn block_always_exits(block: &LuaBlock) -> bool {
        block
            .get_stats()
            .any(|stat| matches!(stat, LuaStat::ReturnStat(_)))
    }
    fn collect_or_paths(expr: &LuaExpr, out: &mut Vec<String>) {
        match expr {
            LuaExpr::ParenExpr(paren) => {
                if let Some(inner) = paren.get_expr() {
                    collect_or_paths(&inner, out);
                }
            }
            LuaExpr::NameExpr(_) | LuaExpr::IndexExpr(_) => {
                if let Some(p) = syntax::path(expr) {
                    out.push(p);
                }
            }
            LuaExpr::BinaryExpr(bin) => {
                if let (Some(op), Some((left, right))) = (bin.get_op_token(), bin.get_exprs()) {
                    match op.get_text() {
                        "or" => {
                            collect_or_paths(&left, out);
                            collect_or_paths(&right, out);
                        }
                        "and" => {
                            if let Some(p) = syntax::path(&right) {
                                out.push(p);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    for stat in chunk.descendants::<LuaStat>() {
        if let LuaStat::IfStat(if_stat) = stat {
            let mut clauses = vec![(if_stat.get_condition_expr(), if_stat.get_block())];
            clauses.extend(
                if_stat
                    .get_all_clause()
                    .map(|c| (c.get_condition_expr(), c.get_block())),
            );
            for (idx, (cond, block)) in clauses.iter().cloned().enumerate() {
                let Some(cond) = cond else { continue };
                let cond_range = syntax::start(&cond)..syntax::end(&cond);
                let mut tested = BTreeSet::new();
                extract_tested(&cond, &mut tested);
                if !tested.is_empty() {
                    if idx + 1 < clauses.len()
                        && pure_existence(&cond)
                        && let Some(origins) = origins(&tested, cond_range.start)
                    {
                        for (next_cond, next_block) in &clauses[idx + 1..] {
                            for span in next_cond
                                .iter()
                                .map(|c| syntax::start(c)..syntax::end(c))
                                .chain(next_block.iter().map(|b| syntax::start(b)..syntax::end(b)))
                            {
                                info.alternate_branches.push((span, origins.clone()));
                            }
                        }
                    }
                    info.condition_ranges.push(cond_range.clone());
                    info.ranges.push((cond_range.clone(), tested.clone()));
                    if let Some(block) = &block {
                        info.ranges
                            .push((syntax::start(block)..syntax::end(block), tested));
                    }
                }
                let mut negated = BTreeSet::new();
                extract_negated(&cond, &mut negated);
                if !negated.is_empty() {
                    if let LuaExpr::UnaryExpr(not) = &cond
                        && not.get_op_token().is_some_and(|op| op.get_text() == "not")
                        && not.get_expr().as_ref().and_then(syntax::path).is_some()
                        && let Some(block) = &block
                        && let Some(origins) = origins(&negated, cond_range.start)
                    {
                        info.alternate_branches
                            .push((syntax::start(block)..syntax::end(block), origins));
                    }
                    info.condition_ranges.push(cond_range.clone());
                    info.ranges.push((cond_range, negated.clone()));
                    for (_, later) in &clauses[idx + 1..] {
                        if let Some(block) = later {
                            info.ranges
                                .push((syntax::start(block)..syntax::end(block), negated.clone()));
                        }
                    }
                    if let Some(block) = &block
                        && block_always_exits(block)
                        && let Some(parent_block) =
                            if_stat.syntax().parent().and_then(LuaBlock::cast)
                    {
                        let after_if = syntax::end(&if_stat)..syntax::end(&parent_block);
                        if after_if.start < after_if.end {
                            info.ranges.push((after_if, negated));
                        }
                    }
                }
            }
        }
    }
    for bin in chunk.descendants::<emmylua_parser::LuaBinaryExpr>() {
        let Some(op) = bin.get_op_token() else {
            continue;
        };
        let Some((left, right)) = bin.get_exprs() else {
            continue;
        };
        match op.get_text() {
            "and" => {
                let mut tested = BTreeSet::new();
                extract_tested(&left, &mut tested);
                if !tested.is_empty() {
                    let full = syntax::start(&bin)..syntax::end(&bin);
                    info.ranges.push((full, tested));
                }
            }
            "or" => {
                if matches!(right, LuaExpr::ClosureExpr(_))
                    && let Some(name) = syntax::path(&left)
                    && !name.contains('.')
                {
                    info.ranges
                        .push((syntax::start(&left)..syntax::end(&left), [name].into()));
                }
                let mut alts = Vec::new();
                collect_or_paths(&left, &mut alts);
                collect_or_paths(&right, &mut alts);
                if alts.len() >= 2 {
                    info.fallbacks
                        .push((syntax::start(&bin)..syntax::end(&bin), alts));
                }
            }
            _ => {}
        }
    }
    info
}

/// Analyzes loaded Lua units against an immutable API and frame environment.
#[derive(Debug, Default)]
pub struct WowLuaAnalyzer {
    api: Vec<ApiRecord>,
    frames: Vec<Frame>,
    env: GlobalEnv,
}

impl WowLuaAnalyzer {
    /// Prepare the metadata used by each analysis.
    pub fn new(api: Vec<ApiRecord>, frames: Vec<Frame>) -> Self {
        Self::with_environment(api, frames, GlobalEnv::default())
    }

    /// Prepare an analyzer with additional snapshot and addon globals.
    pub fn with_environment(api: Vec<ApiRecord>, frames: Vec<Frame>, env: GlobalEnv) -> Self {
        Self::with_available_api(api, frames, env, |_| true)
    }

    /// Keep the full API catalog for diagnostics and use selected records as existence evidence.
    pub fn with_available_api(
        api: Vec<ApiRecord>,
        frames: Vec<Frame>,
        mut env: GlobalEnv,
        available: impl Fn(&ApiRecord) -> bool,
    ) -> Self {
        env.register_client_api(api.iter().filter(|record| available(record)));
        Self { api, frames, env }
    }

    /// Replace the snapshot and addon globals supplied to the analyzer.
    pub fn with_env(self, env: GlobalEnv) -> Self {
        Self::with_environment(self.api, self.frames, env)
    }

    pub fn environment(&self) -> &GlobalEnv {
        &self.env
    }

    /// Run the parser and EmmyLua in virtual files without writing a workspace.
    pub fn analyze(&self, units: &[LuaUnit]) -> Analysis {
        let docs: Vec<_> = units
            .iter()
            .map(|unit| Document::new(unit.bytes.clone()))
            .collect();
        let mut output = Analysis::default();
        let mut engine = EmmyLuaAnalysis::new();
        let mut config = Emmyrc::default();
        config.runtime.version = EmmyrcLuaVersion::Lua51;
        engine.update_config(Arc::new(config));
        engine.init_std_lib(None);
        let root = std::env::temp_dir().join("lycheedev-virtual");
        engine.add_main_workspace(root.clone());
        let mut defs = export_api_definitions(&self.api);
        let referenced = collect_referenced_idents(&docs, &self.frames);
        append_env_definitions(&self.api, &self.env, &referenced, &mut defs);
        let sources = semantic_sources(units, &docs, &self.frames, &self.api, &self.env, &mut defs);
        let mut ids = HashMap::new();
        let api_id = engine.update_file_by_path(&root.join("api.d.lua"), Some(defs));
        let paths: Vec<PathBuf> = (0..units.len())
            .map(|i| root.join(format!("source_{i}.lua")))
            .collect();
        let ordered_ids = paths
            .iter()
            .zip(&sources)
            .enumerate()
            .filter_map(|(index, (path, source))| {
                let uri = file_path_to_uri(path)?;
                let id = engine
                    .compilation
                    .get_db_mut()
                    .get_vfs_mut()
                    .set_file_content(&uri, Some(source.text.clone()));
                ids.insert(id, index);
                Some(id)
            })
            .collect();
        engine.compilation.update_index(ordered_ids);
        let api_locations: BTreeMap<_, _> = self
            .api
            .iter()
            .map(|api| {
                (
                    api.name.as_str(),
                    Location {
                        path: api.path.clone(),
                        line: api.line,
                        byte: None,
                    },
                )
            })
            .collect();
        let builtin_names: BTreeSet<String> = crate::builtins::builtin_records()
            .into_iter()
            .map(|record| record.name)
            .chain(
                crate::builtins::BUILTIN_TYPED_GLOBALS
                    .iter()
                    .map(|(name, _)| (*name).to_owned()),
            )
            .chain(
                crate::builtins::BUILTIN_GLOBALS
                    .iter()
                    .map(|name| (*name).to_owned()),
            )
            .collect();
        let frame_names: BTreeSet<&str> = self
            .frames
            .iter()
            .filter(|frame| !frame.virtual_template)
            .filter_map(|frame| frame.name.as_deref())
            .collect();
        let namespaces: BTreeSet<_> = self
            .api
            .iter()
            .filter_map(|r| r.namespace.as_deref())
            .collect();
        let enum_members: BTreeSet<_> = self
            .api
            .iter()
            .filter(|r| r.kind == crate::api_doc::ApiKind::Enumeration)
            .flat_map(|r| {
                r.fields
                    .iter()
                    .map(move |field| format!("Enum.{}.{}", r.name, field.name))
            })
            .collect();
        let known_symbol = |path: &str| -> bool {
            if enum_members.contains(path)
                || namespaces.contains(path)
                || api_locations.contains_key(path)
                || self.env.strings.contains(path)
                || builtin_names.contains(path)
                || frame_names.contains(path)
                || self.env.globals.contains(path)
                || self.env.observed_calls.contains(path)
                || self.env.observed_namespaces.contains(path)
                || self.env.saved_variables.contains(path)
                || self.env.members.contains_key(path)
            {
                return true;
            }
            if let Some((owner, member)) = path.split_once('.')
                && (self.env.observed_namespaces.contains(owner)
                    || self
                        .env
                        .members
                        .get(owner)
                        .is_some_and(|members| members.contains(member)))
            {
                return true;
            }
            let prefix = format!("{path}.");
            self.env
                .observed_calls
                .range(prefix.clone()..)
                .next()
                .is_some_and(|candidate| candidate.starts_with(&prefix))
        };
        for (index, (unit, doc)) in units.iter().zip(&docs).enumerate() {
            let mut facts = scan(
                &unit.path,
                doc,
                &unit.inline_lines,
                unit.handler.as_deref(),
                true,
            );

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
            // A locally bound fallback (including a table member) can resolve to a
            // documented function through an earlier assignment in this unit.
            for binary in model
                .get_root()
                .descendants::<emmylua_parser::LuaBinaryExpr>()
            {
                if binary.get_op_token().is_none_or(|op| op.get_text() != "or") {
                    continue;
                }
                let Some((left, right)) = binary.get_exprs() else {
                    continue;
                };
                let Some(path) = syntax::path(&left) else {
                    continue;
                };
                if path
                    .rsplit_once('.')
                    .is_some_and(|(base, _)| !known_symbol(base))
                    || syntax::path(&right).is_none()
                {
                    continue;
                }
                let Some(info) = model.get_semantic_info(right.syntax().clone().into()) else {
                    continue;
                };
                if matches!(
                    info.typ,
                    LuaType::Signature(_) | LuaType::DocFunction(_) | LuaType::Function
                ) && info.semantic_decl.and_then(declaration_offset).is_some_and(
                    |(file, offset)| {
                        if file != id {
                            return !ids.contains_key(&file);
                        }
                        if offset >= syntax::start(&left) {
                            return false;
                        }
                        let declaring_block = model
                            .get_root()
                            .syntax()
                            .token_at_offset((offset as u32).into())
                            .right_biased()
                            .and_then(|t| t.parent())
                            .and_then(|node| node.ancestors().find_map(LuaBlock::cast));
                        declaring_block.is_some_and(|block| {
                            left.syntax()
                                .ancestors()
                                .any(|node| node == *block.syntax())
                        })
                    },
                ) {
                    let range = sources[index].original(syntax::start(&left))
                        ..sources[index].original(syntax::end(&left));
                    facts.guards.ranges.push((range, [path].into()));
                }
            }
            let guards = &facts.guards;
            let document = model.get_document();
            let mut expr_paths_by_range: Vec<(Range<usize>, String)> = Vec::new();
            for expr in model.get_root().descendants::<LuaExpr>() {
                let Some(name) = (match &expr {
                    LuaExpr::NameExpr(_) | LuaExpr::IndexExpr(_) => syntax::path(&expr),
                    _ => None,
                }) else {
                    continue;
                };
                let start = syntax::start(&expr);
                let end = syntax::end(&expr);
                if sources[index].generated(start) {
                    continue;
                }
                let orig_start = sources[index].original(start);
                let orig_end = sources[index].original(end).max(orig_start + 1);
                expr_paths_by_range.push((orig_start..orig_end, name));
            }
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
                if matches!(
                    code.as_str(),
                    "inject-field"
                        | "global-in-non-module"
                        | "unused"
                        | "missing-parameter"
                        | "redundant-parameter"
                ) {
                    continue;
                }
                if matches!(
                    code.as_str(),
                    "assign-type-mismatch" | "param-type-mismatch"
                ) && diag.message.contains("`number`")
                    && diag.message.contains("`integer`")
                {
                    continue;
                }
                if matches!(code.as_str(), "unnecessary-if" | "truthy-condition")
                    && guards.in_existence_condition(orig_offset)
                {
                    continue;
                }
                if code == "undefined-global" && guards.inactive_fallback(orig_offset, &self.env) {
                    continue;
                }
                if matches!(
                    code.as_str(),
                    "undefined-global"
                        | "undefined-field"
                        | "need-check-nil"
                        | "undefined-field-on-union"
                ) {
                    let guarded = expr_paths_by_range.iter().any(|(range, path)| {
                        range.contains(&orig_offset)
                            && (!code.starts_with("undefined-field") || path.contains('.'))
                            && guards.is_guarded(orig_offset, path, &known_symbol)
                    });
                    if guarded {
                        continue;
                    }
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
                let Some(info) = model.get_semantic_info(expr.syntax().clone().into()) else {
                    continue;
                };
                let resolved = info.semantic_decl.is_some();
                let location = location_at(offset);
                let definition = info.semantic_decl.and_then(|decl| {
                    let (fid, offset) = declaration_offset(decl)?;
                    if Some(fid) == api_id {
                        return api_locations.get(name.as_str()).cloned();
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
                if resolved || known_symbol(&name) {
                    resolved_calls.insert((location.line, name.clone()));
                }
                output.symbols.push(SymbolInfo {
                    name,
                    location,
                    definition,
                    type_display: humanize_type(model.get_db(), &info.typ, RenderLevel::Brief),
                });
            }
            for decl in model.get_root().descendants::<LuaLocalName>() {
                if let Some(token) = decl.get_name_token()
                    && let Some(info) = model.get_semantic_info(token.syntax().clone().into())
                    && !sources[index].generated(syntax::start(&decl))
                {
                    let location =
                        location_at(u32::from(token.syntax().text_range().start()) as usize);
                    output.symbols.push(SymbolInfo {
                        name: token.get_text().into(),
                        definition: Some(location.clone()),
                        location,
                        type_display: humanize_type(model.get_db(), &info.typ, RenderLevel::Brief),
                    });
                }
            }
            output.unresolved.extend(
                facts
                    .relationships
                    .iter()
                    .filter(|edge| {
                        let guarded = edge.parser_offset.is_some_and(|byte| {
                            guards.is_guarded(byte, &edge.to, &known_symbol)
                                || guards.inactive_fallback(byte, &self.env)
                        });
                        if guarded {
                            return false;
                        }
                        edge.confidence == Confidence::Ambiguous
                            || (edge.kind == RelationshipKind::Call
                                && !resolved_calls.contains(&(edge.location.line, edge.to.clone()))
                                && !known_symbol(&edge.to)
                                && facts.diagnostics.iter().any(|diag| {
                                    diag.location.line == edge.location.line
                                        && matches!(
                                            diag.code.as_str(),
                                            "undefined-global"
                                                | "undefined-field"
                                                | "need-check-nil"
                                                | "undefined-field-on-union"
                                        )
                                }))
                    })
                    .cloned(),
            );
            output.facts.push(facts);
        }
        output
    }
}

fn collect_referenced_idents(docs: &[Document], frames: &[Frame]) -> BTreeSet<String> {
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
    for doc in docs {
        let Ok(tree) = syntax::parse(doc.text()) else {
            continue;
        };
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

fn append_env_definitions(
    api: &[ApiRecord],
    env: &GlobalEnv,
    referenced: &BTreeSet<String>,
    defs: &mut String,
) {
    let api_declared: BTreeSet<&str> = api
        .iter()
        .filter_map(|record| {
            record
                .namespace
                .as_deref()
                .or(Some(record.name.as_str()))
                .filter(|name| !name.contains('.'))
        })
        .collect();
    let builtin_declared: BTreeSet<&str> = crate::builtins::BUILTIN_TYPED_GLOBALS
        .iter()
        .map(|(name, _)| *name)
        .chain(crate::builtins::BUILTIN_GLOBALS.iter().copied())
        .collect();
    let api_exact_names: BTreeSet<&str> = api.iter().map(|record| record.name.as_str()).collect();
    let builtin_call_names: BTreeSet<String> = crate::builtins::builtin_records()
        .into_iter()
        .map(|record| record.name)
        .collect();
    let mut emitted = BTreeSet::new();
    let mut emitted_c_tables = BTreeSet::new();
    for var in &env.saved_variables {
        if is_lua_name(var) && emitted.insert(var.as_str()) {
            let _ = writeln!(defs, "---@type any\n{var} = {var}");
        }
    }
    for (table, members) in &env.members {
        if !referenced.contains(table)
            || !is_lua_name(table)
            || table.starts_with("C_")
            || api_declared.contains(table.as_str())
            || builtin_declared.contains(table.as_str())
            || !emitted.insert(table.as_str())
        {
            continue;
        }
        let _ = writeln!(defs, "\n---@class {table}");
        for member in members.iter().filter(|m| is_lua_name(m)) {
            let _ = writeln!(defs, "---@field {member} any");
        }
        let _ = writeln!(defs, "---@field [string] any\n{table} = {table} or {{}}");
    }
    for ns in &env.observed_namespaces {
        if !referenced.contains(ns)
            || !is_lua_name(ns)
            || api_declared.contains(ns.as_str())
            || builtin_declared.contains(ns.as_str())
            || !emitted_c_tables.insert(ns.as_str())
        {
            continue;
        }
        let _ = writeln!(
            defs,
            "\n---@class {ns}\n---@field [string] any\n{ns} = {ns} or {{}}"
        );
    }
    for call in &env.observed_calls {
        if let Some((ns, member)) = call.split_once('.') {
            if !referenced.contains(ns)
                || !is_lua_name(ns)
                || !is_lua_name(member)
                || api_exact_names.contains(call.as_str())
            {
                continue;
            }
            if !api_declared.contains(ns)
                && !builtin_declared.contains(ns)
                && emitted_c_tables.insert(ns)
            {
                let _ = writeln!(defs, "\n{ns} = {ns} or {{}}");
            }
            let _ = writeln!(
                defs,
                "---@param ... any\n---@return any ...\nfunction {ns}.{member}(...) end"
            );
        } else if referenced.contains(call)
            && is_lua_name(call)
            && !api_declared.contains(call.as_str())
            && !api_exact_names.contains(call.as_str())
            && !builtin_declared.contains(call.as_str())
            && !builtin_call_names.contains(call.as_str())
            && emitted.insert(call.as_str())
        {
            let _ = writeln!(
                defs,
                "---@param ... any\n---@return any ...\nfunction {call}(...) end"
            );
        }
    }
    for name in referenced {
        if !env.globals.contains(name)
            && (env.strings.contains(name)
                || env
                    .prefixes
                    .iter()
                    .any(|prefix| name.len() > prefix.len() && name.starts_with(prefix)))
            && is_lua_name(name)
            && !api_declared.contains(name.as_str())
            && !builtin_declared.contains(name.as_str())
            && emitted.insert(name.as_str())
        {
            let ty = if env.strings.contains(name) {
                "string"
            } else {
                "any"
            };
            let _ = writeln!(defs, "---@type {ty}\n{name} = {name}");
        }
    }
    for global in &env.globals {
        if !referenced.contains(global)
            || !is_lua_name(global)
            || global.starts_with("C_")
            || api_declared.contains(global.as_str())
            || builtin_declared.contains(global.as_str())
            || !emitted.insert(global.as_str())
        {
            continue;
        }
        let _ = writeln!(defs, "---@type any\n{global} = {global}");
    }
}

/// A top-level read or call that runs before the target is assigned in TOC load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOrderIssue {
    pub path: String,
    pub line: usize,
    pub detail: String,
}

/// Check top-level execution across Lua units in TOC order for reads of `ns` fields
/// or calls to addon globals before they are defined.
pub fn check_load_order(units: &[LuaUnit]) -> Vec<LoadOrderIssue> {
    let docs: Vec<_> = units
        .iter()
        .map(|unit| Document::new(unit.bytes.clone()))
        .collect();
    let trees: Vec<_> = docs
        .iter()
        .map(|doc| syntax::parse(doc.text()).ok())
        .collect();
    let ns_vars: Vec<Option<String>> = units
        .iter()
        .zip(&trees)
        .map(|(unit, tree)| {
            unit.namespace.as_ref()?;
            let block = tree.as_ref()?.get_chunk_node().get_block()?;
            find_ns_var(&block)
        })
        .collect();

    let mut ns_defs: BTreeMap<(String, String), (usize, String, usize)> = BTreeMap::new();
    let mut global_defs: BTreeMap<String, (usize, String, usize)> = BTreeMap::new();
    for (u_idx, ((unit, doc), tree)) in units.iter().zip(&docs).zip(&trees).enumerate() {
        let Some(block) = tree.as_ref().and_then(|t| t.get_chunk_node().get_block()) else {
            continue;
        };
        let ns_var = ns_vars[u_idx].as_deref();
        let addon_ns = unit.namespace.as_deref();
        let mut locals = BTreeSet::new();
        collect_top_defs(
            &block,
            u_idx,
            unit,
            doc,
            addon_ns,
            ns_var,
            &mut locals,
            &mut ns_defs,
            &mut global_defs,
        );
    }

    let mut issues = Vec::new();
    let mut assigned_ns: BTreeSet<(String, String)> = BTreeSet::new();
    let mut assigned_globals: BTreeSet<String> = BTreeSet::new();
    let mut reported: BTreeSet<(String, usize, String)> = BTreeSet::new();
    for (u_idx, ((unit, doc), tree)) in units.iter().zip(&docs).zip(&trees).enumerate() {
        let Some(chunk) = tree.as_ref().map(|t| t.get_chunk_node()) else {
            continue;
        };
        let Some(block) = chunk.get_block() else {
            continue;
        };
        let guards = guards_from_chunk(&chunk);
        let ns_var = ns_vars[u_idx].as_deref();
        let addon_ns = unit.namespace.as_deref();
        let mut locals = BTreeSet::new();
        let mut ctx = LoadOrderCtx {
            u_idx,
            unit,
            doc,
            guards: &guards,
            addon_ns,
            ns_var,
            ns_defs: &ns_defs,
            global_defs: &global_defs,
            assigned_ns: &mut assigned_ns,
            assigned_globals: &mut assigned_globals,
            locals: &mut locals,
            reported: &mut reported,
            issues: &mut issues,
        };
        ctx.walk_block(&block);
    }
    issues
}

fn find_ns_var(block: &LuaBlock) -> Option<String> {
    for stat in block.get_stats() {
        if let LuaStat::LocalStat(local) = stat {
            let names: Vec<_> = local.get_local_name_list().collect();
            let mut values = local.get_value_exprs();
            if let (2, Some(rhs), None) = (names.len(), values.next(), values.next())
                && rhs.syntax().text() == "..."
            {
                return names[1]
                    .get_name_token()
                    .map(|tok| tok.get_text().to_owned());
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn collect_top_defs(
    block: &LuaBlock,
    u_idx: usize,
    unit: &LuaUnit,
    doc: &Document,
    addon_ns: Option<&str>,
    ns_var: Option<&str>,
    locals: &mut BTreeSet<String>,
    ns_defs: &mut BTreeMap<(String, String), (usize, String, usize)>,
    global_defs: &mut BTreeMap<String, (usize, String, usize)>,
) {
    let line_of = |node: &LuaStat| {
        source_location(&unit.path, doc, &unit.inline_lines, syntax::start(node)).line
    };
    for stat in block.get_stats() {
        match &stat {
            LuaStat::LocalStat(local) => {
                for name in local
                    .get_local_name_list()
                    .filter_map(|n| n.get_name_token())
                {
                    locals.insert(name.get_text().to_owned());
                }
            }
            LuaStat::LocalFuncStat(fun) => {
                if let Some(name) = fun.get_local_name().and_then(|n| n.get_name_token()) {
                    locals.insert(name.get_text().to_owned());
                }
            }
            LuaStat::AssignStat(assign) => {
                let (vars, _) = assign.get_var_and_expr_list();
                let line = line_of(&stat);
                for var in vars {
                    if let Some(path) = syntax::path(&var.to_expr()) {
                        record_def(
                            &path,
                            u_idx,
                            &unit.path,
                            line,
                            addon_ns,
                            ns_var,
                            locals,
                            ns_defs,
                            global_defs,
                        );
                    }
                }
            }
            LuaStat::FuncStat(fun) => {
                let line = line_of(&stat);
                if let Some(path) = fun
                    .get_func_name()
                    .and_then(|var| syntax::path(&var.to_expr()))
                {
                    record_def(
                        &path,
                        u_idx,
                        &unit.path,
                        line,
                        addon_ns,
                        ns_var,
                        locals,
                        ns_defs,
                        global_defs,
                    );
                }
            }
            LuaStat::IfStat(if_stat) => {
                if let Some(b) = if_stat.get_block() {
                    collect_top_defs(
                        &b,
                        u_idx,
                        unit,
                        doc,
                        addon_ns,
                        ns_var,
                        locals,
                        ns_defs,
                        global_defs,
                    );
                }
                for clause in if_stat.get_all_clause() {
                    if let Some(b) = clause.get_block() {
                        collect_top_defs(
                            &b,
                            u_idx,
                            unit,
                            doc,
                            addon_ns,
                            ns_var,
                            locals,
                            ns_defs,
                            global_defs,
                        );
                    }
                }
            }
            LuaStat::DoStat(do_stat) => {
                if let Some(b) = do_stat.get_block() {
                    collect_top_defs(
                        &b,
                        u_idx,
                        unit,
                        doc,
                        addon_ns,
                        ns_var,
                        locals,
                        ns_defs,
                        global_defs,
                    );
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_def(
    path: &str,
    u_idx: usize,
    unit_path: &str,
    line: usize,
    addon_ns: Option<&str>,
    ns_var: Option<&str>,
    locals: &BTreeSet<String>,
    ns_defs: &mut BTreeMap<(String, String), (usize, String, usize)>,
    global_defs: &mut BTreeMap<String, (usize, String, usize)>,
) {
    if let (Some(addon_ns), Some(ns_var)) = (addon_ns, ns_var)
        && let Some(rest) = path.strip_prefix(ns_var).and_then(|s| s.strip_prefix('.'))
        && let Some(field) = rest.split('.').next()
        && !field.is_empty()
    {
        ns_defs
            .entry((addon_ns.to_owned(), field.to_owned()))
            .or_insert_with(|| (u_idx, unit_path.to_owned(), line));
        return;
    }
    if !path.contains('.') && !locals.contains(path) {
        global_defs
            .entry(path.to_owned())
            .or_insert_with(|| (u_idx, unit_path.to_owned(), line));
    }
}

struct LoadOrderCtx<'a> {
    u_idx: usize,
    unit: &'a LuaUnit,
    doc: &'a Document,
    guards: &'a GuardInfo,
    addon_ns: Option<&'a str>,
    ns_var: Option<&'a str>,
    ns_defs: &'a BTreeMap<(String, String), (usize, String, usize)>,
    global_defs: &'a BTreeMap<String, (usize, String, usize)>,
    assigned_ns: &'a mut BTreeSet<(String, String)>,
    assigned_globals: &'a mut BTreeSet<String>,
    locals: &'a mut BTreeSet<String>,
    reported: &'a mut BTreeSet<(String, usize, String)>,
    issues: &'a mut Vec<LoadOrderIssue>,
}

impl LoadOrderCtx<'_> {
    fn walk_block(&mut self, block: &LuaBlock) {
        for stat in block.get_stats() {
            match stat {
                LuaStat::LocalStat(local) => {
                    for expr in local.get_value_exprs() {
                        self.walk_expr(&expr, None);
                    }
                    for name in local
                        .get_local_name_list()
                        .filter_map(|n| n.get_name_token())
                    {
                        self.locals.insert(name.get_text().to_owned());
                    }
                }
                LuaStat::LocalFuncStat(fun) => {
                    if let Some(name) = fun.get_local_name().and_then(|n| n.get_name_token()) {
                        self.locals.insert(name.get_text().to_owned());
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
                            && self.ns_var.is_some_and(|v| prefix_path != v)
                        {
                            self.walk_expr(&prefix, None);
                        }
                        if let Some(path) = syntax::path(&expr) {
                            self.mark_assigned(&path);
                        }
                    }
                }
                LuaStat::FuncStat(fun) => {
                    if let Some(path) = fun
                        .get_func_name()
                        .and_then(|var| syntax::path(&var.to_expr()))
                    {
                        self.mark_assigned(&path);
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

    fn ns_field<'b>(&self, path: &'b str) -> Option<&'b str> {
        let ns_var = self.ns_var?;
        let rest = path.strip_prefix(ns_var)?.strip_prefix('.')?;
        let field = rest.split('.').next()?;
        (!field.is_empty()).then_some(field)
    }

    fn mark_assigned(&mut self, path: &str) {
        if let (Some(addon_ns), Some(field)) = (self.addon_ns, self.ns_field(path)) {
            self.assigned_ns
                .insert((addon_ns.to_owned(), field.to_owned()));
            return;
        }
        if !path.contains('.') && !self.locals.contains(path) {
            self.assigned_globals.insert(path.to_owned());
        }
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
                        && !self.locals.contains(&name)
                        && !self.assigned_globals.contains(&name)
                    {
                        let offset = syntax::start(&prefix);
                        let line = source_location(
                            &self.unit.path,
                            self.doc,
                            &self.unit.inline_lines,
                            offset,
                        )
                        .line;
                        if !self.guards.is_guarded(offset, &name, &|_| false)
                            && let Some((def_unit, def_path, def_line)) =
                                self.global_defs.get(&name)
                            && (*def_unit > self.u_idx
                                || (*def_unit == self.u_idx && *def_line > line))
                        {
                            let detail = format!(
                                "{name} called before definition (defined in {def_path}:{def_line})"
                            );
                            if self
                                .reported
                                .insert((self.unit.path.clone(), line, name.clone()))
                            {
                                self.issues.push(LoadOrderIssue {
                                    path: self.unit.path.clone(),
                                    line,
                                    detail,
                                });
                            }
                        }
                    }
                    self.walk_expr(&prefix, None);
                }
                for arg in syntax::args(call) {
                    self.walk_expr(&arg, None);
                }
            }
            LuaExpr::IndexExpr(_) => {
                if let Some(path) = syntax::path(expr)
                    && let (Some(addon_ns), Some(field)) = (self.addon_ns, self.ns_field(&path))
                {
                    if self_init_field == Some(field) {
                        return;
                    }
                    let offset = syntax::start(expr);
                    let line =
                        source_location(&self.unit.path, self.doc, &self.unit.inline_lines, offset)
                            .line;
                    let key = (addon_ns.to_owned(), field.to_owned());
                    if !self.assigned_ns.contains(&key)
                        && !self.guards.is_guarded(offset, &path, &|_| false)
                        && !self.guards.in_existence_condition(offset)
                        && let Some((def_unit, def_path, def_line)) = self.ns_defs.get(&key)
                        && (*def_unit > self.u_idx || (*def_unit == self.u_idx && *def_line > line))
                    {
                        let detail = format!(
                            "ns.{field} read before assignment (defined in {def_path}:{def_line})"
                        );
                        if self.reported.insert((
                            self.unit.path.clone(),
                            line,
                            format!("ns.{field}"),
                        )) {
                            self.issues.push(LoadOrderIssue {
                                path: self.unit.path.clone(),
                                line,
                                detail,
                            });
                        }
                    }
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
    let _ = writeln!(out, "\n---@class LycheeFrame: Frame");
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
    units: &[LuaUnit],
    docs: &[Document],
    frames: &[Frame],
    api: &[ApiRecord],
    env: &GlobalEnv,
    defs: &mut String,
) -> Vec<SemanticSource> {
    let mut namespaces = BTreeMap::new();
    let trees: Vec<_> = docs
        .iter()
        .map(|doc| syntax::parse(doc.text()).ok())
        .collect();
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
    units
        .iter()
        .zip(docs)
        .zip(trees)
        .map(|((unit, doc), tree)| {
            let Some(tree) = tree else {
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
                        let mut annot = String::from("\n---@class ");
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
                        patches.push((at, at, annot));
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
