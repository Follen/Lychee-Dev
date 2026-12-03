//! Static extraction and IDE representation of Blizzard API metadata.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt::Write,
};

use emmylua_parser::{LuaAstNode, LuaAstToken, LuaCallExpr, LuaExpr, LuaLiteralToken, LuaStat};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{encoding::Document, syntax};

/// Metadata record class.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ApiKind {
    Function,
    Event,
    Structure,
    Enumeration,
    Callback,
    ScriptObject,
    Constants,
    /// A documented secret predicate or precondition, such as `SecretWhenInCombat`.
    Predicate,
}

impl ApiKind {
    /// Whether definitions describe a Lua function or a callback signature.
    pub fn is_callable(self) -> bool {
        matches!(self, Self::Function | Self::Callback)
    }
}

/// An argument, return, payload, field or enumeration member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApiSlot {
    pub name: String,
    pub lua_type: String,
    pub nilable: bool,
    pub inner_type: Option<String>,
    pub default: Option<Value>,
    pub enum_value: Option<Value>,
    pub security: BTreeMap<String, Value>,
    /// Per-slot `Documentation` lines; absent in snapshots built before 3.2.10.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documentation: Vec<String>,
}

/// One declaration and its source, signature and security metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApiRecord {
    pub kind: ApiKind,
    pub name: String,
    pub namespace: Option<String>,
    pub system: Option<String>,
    pub path: String,
    pub line: usize,
    pub documentation: Vec<String>,
    pub arguments: Vec<ApiSlot>,
    pub returns: Vec<ApiSlot>,
    pub payload: Vec<ApiSlot>,
    pub fields: Vec<ApiSlot>,
    pub security: BTreeMap<String, Value>,
    pub attributes: BTreeMap<String, Value>,
}

/// Source location where metadata could not be resolved statically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApiIssue {
    pub line: usize,
    pub message: String,
}

/// Extracted declarations and explicit coverage gaps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ApiExtraction {
    pub records: Vec<ApiRecord>,
    pub issues: Vec<ApiIssue>,
}

/// Extract literal metadata from top-level registrations without evaluating Lua.
pub fn extract_api(path: &str, document: &Document) -> ApiExtraction {
    if !document.text().contains("AddDocumentationTable") {
        return ApiExtraction::default();
    }
    let tree = match syntax::parse(document.text()) {
        Ok(tree) => tree,
        Err(offset) => {
            return ApiExtraction {
                records: Vec::new(),
                issues: vec![ApiIssue {
                    line: document.line(offset),
                    message: syntax::COMPLEXITY_LIMIT.into(),
                }],
            };
        }
    };
    let mut output = ApiExtraction::default();
    let mut bindings = BTreeMap::new();
    let mut aliases = BTreeMap::<String, usize>::new();
    let mut binding_id = 0;
    if let Some(block) = tree.get_chunk_node().get_block() {
        for stat in block.get_stats() {
            match &stat {
                LuaStat::LocalStat(local) => {
                    let names: Vec<_> = local
                        .get_local_name_list()
                        .filter_map(|name| name.get_name_token())
                        .collect();
                    let values: Vec<_> = local
                        .get_value_exprs()
                        .map(|expr| {
                            let alias =
                                syntax::path(&expr).and_then(|name| aliases.get(&name).copied());
                            let value = StaticValue::parse(&expr, &bindings, 0);
                            (alias, value)
                        })
                        .collect();
                    if local.get_value_exprs().any(|expr| {
                        expr.descendants::<LuaCallExpr>().next().is_some()
                            || matches!(
                                expr,
                                LuaExpr::CallExpr(_)
                                    | LuaExpr::ClosureExpr(_)
                                    | LuaExpr::TableExpr(_)
                            )
                    }) {
                        invalidate_escaped(&stat, &mut bindings, &aliases);
                    }
                    let mut values = values.into_iter();
                    for name in names {
                        let name = name.get_text().to_owned();
                        let (alias, mut value) =
                            values.next().unwrap_or((None, StaticValue::Unresolved));
                        if let Some(id) = alias
                            && aliases.iter().any(|(old, other)| {
                                *other == id
                                    && matches!(bindings.get(old), Some(StaticValue::Unresolved))
                            })
                        {
                            value = StaticValue::Unresolved;
                        }
                        let alias = alias.unwrap_or_else(|| {
                            binding_id += 1;
                            binding_id
                        });
                        aliases.insert(name.clone(), alias);
                        bindings.insert(name, value);
                    }
                }
                LuaStat::CallExprStat(statement)
                    if statement.get_call_expr().is_some_and(is_registration) =>
                {
                    let Some(call) = statement.get_call_expr() else {
                        continue;
                    };
                    let line = document.line(syntax::start(&call));
                    if bindings.contains_key("APIDocumentation") {
                        output.issues.push(ApiIssue {
                            line,
                            message: "APIDocumentation is locally shadowed".into(),
                        });
                        continue;
                    }
                    match syntax::args(&call)
                        .first()
                        .map(|expr| StaticValue::registration_value(expr, &bindings))
                        .as_deref()
                    {
                        Some(StaticValue::Table {
                            line_offset, keyed, ..
                        }) if !keyed.is_empty() => {
                            if keyed.values().any(StaticValue::has_unresolved) {
                                output.issues.push(ApiIssue {
                                    line,
                                    message:
                                        "documentation contains nonliteral or duplicate fields"
                                            .into(),
                                });
                            }
                            collect_records(path, document, *line_offset, keyed, &mut output);
                        }
                        _ => output.issues.push(ApiIssue {
                            line,
                            message: "ambiguous documentation table binding".into(),
                        }),
                    }
                }
                _ => {
                    invalidate_escaped(&stat, &mut bindings, &aliases);
                    for call in stat
                        .descendants::<LuaCallExpr>()
                        .filter(|call| is_registration(call.clone()))
                    {
                        output.issues.push(ApiIssue {
                            line: document.line(syntax::start(&call)),
                            message: "documentation registration is inside dynamic control flow"
                                .into(),
                        });
                    }
                }
            }
        }
    }
    for error in tree.get_errors() {
        output.issues.push(ApiIssue {
            line: document.line(u32::from(error.range.start()) as usize),
            message: error.message.clone(),
        });
    }
    let mut callables = BTreeSet::new();
    for record in &output.records {
        if record.kind.is_callable() && !callables.insert((record.kind, &record.name)) {
            output.issues.push(ApiIssue {
                line: record.line,
                message: format!("duplicate callable documentation for {}", record.name),
            });
        }
    }
    output
}

fn is_registration(call: LuaCallExpr) -> bool {
    call.is_colon_call()
        && call
            .get_prefix_expr()
            .and_then(|expr| syntax::path(&expr))
            .as_deref()
            == Some("APIDocumentation.AddDocumentationTable")
}

// An alias can mutate a table even if the scanner never sees a direct field write.
fn invalidate_escaped(
    stat: &LuaStat,
    bindings: &mut BTreeMap<String, StaticValue>,
    aliases: &BTreeMap<String, usize>,
) {
    let affected: BTreeSet<_> = stat
        .descendants::<emmylua_parser::LuaNameExpr>()
        .filter_map(|expr| expr.get_name_text())
        .filter_map(|name| aliases.get(&name).copied())
        .collect();
    for (name, current) in bindings {
        if aliases.get(name).is_some_and(|id| affected.contains(id)) {
            *current = StaticValue::Unresolved;
        }
    }
}

#[derive(Debug, Clone)]
enum StaticValue {
    Literal(Value),
    Table {
        line_offset: usize,
        keyed: BTreeMap<String, Self>,
        sequence: BTreeMap<i64, Self>,
    },
    Unresolved,
}

impl StaticValue {
    fn registration_value<'a>(
        expr: &LuaExpr,
        bindings: &'a BTreeMap<String, Self>,
    ) -> Cow<'a, Self> {
        if let LuaExpr::NameExpr(name) = expr
            && let Some(value) = name.get_name_text().and_then(|key| bindings.get(&key))
        {
            return Cow::Borrowed(value);
        }
        Cow::Owned(Self::parse(expr, bindings, 0))
    }

    fn parse(expr: &LuaExpr, bindings: &BTreeMap<String, Self>, depth: usize) -> Self {
        if depth >= 48 {
            return Self::Unresolved;
        }
        match expr {
            LuaExpr::NameExpr(name) => name
                .get_name_text()
                .and_then(|key| bindings.get(&key))
                .filter(|value| depth == 0 || !matches!(value, Self::Table { .. }))
                .cloned()
                .unwrap_or(Self::Unresolved),
            LuaExpr::LiteralExpr(lit) => match lit.get_literal() {
                Some(LuaLiteralToken::String(token)) => Self::Literal(token.get_value().into()),
                Some(LuaLiteralToken::Bool(token)) => {
                    Self::Literal((token.get_text() == "true").into())
                }
                Some(LuaLiteralToken::Number(token)) => {
                    let number = match token.get_number_value() {
                        emmylua_parser::NumberResult::Int(n) => Value::from(n),
                        emmylua_parser::NumberResult::Float(n) => Value::from(n),
                        _ => return Self::Unresolved,
                    };
                    Self::Literal(number)
                }
                Some(LuaLiteralToken::Nil(_)) => Self::Literal(Value::Null),
                _ => Self::Unresolved,
            },
            LuaExpr::UnaryExpr(unary)
                if unary
                    .get_op_token()
                    .is_some_and(|token| token.get_text() == "-") =>
            {
                let Some(inner) = unary.get_expr() else {
                    return Self::Unresolved;
                };
                match Self::parse(&inner, bindings, depth + 1) {
                    Self::Literal(value) if value.is_i64() => value
                        .as_i64()
                        .and_then(i64::checked_neg)
                        .map_or(Self::Unresolved, |v| Self::Literal(v.into())),
                    Self::Literal(value) if value.is_f64() => value
                        .as_f64()
                        .map_or(Self::Unresolved, |v| Self::Literal((-v).into())),
                    _ => Self::Unresolved,
                }
            }
            LuaExpr::ParenExpr(paren) => paren.get_expr().map_or(Self::Unresolved, |expr| {
                Self::parse(&expr, bindings, depth + 1)
            }),
            // Generated docs name enum members symbolically, e.g. `{ Enum.SecretAspect.BarValue }`.
            LuaExpr::IndexExpr(_) => syntax::path(expr)
                .filter(|path| path.starts_with("Enum.") && !bindings.contains_key("Enum"))
                .map_or(Self::Unresolved, |path| Self::Literal(path.into())),
            LuaExpr::TableExpr(table) => {
                let mut keyed = BTreeMap::new();
                let mut sequence = BTreeMap::new();
                let mut next = 0;
                for field in table.get_fields() {
                    let value = field.get_value_expr().map_or(Self::Unresolved, |value| {
                        Self::parse(&value, bindings, depth + 1)
                    });
                    let index = if field.is_value_field() {
                        next += 1;
                        Some(next)
                    } else if let Some(emmylua_parser::LuaIndexKey::Integer(token)) =
                        field.get_field_key()
                        && let emmylua_parser::NumberResult::Int(n) = token.get_number_value()
                        && n > 0
                    {
                        Some(n)
                    } else {
                        None
                    };
                    if let Some(index) = index {
                        sequence
                            .entry(index)
                            .and_modify(|v| *v = Self::Unresolved)
                            .or_insert(value);
                    } else if let Some(key) = field.get_field_key().and_then(syntax::key_name) {
                        keyed
                            .entry(key)
                            .and_modify(|v| *v = Self::Unresolved)
                            .or_insert(value);
                    } else {
                        next += 1;
                        sequence.insert(next, Self::Unresolved);
                    }
                }
                Self::Table {
                    line_offset: syntax::start(table),
                    keyed,
                    sequence,
                }
            }
            _ => Self::Unresolved,
        }
    }

    fn has_unresolved(&self) -> bool {
        match self {
            Self::Unresolved => true,
            Self::Table {
                keyed, sequence, ..
            } => keyed
                .values()
                .chain(sequence.values())
                .any(Self::has_unresolved),
            Self::Literal(_) => false,
        }
    }

    fn json(&self) -> Value {
        match self {
            Self::Literal(value) => value.clone(),
            Self::Unresolved => Value::Null,
            Self::Table {
                keyed, sequence, ..
            } if keyed.is_empty() && sequence.keys().copied().eq((1..).take(sequence.len())) => {
                Value::Array(sequence.values().map(Self::json).collect())
            }
            Self::Table {
                keyed, sequence, ..
            } => {
                let mut fields: Map<_, _> = keyed
                    .iter()
                    .map(|(key, value)| (key.clone(), value.json()))
                    .collect();
                for (i, value) in sequence {
                    fields.entry(i.to_string()).or_insert_with(|| value.json());
                }
                Value::Object(fields)
            }
        }
    }

    fn string(&self) -> Option<&str> {
        if let Self::Literal(value) = self {
            value.as_str()
        } else {
            None
        }
    }
}

type Fields = BTreeMap<String, StaticValue>;

fn string<'a>(fields: &'a Fields, key: &str) -> Option<&'a str> {
    fields.get(key)?.string()
}

fn kind(name: &str) -> Option<ApiKind> {
    Some(match name {
        "Function" => ApiKind::Function,
        "Event" => ApiKind::Event,
        "Structure" => ApiKind::Structure,
        "Enumeration" => ApiKind::Enumeration,
        "Callback" | "CallbackType" => ApiKind::Callback,
        "ScriptObject" => ApiKind::ScriptObject,
        "Constants" => ApiKind::Constants,
        _ => return None,
    })
}

fn collect_records(
    path: &str,
    doc: &Document,
    offset: usize,
    fields: &Fields,
    out: &mut ApiExtraction,
) {
    let system = string(fields, "Name");
    let namespace = string(fields, "Namespace");
    let namespace_unresolved = matches!(fields.get("Namespace"), Some(StaticValue::Unresolved));
    let root_kind = string(fields, "Type").and_then(kind);
    if let Some(kind) = root_kind
        && (kind != ApiKind::Function || !namespace_unresolved)
    {
        push_record(
            path,
            doc.line(offset),
            fields,
            RecordContext {
                kind,
                system: None,
                namespace,
            },
            out,
        );
    }
    for (key, fallback) in [
        ("Functions", Some(ApiKind::Function)),
        ("Events", Some(ApiKind::Event)),
        ("Tables", None),
        ("Callbacks", Some(ApiKind::Callback)),
        ("ScriptObjects", Some(ApiKind::ScriptObject)),
        ("Predicates", Some(ApiKind::Predicate)),
    ] {
        if let Some(StaticValue::Table { sequence, .. }) = fields.get(key) {
            for child in sequence.values() {
                if let StaticValue::Table {
                    line_offset, keyed, ..
                } = child
                {
                    let line = doc.line(*line_offset);
                    if let Some(kind) = string(keyed, "Type").and_then(kind).or(fallback) {
                        let child_namespace = string(keyed, "Namespace");
                        if kind == ApiKind::Function
                            && (matches!(keyed.get("Namespace"), Some(StaticValue::Unresolved))
                                || (namespace_unresolved && child_namespace.is_none()))
                        {
                            out.issues.push(ApiIssue {
                                line,
                                message: "function namespace is ambiguous".into(),
                            });
                            continue;
                        }
                        let namespace = child_namespace
                            .or(namespace)
                            .or(system.filter(|_| root_kind == Some(ApiKind::ScriptObject)));
                        push_record(
                            path,
                            line,
                            keyed,
                            RecordContext {
                                kind,
                                system,
                                namespace,
                            },
                            out,
                        );
                    } else {
                        out.issues.push(ApiIssue {
                            line,
                            message: "unrecognized documentation record type".into(),
                        });
                    }
                }
            }
        }
    }
}

struct RecordContext<'a> {
    kind: ApiKind,
    system: Option<&'a str>,
    namespace: Option<&'a str>,
}

fn push_record(
    path: &str,
    line: usize,
    fields: &Fields,
    ctx: RecordContext<'_>,
    out: &mut ApiExtraction,
) {
    let name = if ctx.kind == ApiKind::Event {
        string(fields, "LiteralName").or_else(|| string(fields, "Name"))
    } else {
        string(fields, "Name")
    };
    let Some(name) = name else {
        out.issues.push(ApiIssue {
            line,
            message: "documentation record has no static name".into(),
        });
        return;
    };
    let qualified = if ctx.kind == ApiKind::Function
        && let Some(namespace) = ctx.namespace
    {
        format!("{namespace}.{name}")
    } else {
        name.into()
    };
    let documentation = doc_lines(fields);
    let mut attributes: BTreeMap<String, Value> = fields
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "Name"
                    | "Type"
                    | "Namespace"
                    | "Documentation"
                    | "Arguments"
                    | "Returns"
                    | "Payload"
                    | "Fields"
                    | "Values"
                    | "Functions"
                    | "Events"
                    | "Tables"
                    | "Callbacks"
                    | "ScriptObjects"
                    | "Predicates"
            ) && (ctx.kind == ApiKind::Predicate || !is_security(key))
        })
        .map(|(key, value)| (key.clone(), value.json()))
        .collect();
    if ctx.kind == ApiKind::Predicate
        && let Some(kind) = string(fields, "Type")
    {
        attributes.insert("PredicateType".into(), kind.into());
    }
    out.records.push(ApiRecord {
        kind: ctx.kind,
        name: qualified,
        namespace: ctx.namespace.map(str::to_owned),
        system: ctx.system.map(str::to_owned),
        path: path.into(),
        line,
        documentation,
        attributes,
        arguments: slots(fields, "Arguments"),
        returns: slots(fields, "Returns"),
        payload: slots(fields, "Payload"),
        fields: slots(
            fields,
            if fields.contains_key("Fields") {
                "Fields"
            } else {
                "Values"
            },
        ),
        security: security(fields),
    });
}

fn doc_lines(fields: &Fields) -> Vec<String> {
    match fields.get("Documentation") {
        Some(StaticValue::Table { sequence, .. }) => sequence
            .values()
            .filter_map(|v| v.string().map(str::to_owned))
            .collect(),
        Some(value) => value.string().map(str::to_owned).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn slots(fields: &Fields, key: &str) -> Vec<ApiSlot> {
    let Some(StaticValue::Table { sequence, .. }) = fields.get(key) else {
        return Vec::new();
    };
    sequence
        .values()
        .enumerate()
        .map(|(index, child)| {
            let StaticValue::Table { keyed, .. } = child else {
                return ApiSlot {
                    name: format!("slot{}", index + 1),
                    lua_type: "any".into(),
                    nilable: true,
                    inner_type: None,
                    default: None,
                    enum_value: None,
                    security: BTreeMap::new(),
                    documentation: Vec::new(),
                };
            };
            ApiSlot {
                name: string(keyed, "Name")
                    .map_or_else(|| format!("slot{}", index + 1), str::to_owned),
                lua_type: string(keyed, "Type").unwrap_or("any").into(),
                nilable: keyed
                    .get("Nilable")
                    .is_some_and(|value| value.json() == true),
                inner_type: string(keyed, "InnerType").map(str::to_owned),
                default: keyed.get("Default").map(StaticValue::json),
                enum_value: keyed
                    .get("EnumValue")
                    .or_else(|| keyed.get("Value"))
                    .map(StaticValue::json),
                security: security(keyed),
                documentation: doc_lines(keyed),
            }
        })
        .collect()
}

fn is_security(key: &str) -> bool {
    key == "StrideIndex"
        || key.contains("Secret")
        || key.contains("Restrict")
        || key.contains("Protect")
        || key.starts_with("Requires")
}

fn security(fields: &Fields) -> BTreeMap<String, Value> {
    fields
        .iter()
        .filter(|(key, _)| is_security(key))
        .map(|(key, value)| (key.clone(), value.json()))
        .collect()
}

/// Emit a Lua 5.1 annotation file which can be indexed virtually or opened in an IDE.
pub fn export_api_definitions(records: &[ApiRecord]) -> String {
    export_api_definition_chunks(records).concat()
}

/// Emit definitions as self-contained chunks: a `---@meta` header with aliases and
/// namespace tables first, then one chunk per declaration. Callers may pack chunks into
/// several files, provided each file starts with `---@meta`.
pub fn export_api_definition_chunks(records: &[ApiRecord]) -> Vec<String> {
    export_api_definition_chunks_for_limit(records, usize::MAX)
}

/// Emit oversized table declarations using one complete field assignment per line.
/// The byte budget excludes the per-file meta header.
pub fn export_api_definition_chunks_for_limit(
    records: &[ApiRecord],
    body_limit: usize,
) -> Vec<String> {
    definition_chunks(records, body_limit, None)
}

/// Sources and generated frame declarations that can observe the snapshot API.
pub(crate) struct ApiUses<'a> {
    names: HashSet<&'a str>,
    all_enums: bool,
    all_constants: bool,
    dynamic_globals: bool,
}

impl<'a> ApiUses<'a> {
    pub(crate) fn new(
        texts: impl Iterator<Item = &'a str>,
        referenced: &'a BTreeSet<String>,
    ) -> Self {
        let mut uses = Self {
            names: referenced.iter().map(String::as_str).collect(),
            all_enums: false,
            all_constants: false,
            dynamic_globals: false,
        };
        // Include annotations, literal keys, XML-generated types and all identifiers,
        // including member names. Extra matches in prose only enlarge the projection.
        let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        for mut text in texts.chain(referenced.iter().map(String::as_str)) {
            while let Some(start) = text.find(ident) {
                let token = &text[start..];
                let end = token.find(|c| !ident(c)).unwrap_or(token.len());
                let word = &token[..end];
                text = &token[end..];
                uses.names.insert(word);
                if matches!(word, "Enum" | "Constants") && !text.trim_start().starts_with('.') {
                    if word == "Enum" {
                        uses.all_enums = true;
                    } else {
                        uses.all_constants = true;
                    }
                }
            }
        }
        uses.dynamic_globals = [
            "_G",
            "_ENV",
            "getfenv",
            "setfenv",
            "setmetatable",
            "getmetatable",
            "loadstring",
            "load",
            "loadfile",
            "dofile",
            "global",
        ]
        .iter()
        .any(|name| uses.names.contains(name));
        uses
    }
}

pub(crate) fn analysis_definitions(records: &[ApiRecord], uses: &ApiUses<'_>) -> String {
    // EmmyLua treats "--- @alias" as an annotation, even with the space.
    // Preserve the complete file when documentation can declare additional names.
    let multiline = |s: &str| s.contains(['\r', '\n']);
    if records.iter().any(|r| {
        r.documentation
            .iter()
            .flat_map(|d| d.lines())
            .any(|line| line.trim_start().starts_with(['@', '|']))
            || r.security
                .iter()
                .any(|(key, value)| multiline(key) || value.as_str().is_some_and(multiline))
            || r.arguments
                .iter()
                .chain(&r.returns)
                .chain(&r.fields)
                .any(|slot| slot.security.keys().any(|key| multiline(key)))
    }) {
        return export_api_definitions(records);
    }
    definition_chunks(records, usize::MAX, Some(uses)).concat()
}

fn reachable_records<'a>(records: &[&'a ApiRecord], uses: &ApiUses<'a>) -> Vec<bool> {
    if uses.dynamic_globals {
        return vec![true; records.len()];
    }
    let mut names = uses.names.clone();
    names.extend([
        "Frame",
        "Object",
        "Region",
        "ScriptRegion",
        "FramePoint",
        "CreateFrame",
        "UIParent",
        "string",
        "table",
        "math",
        "io",
        "os",
        "coroutine",
        "debug",
        "package",
    ]);
    names.extend(
        crate::builtins::BUILTIN_TYPED_GLOBALS
            .iter()
            .map(|(_, ty)| *ty),
    );
    let mut keep = vec![false; records.len()];
    let mut systems = HashSet::new();
    loop {
        let mut expanded = false;
        for (i, &record) in records.iter().enumerate() {
            let namespace_used = record
                .namespace
                .as_deref()
                .is_some_and(|ns| names.contains(ns));
            if namespace_used && let Some(system) = record.system.as_deref() {
                expanded |= systems.insert(system);
            }
            if keep[i] {
                continue;
            }
            if record.kind == ApiKind::ScriptObject
                || (record.kind == ApiKind::Enumeration && uses.all_enums)
                || (record.kind == ApiKind::Constants && uses.all_constants)
                || names.contains(record.name.as_str())
                || namespace_used
                || record
                    .system
                    .as_deref()
                    .is_some_and(|system| systems.contains(system))
                || record
                    .name
                    .split_once('.')
                    .is_some_and(|(ns, _)| names.contains(ns))
            {
                keep[i] = true;
                expanded |= names.insert(&record.name);
                for slot in record
                    .arguments
                    .iter()
                    .chain(&record.returns)
                    .chain(&record.fields)
                    .chain(&record.payload)
                {
                    expanded |= names.insert(&slot.lua_type);
                    if let Some(inner) = &slot.inner_type {
                        expanded |= names.insert(inner);
                    }
                }
            }
        }
        if !expanded {
            return keep;
        }
    }
}

fn definition_chunks(
    records: &[ApiRecord],
    body_limit: usize,
    uses: Option<&ApiUses<'_>>,
) -> Vec<String> {
    let mut callables = BTreeSet::new();
    let duplicates: BTreeSet<_> = records
        .iter()
        .filter(|record| record.kind.is_callable())
        .map(|record| (record.kind, record.name.as_str()))
        .filter(|key| !callables.insert(*key))
        .collect();
    let documented: BTreeSet<_> = records.iter().map(|r| r.name.as_str()).collect();
    let builtins = crate::builtins::builtin_records_for_api(records);
    let combined = records.iter().chain(
        builtins
            .iter()
            .filter(|r| !documented.contains(r.name.as_str())),
    );
    let mut out = String::from("---@meta\n");
    let scripts: BTreeSet<&str> = combined
        .clone()
        .filter(|r| r.kind == ApiKind::ScriptObject)
        .map(|r| r.name.as_str())
        .collect();
    let widget_names: BTreeSet<&str> = crate::widgets::hierarchy()
        .map(|(name, _, _)| name)
        .collect();
    const SIMPLE_ALIASES: &[(&str, &str)] = &[
        ("SimpleObject", "Object"),
        ("SimpleFrameScriptObject", "FrameScriptObject"),
        ("SimpleScriptRegion", "ScriptRegion"),
        ("SimpleRegion", "Region"),
        ("SimpleTextureBase", "TextureBase"),
        ("SimpleTexture", "Texture"),
        ("SimpleMaskTexture", "MaskTexture"),
        ("SimpleLine", "Line"),
        ("SimpleFontString", "FontString"),
        ("SimpleFont", "Font"),
        ("SimpleFrame", "Frame"),
        ("SimpleButton", "Button"),
        ("SimpleCheckbox", "CheckButton"),
        ("SimpleStatusBar", "StatusBar"),
        ("SimpleSlider", "Slider"),
        ("SimpleEditBox", "EditBox"),
        ("SimpleScrollFrame", "ScrollFrame"),
        ("SimpleMessageFrame", "MessageFrame"),
        ("SimpleHTML", "SimpleHTML"),
        ("SimpleColorSelect", "ColorSelect"),
        ("SimpleCooldown", "Cooldown"),
        ("SimpleAnimGroup", "AnimationGroup"),
        ("SimpleAnim", "Animation"),
        ("SimpleControlPoint", "ControlPoint"),
        ("CScriptObject", "Object"),
    ];
    let mut declared: BTreeSet<&str> = combined
        .clone()
        .filter(|r| {
            matches!(
                r.kind,
                ApiKind::Structure
                    | ApiKind::Enumeration
                    | ApiKind::ScriptObject
                    | ApiKind::Callback
            )
        })
        .map(|r| r.name.as_str())
        .collect();
    declared.extend(widget_names.iter().copied());
    for (alias, _) in SIMPLE_ALIASES {
        declared.insert(alias);
    }
    let mut types = BTreeSet::new();
    let mut namespaces = BTreeSet::new();
    let mut emitted = BTreeSet::new();
    for record in combined.clone() {
        for slot in record
            .arguments
            .iter()
            .chain(&record.returns)
            .chain(&record.fields)
            .chain(&record.payload)
        {
            for ty in [Some(slot.lua_type.as_str()), slot.inner_type.as_deref()]
                .into_iter()
                .flatten()
            {
                if is_type_name(ty) && !declared.contains(ty) {
                    types.insert(ty);
                }
            }
        }
        if let Some(namespace) = record.namespace.as_deref().filter(|name| is_lua_name(name)) {
            namespaces.insert(namespace);
        }
    }
    for ty in types {
        let target = alias_target(ty);
        let _ = writeln!(out, "---@alias {ty} {target}");
    }
    for (widget, parent, classes) in crate::widgets::hierarchy() {
        let mut bases = Vec::new();
        if let Some(parent) = parent {
            bases.push(parent);
        }
        for class in classes {
            if scripts.contains(class) {
                bases.push(*class);
            }
        }
        if bases.is_empty() {
            let _ = writeln!(out, "---@class {widget}");
        } else {
            let _ = writeln!(out, "---@class {widget}: {}", bases.join(", "));
        }
    }
    for (alias, target) in SIMPLE_ALIASES {
        if *alias != *target && !scripts.contains(alias) {
            let _ = writeln!(out, "---@class {alias}: {target}");
        }
    }
    for ns in namespaces.difference(&scripts) {
        let _ = writeln!(out, "{ns} = {{}}");
    }
    if combined
        .clone()
        .any(|record| record.kind == ApiKind::Enumeration)
    {
        out.push_str("Enum = Enum or {}\n");
    }
    if combined
        .clone()
        .any(|record| record.kind == ApiKind::Constants)
    {
        out.push_str("Constants = Constants or {}\n");
    }
    for (name, ty) in crate::builtins::BUILTIN_TYPED_GLOBALS {
        let _ = writeln!(out, "---@type {ty}\n{name} = {name}");
    }
    out.push_str(
        "---@class BitLib\n\
         ---@field band fun(a: number, ...: number): number\n\
         ---@field bor fun(a: number, ...: number): number\n\
         ---@field bxor fun(a: number, ...: number): number\n\
         ---@field bnot fun(a: number): number\n\
         ---@field lshift fun(a: number, disp: number): number\n\
         ---@field rshift fun(a: number, disp: number): number\n\
         ---@field arshift fun(a: number, disp: number): number\n\
         ---@field mod fun(a: number, b: number): number\n\
         bit = bit or {}\n",
    );
    let mut chunks = vec![out];
    let documentation = |slot: &ApiSlot| {
        if uses.is_none() {
            slot_comment(slot)
        } else {
            String::new()
        }
    };
    let mut sorted: Vec<&ApiRecord> = combined.collect();
    if let Some(uses) = uses {
        let keep = reachable_records(&sorted, uses);
        let mut keep = keep.into_iter();
        sorted.retain(|_| keep.next() == Some(true));
    }
    sorted.sort_by_key(|record| (record.kind == ApiKind::Function, &record.name));
    for record in sorted {
        let key = (record.kind, record.name.as_str());
        if duplicates.contains(&key)
            || !emitted.insert(key)
            || !record.name.split('.').all(is_lua_name)
        {
            continue;
        }
        let mut out = String::new();
        if uses.is_none() {
            for line in record.documentation.iter().flat_map(|text| text.lines()) {
                let _ = writeln!(out, "--- {}", line.replace('\r', ""));
            }
            emit_security_comments(&mut out, &record.security);
        }
        match record.kind {
            ApiKind::Function => {
                if record.name.ends_with(".SetPoint") {
                    let _ = writeln!(
                        out,
                        "---@overload fun(self: self, point: FramePoint, offsetX: number, offsetY: number)"
                    );
                    let _ = writeln!(
                        out,
                        "---@overload fun(self: self, point: FramePoint, relativeTo?: ScriptRegion|string, offsetX?: number, offsetY?: number)"
                    );
                }
                if record.name == "CreateFrame" {
                    for (widget, _, _) in crate::widgets::hierarchy() {
                        if matches!(
                            widget,
                            "Frame"
                                | "Button"
                                | "CheckButton"
                                | "StatusBar"
                                | "Slider"
                                | "EditBox"
                                | "ScrollFrame"
                                | "MessageFrame"
                                | "SimpleHTML"
                                | "ColorSelect"
                                | "Cooldown"
                                | "GameTooltip"
                                | "Model"
                                | "PlayerModel"
                                | "DressUpModel"
                                | "ModelScene"
                                | "Minimap"
                        ) {
                            let _ = writeln!(
                                out,
                                "---@overload fun(frameType: '{widget}', name?: string, parent?: Frame, template?: string, id?: number): {widget}"
                            );
                        }
                    }
                }
                let params: Vec<_> = record
                    .arguments
                    .iter()
                    .enumerate()
                    .map(|(i, slot)| {
                        if slot.name == "..." && i + 1 == record.arguments.len() {
                            "...".to_owned()
                        } else if is_lua_name(&slot.name)
                            && !record.arguments[..i]
                                .iter()
                                .any(|prior| prior.name == slot.name)
                        {
                            slot.name.clone()
                        } else {
                            format!("arg{}", i + 1)
                        }
                    })
                    .collect();
                for (idx, (slot, name)) in record.arguments.iter().zip(&params).enumerate() {
                    let comment = documentation(slot);
                    let optional = slot.nilable
                        || slot.default.is_some()
                        || (record.name.ends_with(".SetPoint") && idx > 0);
                    let mut ty = slot_type(slot);
                    if optional && let Some(stripped) = ty.strip_suffix('?') {
                        ty = stripped.to_owned();
                    }
                    if slot.lua_type == "UnitTokenType" {
                        ty = format!("string|{ty}");
                    }
                    let _ = writeln!(
                        out,
                        "---@param {name}{} {ty}{comment}",
                        if optional && name != "..." { "?" } else { "" },
                    );
                }
                let may_return_nothing =
                    record.attributes.get("MayReturnNothing") == Some(&Value::Bool(true));
                for slot in &record.returns {
                    let ty = slot_type(slot);
                    let comment = documentation(slot);
                    let _ = writeln!(
                        out,
                        "---@return {ty}{} {}{comment}",
                        if may_return_nothing && !slot.nilable {
                            "?"
                        } else {
                            ""
                        },
                        if is_lua_name(&slot.name) {
                            slot.name.as_str()
                        } else {
                            ""
                        }
                    );
                }
                let name = if let Some((ns, member)) = record.name.split_once('.')
                    && scripts.contains(ns)
                {
                    format!("{ns}:{member}")
                } else {
                    record.name.clone()
                };
                let _ = writeln!(out, "function {}({}) end", name, params.join(", "));
            }
            ApiKind::Structure | ApiKind::ScriptObject => {
                let _ = writeln!(out, "---@class {}", record.name);
                for field in record
                    .fields
                    .iter()
                    .filter(|field| is_lua_name(&field.name))
                {
                    let comment = documentation(field);
                    let _ = writeln!(
                        out,
                        "---@field {} {}{comment}",
                        field.name,
                        slot_type(field)
                    );
                }
                if record.kind == ApiKind::ScriptObject {
                    let _ = writeln!(out, "{} = {{}}", record.name);
                }
            }
            ApiKind::Enumeration | ApiKind::Constants => {
                let table = if record.kind == ApiKind::Enumeration {
                    let _ = writeln!(out, "---@enum {}", record.name);
                    "Enum"
                } else {
                    "Constants"
                };
                let name = format!("{table}.{}", record.name);
                let table_start = out.len();
                let _ = writeln!(out, "{name} = {{");
                let fields_start = out.len();
                for field in record
                    .fields
                    .iter()
                    .filter(|field| is_lua_name(&field.name))
                {
                    let value = field
                        .enum_value
                        .as_ref()
                        .filter(|value| value.is_number() || value.is_boolean())
                        .map_or_else(|| "nil".into(), Value::to_string);
                    let _ = writeln!(out, "  {} = {value},", field.name);
                }
                if out.len().saturating_add(2) > body_limit {
                    let fields = out.split_off(fields_start);
                    out.truncate(table_start);
                    let _ = writeln!(out, "{name} = {{}}");
                    for field in fields.lines() {
                        let _ = writeln!(out, "{name}.{}", field.trim().trim_end_matches(','));
                    }
                } else {
                    out.push_str("}\n");
                }
            }
            ApiKind::Callback => {
                if record.arguments.is_empty() && record.returns.is_empty() {
                    let _ = writeln!(out, "---@alias {} function", record.name);
                } else {
                    let params: Vec<_> = record
                        .arguments
                        .iter()
                        .enumerate()
                        .map(|(index, slot)| {
                            let ty = slot_type(slot);
                            format!("arg{index}: {ty}")
                        })
                        .collect();
                    let returns = record.returns.iter().map(slot_type).collect::<Vec<_>>();
                    let suffix = if returns.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", returns.join(", "))
                    };
                    let _ = writeln!(
                        out,
                        "---@alias {} fun({}){suffix}",
                        record.name,
                        params.join(", ")
                    );
                }
            }
            ApiKind::Event | ApiKind::Predicate => {}
        }
        if !out.is_empty() {
            out.push('\n');
            chunks.push(out);
        }
    }
    chunks
}

fn emit_security_comments(out: &mut String, security: &BTreeMap<String, Value>) {
    if security.is_empty() {
        return;
    }
    let summary: Vec<String> = security
        .iter()
        .map(|(k, v)| match v {
            Value::Bool(true) => k.clone(),
            Value::String(s) => format!("{k}={s}"),
            other => format!("{k}={other}"),
        })
        .collect();
    let _ = writeln!(out, "--- Security: {}", summary.join(", "));
}

fn slot_comment(slot: &ApiSlot) -> String {
    let mut parts = Vec::new();
    for (k, v) in &slot.security {
        match v {
            Value::Bool(true) => parts.push(format!("[{k}]")),
            Value::Bool(false) => {}
            other => parts.push(format!("[{k}={other}]")),
        }
    }
    for line in slot.documentation.iter().flat_map(|t| t.lines()) {
        let trimmed = line.replace('\r', "").trim().to_owned();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" # {}", parts.join(" "))
    }
}

fn map_primitive_type(ty: &str) -> Option<&'static str> {
    match ty {
        "bool" => Some("boolean"),
        "cstring" | "stringView" | "luaString" => Some("string"),
        "int" | "int32" | "int64" | "uint32" | "uint64" | "float" | "double" => Some("number"),
        "luaTable" => Some("table"),
        "luaFunction" => Some("function"),
        _ => None,
    }
}

fn alias_target(ty: &str) -> &'static str {
    match ty {
        "UnitToken" | "UnitTokenVariant" | "FrameEvent" | "WOWGUID" | "FramePoint"
        | "AnchorPoint" | "DrawLayer" | "FrameStrata" | "BlendMode" | "JustifyHorizontal"
        | "JustifyVertical" | "FontAlphabet" | "uiAddon" => "string",
        "UnitTokenOptional" => "string?",
        "FileAsset" | "TextureAsset" | "TextureAssetDisk" | "ModelAsset" | "SpellIdentifier" => {
            "string|number"
        }
        "BigUInteger"
        | "BigInteger"
        | "WOWMONEY"
        | "time_t"
        | "uiUnit"
        | "uiMapID"
        | "luaIndex"
        | "normalizedValue"
        | "SingleColorValue"
        | "CalendarEventID"
        | "ClubId"
        | "ClubStreamId"
        | "GarrisonFollower"
        | "RecruitAcceptanceID"
        | "WeeklyRewardItemDBID" => "number",
        other if other.starts_with("kstring") => "string",
        _ => "any",
    }
}

pub(crate) fn slot_type(slot: &ApiSlot) -> String {
    let mut ty = match slot.lua_type.as_str() {
        "table" | "luaTable" => match slot.inner_type.as_deref() {
            Some(inner) if map_primitive_type(inner).is_some() => {
                format!("{}[]", map_primitive_type(inner).unwrap())
            }
            Some(inner) if is_lua_name(inner) => format!("{inner}[]"),
            _ => "table".into(),
        },
        other => {
            if let Some(mapped) = map_primitive_type(other) {
                mapped.into()
            } else if is_lua_name(other) || matches!(other, "nil" | "function") {
                other.into()
            } else {
                "any".into()
            }
        }
    };
    if slot.nilable {
        ty.push('?');
    }
    ty
}

fn is_type_name(name: &str) -> bool {
    is_lua_name(name)
        && !matches!(
            name,
            "any"
                | "unknown"
                | "number"
                | "integer"
                | "boolean"
                | "string"
                | "table"
                | "thread"
                | "userdata"
                | "bool"
                | "cstring"
                | "stringView"
                | "luaString"
                | "luaFunction"
                | "luaTable"
                | "int"
                | "int32"
                | "int64"
                | "uint32"
                | "uint64"
                | "float"
                | "double"
                | "self"
        )
}

pub(crate) fn is_lua_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| *byte == b'_' || byte.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
        && !matches!(
            name,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn projected_calls_retain_transitive_types_and_dynamic_globals() {
        let doc = Document::new(br#"
            APIDocumentation:AddDocumentationTable({Name="First", Namespace="C_First",
                Functions={{Type="Function", Name="Read", Returns={{Name="value", Type="Payload"}}}}})
            APIDocumentation:AddDocumentationTable({Name="Types", Tables={
                {Type="Structure", Name="Payload", Fields={{Name="items", Type="table", InnerType="ItemState"}}},
                {Type="Enumeration", Name="ItemState", Fields={{Name="Active", Type="number", EnumValue=1}}},
                {Type="Enumeration", Name="Unrelated", Fields={{Name="Other", Type="number", EnumValue=2}}}}})
            APIDocumentation:AddDocumentationTable({Name="Second", Namespace="C_Second",
                Functions={{Type="Function", Name="Unused"}}})
        "#.to_vec());
        let api = extract_api("Api.lua", &doc);
        assert!(api.issues.is_empty(), "{:?}", api.issues);
        let emit = |source: &str| {
            analysis_definitions(
                &api.records,
                &ApiUses::new([source].into_iter(), &BTreeSet::new()),
            )
        };
        let direct = emit("local result = C_First.Read()");
        assert!(direct.contains("function C_First.Read("));
        assert!(direct.contains("---@class Payload"));
        assert!(direct.contains("Enum.ItemState = {"));
        assert!(!direct.contains("Enum.Unrelated = {"));
        assert!(!direct.contains("function C_Second.Unused("));
        assert!(emit("local e = Enum; print(e[k])").contains("Enum.Unrelated = {"));
        assert!(emit("local e = _G; return e[k]").contains("function C_Second.Unused("));
        let mut tagged = api.records;
        tagged
            .last_mut()
            .unwrap()
            .documentation
            .push("@alias Embedded number".into());
        let names = BTreeSet::new();
        assert_eq!(
            analysis_definitions(
                &tagged,
                &ApiUses::new(["C_First.Read()"].into_iter(), &names)
            ),
            export_api_definitions(&tagged)
        );
    }
}
