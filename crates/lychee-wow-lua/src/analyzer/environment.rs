use super::bindings;
use crate::{
    api_doc::{ApiRecord, is_lua_name},
    builtins, syntax,
};
use emmylua_parser::{LuaAstNode, LuaStat};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Names with explicit declarations in the selected environment.
#[derive(Debug, Default, Clone)]
pub struct GlobalEnv {
    pub globals: BTreeSet<String>,
    pub members: BTreeMap<String, BTreeSet<String>>,
    /// BaseTag names from the selected client's GlobalStrings.db2.
    pub global_strings: BTreeSet<String>,
    pub saved_variables: BTreeSet<String>,
}

fn visit_nonlocal_literal_writes(text: &str, mut visit: impl FnMut(&str, bool)) {
    let Ok(tree) = syntax::parse(text) else {
        return;
    };
    let chunk = tree.get_chunk_node();
    let top = chunk.get_block();
    let mut writes = Vec::new();
    let locals = bindings(&chunk, |stat, path, _| {
        if matches!(stat, LuaStat::AssignStat(_) | LuaStat::FuncStat(_)) {
            let top_level = top
                .as_ref()
                .is_some_and(|block| stat.syntax().parent().as_ref() == Some(block.syntax()));
            writes.push((syntax::start(stat), path, top_level));
        }
    });
    for (offset, path, top_level) in writes {
        let root = path.split('.').next().unwrap_or(&path);
        if !locals
            .get(root)
            .is_some_and(|ranges| ranges.iter().any(|r| r.contains(&offset)))
        {
            visit(&path, top_level);
        }
    }
}

/// Export top-level declarations, explicit members and literal writes through _G.
pub fn lua_environment(text: &str) -> GlobalEnv {
    let mut env = GlobalEnv::default();
    visit_nonlocal_literal_writes(text, |path, top_level| {
        if let Some(name) = path.strip_prefix("_G.") {
            if is_lua_name(name) {
                env.globals.insert(name.into());
            }
        } else if let Some((table, member)) = path.split_once('.') {
            if is_lua_name(table) && is_lua_name(member) {
                env.members
                    .entry(table.into())
                    .or_default()
                    .insert(member.into());
            }
        } else if top_level && is_lua_name(path) {
            env.globals.insert(path.into());
        }
    });
    env
}

/// Add literal _G.Foo and _G["Foo"] writes from the addon's own code.
pub fn collect_global_writes(text: &str, env: &mut GlobalEnv) {
    if text.contains("_G") {
        visit_nonlocal_literal_writes(text, |path, _| {
            if let Some(name) = path.strip_prefix("_G.").filter(|s| is_lua_name(s)) {
                env.globals.insert(name.into());
            }
        });
    }
}

impl GlobalEnv {
    pub(super) fn append_definitions(
        &self,
        api: &[ApiRecord],
        referenced: &BTreeSet<String>,
        defs: &mut String,
    ) {
        let existing_declarations: BTreeSet<_> = api
            .iter()
            .map(|r| r.namespace.as_deref().unwrap_or(&r.name))
            .chain(
                builtins::BUILTIN_TYPED_GLOBALS
                    .iter()
                    .map(|(name, _)| *name),
            )
            .chain(builtins::BUILTIN_GLOBALS.iter().copied())
            .collect();
        let referenced_without_declaration = referenced
            .iter()
            .filter(|name| is_lua_name(name) && !existing_declarations.contains(name.as_str()));
        for name in referenced_without_declaration {
            if self.saved_variables.contains(name) {
                let _ = writeln!(defs, "---@type any\n{name} = {name}");
            } else if let Some(fields) = self.members.get(name) {
                let _ = writeln!(defs, "\n---@class {name}");
                for field in fields.iter().filter(|f| is_lua_name(f)) {
                    let _ = writeln!(defs, "---@field {field} any");
                }
                let _ = writeln!(defs, "{name} = {{}}");
            } else if self.globals.contains(name) {
                let _ = writeln!(defs, "---@type any\n{name} = {name}");
            }
        }
    }
}
