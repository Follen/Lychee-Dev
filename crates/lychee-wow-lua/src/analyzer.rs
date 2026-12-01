//! WoW syntax facts and in-memory Lua 5.1 semantic analysis.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write,
    ops::Range,
    path::PathBuf,
    sync::Arc,
};

use emmylua_code_analysis::{
    EmmyLuaAnalysis, Emmyrc, EmmyrcLuaVersion, FileId, LuaSemanticDeclId, RenderLevel,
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
    scan(path, doc, &[], None)
}

fn scan(path: &str, doc: &Document, lines: &[usize], handler: Option<&str>) -> LuaFacts {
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
        let mut add = |name, kind| {
            output.declarations.push(Declaration {
                name,
                kind,
                location: location(syntax::start(&stat)),
                end_line: location(syntax::end(&stat)).line,
            });
        };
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
                        location: location(syntax::start(&call)),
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

/// Analyzes loaded Lua units against an immutable API and frame environment.
#[derive(Debug, Default)]
pub struct WowLuaAnalyzer {
    api: Vec<ApiRecord>,
    frames: Vec<Frame>,
}

impl WowLuaAnalyzer {
    /// Prepare the metadata used by each analysis.
    pub fn new(api: Vec<ApiRecord>, frames: Vec<Frame>) -> Self {
        Self { api, frames }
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
        defs.push_str(
            "\n---@param value any\n---@return boolean\nfunction issecretvalue(value) end\n",
        );
        defs.push_str("\n---@return boolean\nfunction InCombatLockdown() end\n");
        defs.push_str("\n---@return table\nfunction CreateFromMixins(...) end\nfunction Mixin(target, ...) return target end\n");
        if !self.api.iter().any(|record| record.name == "CreateFrame") {
            defs.push_str("\n---@param frameType string\n---@param name? string\n---@param parent? LycheeFrame\n---@param template? string\n---@param id? integer\n---@return LycheeFrame\nfunction CreateFrame(frameType, name, parent, template, id) end\n");
        }
        let sources = semantic_sources(units, &docs, &self.frames, &self.api, &mut defs);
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
        for (index, (unit, doc)) in units.iter().zip(&docs).enumerate() {
            let mut facts = scan(&unit.path, doc, &unit.inline_lines, unit.handler.as_deref());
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
                let location = location_at(offset);
                let code = serde_json::to_value(diag.code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default();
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
                if resolved || api_locations.contains_key(name.as_str()) {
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
                        edge.confidence == Confidence::Ambiguous
                            || (edge.kind == RelationshipKind::Call
                                && !resolved_calls.contains(&(edge.location.line, edge.to.clone()))
                                && !self.api.iter().any(|api| api.name == edge.to)
                                && !matches!(
                                    edge.to.as_str(),
                                    "issecretvalue"
                                        | "InCombatLockdown"
                                        | "Mixin"
                                        | "CreateFromMixins"
                                )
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

fn declaration_offset(declaration: LuaSemanticDeclId) -> Option<(FileId, usize)> {
    let (id, offset) = match declaration {
        LuaSemanticDeclId::LuaDecl(id) => (id.file_id, id.position),
        LuaSemanticDeclId::Member(id) => (id.file_id, id.get_position()),
        _ => return None,
    };
    Some((id, u32::from(offset) as usize))
}

fn frame_definitions(
    frames: &[Frame],
    api: &[ApiRecord],
    mixin_types: &BTreeMap<String, String>,
) -> String {
    let types: BTreeSet<_> = api
        .iter()
        .filter(|record| record.kind == crate::api_doc::ApiKind::ScriptObject)
        .map(|record| record.name.as_str())
        .collect();
    let mut out = String::new();
    let root_bases = [
        "Frame",
        "SimpleFrameAPI",
        "SimpleFrameScriptObjectAPI",
        "SimpleScriptRegionAPI",
        "SimpleObjectAPI",
    ]
    .into_iter()
    .filter(|name| types.contains(name))
    .collect::<Vec<_>>();
    let bases = if root_bases.is_empty() {
        String::new()
    } else {
        format!(": {}", root_bases.join(", "))
    };
    let _ = writeln!(out, "\n---@class LycheeFrame{bases}");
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
    for (owner, (class, frame)) in &layouts {
        let mut bases = vec!["LycheeFrame"];
        let native = format!("Simple{}API", frame.tag);
        for base in [&frame.tag, &native] {
            if types.contains(base.as_str()) && !root_bases.contains(&base.as_str()) {
                bases.push(base);
            }
        }
        for name in &frame.inherits {
            if let Some((base, _)) = layouts.get(name)
                && base != class
            {
                bases.push(base);
            }
        }
        bases.extend(
            frame
                .mixins
                .iter()
                .filter_map(|name| mixin_types.get(name).map(String::as_str)),
        );
        let _ = writeln!(out, "\n---@class {class}: {}", bases.join(", "));
        if let Some(fields) = keys.get(owner.as_str()) {
            for (key, ty) in fields {
                let _ = writeln!(out, "---@field {key} {ty}");
            }
        }
        if !frame.virtual_template && is_lua_name(owner) {
            let _ = writeln!(out, "{owner} = {{}}");
        }
    }
    out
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
    defs: &mut String,
) -> Vec<SemanticSource> {
    let mut namespaces = BTreeMap::new();
    let mut mixin_types: BTreeSet<_> = frames
        .iter()
        .flat_map(|frame| &frame.mixins)
        .filter(|name| name.split('.').all(is_lua_name))
        .cloned()
        .collect();
    let trees: Vec<_> = docs
        .iter()
        .map(|doc| syntax::parse(doc.text()).ok())
        .collect();
    for tree in trees.iter().flatten() {
        for call in tree.get_chunk_node().descendants::<LuaCallExpr>() {
            if let Some(name) = call.get_prefix_expr().and_then(|expr| syntax::path(&expr))
                && matches!(name.as_str(), "CreateFromMixins" | "Mixin")
            {
                mixin_types.extend(
                    syntax::args(&call)
                        .iter()
                        .skip(usize::from(name == "Mixin"))
                        .filter_map(syntax::path)
                        .filter(|name| name.split('.').all(is_lua_name)),
                );
            }
        }
    }
    let mixin_types: BTreeMap<_, _> = mixin_types
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, format!("LycheeMixin_{index}")))
        .collect();
    defs.push_str(&frame_definitions(frames, api, &mixin_types));
    let mut mixin_id = 0;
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
                if let Some(class) =
                    first_binding(stat.clone()).and_then(|name| mixin_types.get(&name))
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
                        patches.push((at, at, format!("\n---@class {class}\n")));
                    }
                }
            }
            for call in chunk.descendants::<LuaCallExpr>() {
                let Some(prefix) = call.get_prefix_expr() else {
                    continue;
                };
                let Some(callee) = syntax::path(&prefix) else {
                    continue;
                };
                if !matches!(callee.as_str(), "CreateFromMixins" | "Mixin") {
                    continue;
                }
                let args = syntax::args(&call);
                let bases: Vec<_> = args
                    .iter()
                    .skip(usize::from(callee == "Mixin"))
                    .filter_map(syntax::path)
                    .filter_map(|name| mixin_types.get(&name).cloned())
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
                let class = assigned
                    .and_then(|name| mixin_types.get(&name).cloned())
                    .unwrap_or_else(|| format!("LycheeCombined_{mixin_id}"));
                mixin_id += 1;
                let _ = writeln!(
                    defs,
                    "\n---@class {class}: {}\n---@return {class}\nfunction {factory}(...) end",
                    bases.join(", ")
                );
                patches.push((syntax::start(&prefix), syntax::end(&prefix), factory));
                if callee == "Mixin"
                    && let Some(target) = args
                        .first()
                        .and_then(syntax::path)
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
                    handler.push_str("---@type LycheeFrame\nlocal self\n");
                }
                handler.push_str("---@type string\nlocal event\n");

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
