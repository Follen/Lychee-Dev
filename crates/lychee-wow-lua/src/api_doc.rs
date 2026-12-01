//! Static extraction and IDE representation of Blizzard API metadata.
use std::{
    collections::{BTreeMap, BTreeSet},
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
                        .map(|expr| StaticValue::parse(expr, &bindings, 0))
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
                            collect_records(path, document, line_offset, &keyed, &mut output);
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
        sequence: Vec<Self>,
    },
    Unresolved,
}

impl StaticValue {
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
            LuaExpr::TableExpr(table) => {
                let mut keyed = BTreeMap::new();
                let mut sequence = Vec::new();
                for field in table.get_fields() {
                    let value = field.get_value_expr().map_or(Self::Unresolved, |value| {
                        Self::parse(&value, bindings, depth + 1)
                    });
                    if field.is_value_field() {
                        sequence.push(value);
                    } else if let Some(key) = field.get_field_key().and_then(syntax::key_name) {
                        use std::collections::btree_map::Entry;
                        match keyed.entry(key) {
                            Entry::Vacant(entry) => {
                                entry.insert(value);
                            }
                            Entry::Occupied(mut entry) => {
                                entry.insert(Self::Unresolved);
                            }
                        }
                    } else {
                        sequence.push(Self::Unresolved);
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
            } => keyed.values().chain(sequence).any(Self::has_unresolved),
            Self::Literal(_) => false,
        }
    }

    fn json(&self) -> Value {
        match self {
            Self::Literal(value) => value.clone(),
            Self::Unresolved => Value::Null,
            Self::Table {
                keyed, sequence, ..
            } if keyed.is_empty() => Value::Array(sequence.iter().map(Self::json).collect()),
            Self::Table {
                keyed, sequence, ..
            } => {
                let mut fields: Map<_, _> = keyed
                    .iter()
                    .map(|(key, value)| (key.clone(), value.json()))
                    .collect();
                for (i, value) in sequence.iter().enumerate() {
                    fields
                        .entry((i + 1).to_string())
                        .or_insert_with(|| value.json());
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
    ] {
        if let Some(StaticValue::Table { sequence, .. }) = fields.get(key) {
            for child in sequence {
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
    let documentation = match fields.get("Documentation") {
        Some(StaticValue::Table { sequence, .. }) => sequence
            .iter()
            .filter_map(|v| v.string().map(str::to_owned))
            .collect(),
        Some(value) => value.string().map(str::to_owned).into_iter().collect(),
        _ => Vec::new(),
    };
    let attributes = fields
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
            ) && !is_security(key)
        })
        .map(|(key, value)| (key.clone(), value.json()))
        .collect();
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

fn slots(fields: &Fields, key: &str) -> Vec<ApiSlot> {
    let Some(StaticValue::Table { sequence, .. }) = fields.get(key) else {
        return Vec::new();
    };
    sequence
        .iter()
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
            }
        })
        .collect()
}

fn is_security(key: &str) -> bool {
    key.contains("Secret")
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
    let mut out = String::from("---@meta\n");
    let scripts: BTreeSet<_> = records
        .iter()
        .filter(|r| r.kind == ApiKind::ScriptObject)
        .map(|r| r.name.as_str())
        .collect();
    let declared: BTreeSet<_> = records
        .iter()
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
    let mut types = BTreeSet::new();
    let mut namespaces = BTreeSet::new();
    let mut emitted = BTreeSet::new();
    let mut callables = BTreeSet::new();
    let duplicates: BTreeSet<_> = records
        .iter()
        .filter(|record| record.kind.is_callable())
        .map(|record| (record.kind, &record.name))
        .filter(|key| !callables.insert(*key))
        .collect();
    for record in records {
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
        let _ = writeln!(out, "---@alias {ty} any");
    }
    for ns in namespaces.difference(&scripts) {
        let _ = writeln!(out, "{ns} = {{}}");
    }
    if records
        .iter()
        .any(|record| record.kind == ApiKind::Enumeration)
    {
        out.push_str("Enum = Enum or {}\n");
    }
    if records
        .iter()
        .any(|record| record.kind == ApiKind::Constants)
    {
        out.push_str("Constants = Constants or {}\n");
    }
    let mut records: Vec<_> = records.iter().collect();
    records.sort_by_key(|record| (record.kind == ApiKind::Function, &record.name));
    for record in records {
        let key = (record.kind, &record.name);
        if duplicates.contains(&key)
            || !emitted.insert(key)
            || !record.name.split('.').all(is_lua_name)
        {
            continue;
        }
        for line in record.documentation.iter().flat_map(|text| text.lines()) {
            let _ = writeln!(out, "--- {}", line.replace('\r', ""));
        }
        match record.kind {
            ApiKind::Function => {
                let params: Vec<_> = record
                    .arguments
                    .iter()
                    .enumerate()
                    .map(|(i, slot)| {
                        if is_lua_name(&slot.name)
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
                for (slot, name) in record.arguments.iter().zip(&params) {
                    let _ = writeln!(
                        out,
                        "---@param {name}{} {}",
                        if slot.nilable || slot.default.is_some() {
                            "?"
                        } else {
                            ""
                        },
                        slot_type(slot)
                    );
                }
                let may_return_nothing =
                    record.attributes.get("MayReturnNothing") == Some(&Value::Bool(true));
                for slot in &record.returns {
                    let ty = slot_type(slot);
                    let _ = writeln!(
                        out,
                        "---@return {ty}{}",
                        if may_return_nothing && !slot.nilable {
                            "?"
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
                    let _ = writeln!(out, "---@field {} {}", field.name, slot_type(field));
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
                let _ = writeln!(out, "{table}.{} = {{", record.name);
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
                out.push_str("}\n");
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
            ApiKind::Event => {}
        }
    }
    out
}

pub(crate) fn slot_type(slot: &ApiSlot) -> String {
    let mut ty = match slot.lua_type.as_str() {
        "bool" => "boolean".into(),
        "cstring" | "stringView" | "luaString" => "string".into(),
        "int" | "int32" | "int64" | "uint32" | "uint64" => "integer".into(),
        "float" | "double" => "number".into(),
        "table" | "luaTable" if slot.inner_type.as_deref().is_some_and(is_lua_name) => {
            format!("{}[]", slot.inner_type.as_deref().unwrap_or("any"))
        }
        "luaTable" => "table".into(),
        "luaFunction" => "function".into(),
        other if is_lua_name(other) || matches!(other, "nil" | "function") => other.into(),
        _ => "any".into(),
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
