use super::{DeclarationKind, bindings};
use crate::{api_doc::is_lua_name, syntax};
use emmylua_parser::{LuaAstNode, LuaAstToken, LuaExpr, LuaStat};
use std::collections::{BTreeMap, BTreeSet};

/// Additional snapshot globals, table members and TOC saved variables known to the validator.
#[derive(Debug, Default, Clone)]
pub struct GlobalEnv {
    /// Top-level Lua globals defined in the snapshot for the target product.
    pub globals: BTreeSet<String>,
    /// Confirmed client capabilities. A call site alone can be behind an existence guard.
    pub api_objects: BTreeSet<String>,
    /// String references supplied by the target UI localization environment.
    pub strings: BTreeSet<String>,
    /// Literal prefixes written by addon localization code.
    pub prefixes: BTreeSet<String>,
    /// Global table or mixin name -> member names declared in the snapshot.
    pub members: BTreeMap<String, BTreeSet<String>>,
    /// Snapshot-observed live undocumented C-APIs (bare globals and `C_*.*` calls)
    /// called in Blizzard's own UI code for the target product.
    pub observed_calls: BTreeSet<String>,
    /// Undocumented `C_*` namespaces observed in non-deprecated Blizzard UI code
    /// that have no `Blizzard_APIDocumentationGenerated` table in the snapshot.
    pub observed_namespaces: BTreeSet<String>,
    /// Addon TOC `SavedVariables` and `SavedVariablesPerCharacter` names.
    pub saved_variables: BTreeSet<String>,
}

impl GlobalEnv {
    pub(super) fn register_client_api<'a>(
        &mut self,
        api: impl Iterator<Item = &'a crate::api_doc::ApiRecord>,
    ) {
        use crate::{api_doc::ApiKind, builtins};
        for record in api.filter(|record| {
            record.kind == ApiKind::Function
                && !record.path.to_ascii_lowercase().contains("deprecated")
                && !record
                    .attributes
                    .get("Deprecated")
                    .is_some_and(|v| v == true)
        }) {
            self.api_objects.insert(record.name.clone());
            if let Some(namespace) = &record.namespace {
                self.api_objects.insert(namespace.clone());
            }
        }
        self.api_objects.extend(
            builtins::builtin_records()
                .into_iter()
                .map(|record| record.name),
        );
        self.api_objects.extend(
            builtins::BUILTIN_GLOBALS
                .iter()
                .map(|&name| name.to_owned()),
        );
        self.api_objects.extend(
            builtins::BUILTIN_TYPED_GLOBALS
                .iter()
                .map(|&(name, _)| name.to_owned()),
        );
    }

    /// Whether the selected client supplies this capability independently of installed addons.
    pub fn client_api_available(&self, path: &str) -> bool {
        self.api_objects.contains(path)
    }
}

/// Extract environment evidence from a Lua chunk, respecting lexical bindings.
pub fn lua_environment(text: &str) -> GlobalEnv {
    let mut env = GlobalEnv::default();
    let Ok(tree) = syntax::parse(text) else {
        return env;
    };
    let chunk = tree.get_chunk_node();
    let top_level = chunk.get_block();
    let mut writes = Vec::new();
    let locals = bindings(&chunk, |stat, name, kind| {
        if matches!(stat, LuaStat::AssignStat(_) | LuaStat::FuncStat(_)) {
            let is_top_level = top_level
                .as_ref()
                .is_some_and(|block| stat.syntax().parent().as_ref() == Some(block.syntax()));
            let native_object = if let LuaStat::AssignStat(assign) = stat {
                let (vars, exprs) = assign.get_var_and_expr_list();
                vars.iter().zip(exprs).any(|(var, expr)| {
                    let LuaExpr::CallExpr(call) = expr else {
                        return false;
                    };
                    syntax::path(&var.to_expr()).as_ref() == Some(&name)
                        && call
                            .get_prefix_expr()
                            .and_then(|p| syntax::path(&p))
                            .is_some_and(|factory| {
                                matches!(
                                    factory.as_str(),
                                    "setmetatable"
                                        | "CreateFromMixins"
                                        | "CreateFrame"
                                        | "CreateFont"
                                )
                            })
                })
            } else {
                false
            };
            writes.push((
                syntax::start(stat),
                name,
                is_top_level
                    && (native_object
                        || matches!(kind, DeclarationKind::Function | DeclarationKind::Table)),
            ));
        }
    });
    let is_local = |name: &str, offset: usize| {
        locals
            .get(name)
            .is_some_and(|ranges| ranges.iter().any(|r| r.contains(&offset)))
    };
    for (offset, name, api_object) in writes {
        let root = name.split('.').next().unwrap_or(&name);
        if !is_local(root, offset) && is_lua_name(root) {
            if api_object {
                env.api_objects.insert(name.clone());
                env.api_objects.insert(root.into());
            }
            if let Some((owner, member)) = name.split_once('.') {
                if is_lua_name(member) {
                    env.members
                        .entry(owner.into())
                        .or_default()
                        .insert(member.into());
                }
            } else {
                env.globals.insert(name);
            }
        }
    }
    for expr in chunk.descendants::<emmylua_parser::LuaNameExpr>() {
        if let Some(name) = expr.get_name_text()
            && is_global_string(&name)
            && !is_local(&name, syntax::start(&expr))
        {
            if expr
                .syntax()
                .parent()
                .and_then(emmylua_parser::LuaIndexExpr::cast)
                .and_then(|e| e.get_prefix_expr())
                .is_some_and(|e| e.syntax() == expr.syntax())
            {
                env.globals.insert(name);
            } else {
                env.strings.insert(name);
            }
        }
    }
    env
}

/// Collect names published by assignments to the Lua global environment.
pub fn collect_global_writes(text: &str, env: &mut GlobalEnv) {
    if !text.contains("_G") {
        return;
    }
    let Ok(tree) = syntax::parse(text) else {
        return;
    };
    let chunk = tree.get_chunk_node();
    let locals = bindings(&chunk, |_, _, _| {});
    let binding = |name: &str, at: usize| {
        locals.get(name).and_then(|ranges| {
            ranges
                .iter()
                .filter(|r| r.contains(&at))
                .map(|r| r.start)
                .max()
        })
    };
    let mut strings = BTreeMap::new();
    let mut tables: BTreeMap<(String, Option<usize>), BTreeSet<String>> = BTreeMap::new();
    for stat in chunk.descendants::<LuaStat>() {
        let at = syntax::start(&stat);
        let (names, values, local) = match &stat {
            LuaStat::LocalStat(s) => (
                s.get_local_name_list()
                    .map(|n| n.get_name_token().map(|t| t.get_text().to_owned()))
                    .collect::<Vec<_>>(),
                s.get_value_exprs().collect::<Vec<_>>(),
                true,
            ),
            LuaStat::AssignStat(s) => {
                let (vars, vals) = s.get_var_and_expr_list();
                (
                    vars.iter().map(|v| syntax::path(&v.to_expr())).collect(),
                    vals,
                    false,
                )
            }
            _ => continue,
        };
        for (name, value) in names.into_iter().zip(values) {
            let Some(name) = name else { continue };
            let root = name.split('.').next().unwrap_or(&name);
            let scope = if local {
                Some(syntax::end(&stat))
            } else {
                binding(root, at)
            };
            if let Some((owner, key)) = name.rsplit_once('.') {
                tables
                    .entry((owner.into(), scope))
                    .or_default()
                    .insert(key.into());
            }
            if let LuaExpr::TableExpr(t) = &value {
                tables.entry((name.clone(), scope)).or_default().extend(
                    t.get_fields()
                        .filter_map(|f| f.get_field_key().and_then(syntax::key_name)),
                );
            }
            if let Some(lit) = syntax::literal_string(&value) {
                strings.insert((name, scope), lit);
            }
        }
        let LuaStat::AssignStat(assign) = &stat else {
            continue;
        };
        if binding("_G", at).is_some() {
            continue;
        }
        for var in assign.get_var_and_expr_list().0 {
            let LuaExpr::IndexExpr(index) = var.to_expr() else {
                continue;
            };
            if index
                .get_prefix_expr()
                .and_then(|p| syntax::path(&p))
                .as_deref()
                != Some("_G")
            {
                continue;
            }
            let Some(key) = index.get_index_key() else {
                continue;
            };
            let emmylua_parser::LuaIndexKey::Expr(expr) = key else {
                if let Some(name) = syntax::key_name(key).filter(|s| is_lua_name(s)) {
                    env.globals.insert(name);
                }
                continue;
            };
            let prefix = match &expr {
                LuaExpr::BinaryExpr(bin)
                    if bin.get_op_token().is_some_and(|op| op.get_text() == "..") =>
                {
                    bin.get_exprs()
                        .and_then(|(a, _)| syntax::literal_string(&a))
                }
                LuaExpr::CallExpr(call)
                    if call
                        .get_prefix_expr()
                        .and_then(|p| syntax::path(&p))
                        .as_deref()
                        == Some("string.format") =>
                {
                    syntax::args(call)
                        .first()
                        .and_then(syntax::literal_string)
                        .and_then(|fmt| fmt.split_once('%').map(|(p, _)| p.into()))
                }
                _ => None,
            };
            if let Some(prefix) = prefix.filter(|p| {
                p.strip_suffix('_').is_some_and(|stem| {
                    stem.len() >= 3
                        && is_lua_name(stem)
                        && stem.bytes().any(|b| b.is_ascii_uppercase())
                        && stem
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                })
            }) {
                env.prefixes.insert(prefix);
                continue;
            }
            let Some(key) = syntax::path(&expr) else {
                continue;
            };
            if let Some(name) = strings
                .get(&(key.clone(), binding(&key, at)))
                .filter(|s| is_lua_name(s))
            {
                env.globals.insert(name.clone());
                continue;
            }
            for range in stat
                .syntax()
                .ancestors()
                .filter_map(emmylua_parser::LuaForRangeStat::cast)
            {
                if !range
                    .get_var_name_list()
                    .next()
                    .is_some_and(|n| n.get_text() == key)
                {
                    continue;
                }
                if let Some(LuaExpr::CallExpr(call)) = range.get_expr_list().next()
                    && call
                        .get_prefix_expr()
                        .and_then(|p| syntax::path(&p))
                        .as_deref()
                        == Some("pairs")
                    && let Some(source) = syntax::args(&call).first()
                {
                    if let Some(table) = syntax::path(source) {
                        let scope = binding(
                            table.split('.').next().unwrap_or(&table),
                            syntax::start(source),
                        );
                        if let Some(keys) = tables.get(&(table, scope)) {
                            env.globals
                                .extend(keys.iter().filter(|s| is_lua_name(s)).cloned());
                        }
                    } else if let LuaExpr::TableExpr(table) = source {
                        env.globals.extend(
                            table
                                .get_fields()
                                .filter_map(|f| f.get_field_key().and_then(syntax::key_name))
                                .filter(|s| is_lua_name(s)),
                        );
                    }
                }
                break;
            }
        }
    }
}

/// Naming convention for global localization tokens used by WoW UI source.
pub(crate) fn is_global_string(name: &str) -> bool {
    name.len() >= 3
        && name.as_bytes()[0].is_ascii_uppercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}
