// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/macro_getters.rs, c_api/c_macro.rs, GPL-3.0-only).
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{
    LuaApiMut, LuaResult, RustFn, Val, runtime_error,
    table_security::{TableAccess, check_table_access, unwrap_secret},
    vm::state::LuaState,
};
mod execution;
mod mutations;
const MACRO_INFO_SLOTS: usize = 240;
const ACCOUNT_SLOTS: usize = 120;
const CHARACTER_SLOTS: usize = 30;
const QUESTION_MARK_ICON: u32 = 134400;
fn parse_numeric_string(bytes: &[u8]) -> Option<f64> {
    std::str::from_utf8(bytes).ok()?.trim().parse().ok()
}
fn resolved_macro_icon_in(catalog: &MacroIconInputs, icon: &str) -> Option<u32> {
    icon.parse()
        .ok()
        .or_else(|| {
            catalog
                .path_ids
                .get(&icon.replace('\\', "/").to_ascii_lowercase())
                .copied()
        })
        .or_else(|| {
            catalog
                .path_ids
                .get(&format!("interface/icons/{}", icon.to_ascii_lowercase()))
                .copied()
        })
        .filter(|v| *v != 0)
}
fn resolved_macro_icon(state: &LuaState, icon: &str) -> LuaResult<Option<u32>> {
    Ok(resolved_macro_icon_in(
        &borrow_state(state)?.gameplay.macro_icons,
        icon,
    ))
}
#[derive(Debug, Default, Clone)]
pub struct MacroInfo {
    pub name: String,
    pub icon: String,
    pub body: String,
}
#[derive(Debug, Default)]
pub struct MacroIconInputs {
    pub path_ids: std::collections::BTreeMap<String, u32>,
    pub loose_spells: Vec<Option<String>>,
    pub loose_items: Vec<Option<String>>,
    pub spells: Vec<i32>,
    pub items: Vec<i32>,
}
enum IconEntries {
    Loose(Vec<Option<String>>),
    Catalog(Vec<i32>),
}
pub(crate) fn is_occupied(row: &MacroInfo) -> bool {
    // Existing writers create/clear holes with default rows. The adapter
    // cannot distinguish those from an explicitly supplied all-empty record.
    !(row.name.is_empty() && row.icon.is_empty() && row.body.is_empty())
}

pub(super) fn index(number: f64) -> Option<usize> {
    // Adopt an i64 input domain, then a u32 one-based wrap as simulator policy.
    const I64_LIMIT: f64 = (1_u64 << 63) as f64;
    if !(-I64_LIMIT..I64_LIMIT).contains(&number) {
        return None;
    }
    Some((number.trunc() as i64 as u32).wrapping_sub(1) as usize)
}

pub(super) fn by_name<'a>(rows: &'a [MacroInfo], name: &[u8]) -> Option<&'a MacroInfo> {
    rows.iter()
        .find(|row| is_occupied(row) && row.name.as_bytes() == name)
}
pub(crate) fn macro_counts(rows: &[MacroInfo]) -> (usize, usize) {
    let account_end = rows.len().min(ACCOUNT_SLOTS);
    let character_end = rows.len().min(ACCOUNT_SLOTS + CHARACTER_SLOTS);
    let count = |range: &[MacroInfo]| range.iter().filter(|row| is_occupied(row)).count();
    (
        count(&rows[..account_end]),
        count(&rows[account_end..character_end]),
    )
}

pub(crate) fn macro_at_one_based_id(rows: &[MacroInfo], id: u32) -> Option<&MacroInfo> {
    let rows = &rows[..rows.len().min(MACRO_INFO_SLOTS)];
    id.checked_sub(1)
        .and_then(|slot| rows.get(slot as usize))
        .filter(|row| is_occupied(row))
}

fn get_num_macros(state: &mut LuaState) -> LuaResult<u32> {
    let (account, character) = macro_counts(&borrow_state(state)?.gameplay.macros);
    state.push(Val::Num(account as f64));
    state.push(Val::Num(character as f64));
    Ok(2)
}

fn get_macro_info(state: &mut LuaState) -> LuaResult<u32> {
    let Ok(input) = unwrap_secret(state, stack_val(state, 1)) else {
        return Ok(0);
    };
    let row = {
        let sim = borrow_state(state)?;
        let rows = &sim.gameplay.macros[..sim.gameplay.macros.len().min(MACRO_INFO_SLOTS)];
        select_macro_record(state, rows, input).cloned()
    };
    let Some(row) = row else {
        return Ok(0);
    };

    let name = create_string(state, &row.name);
    state.push(name);
    state.push(
        resolved_macro_icon(state, &row.icon)?.map_or(Val::Nil, |icon| Val::Num(f64::from(icon))),
    );
    let body = create_string(state, &row.body);
    state.push(body);
    Ok(3)
}

pub(crate) fn get_macro_body(state: &mut LuaState) -> LuaResult<u32> {
    let Ok(input) = unwrap_secret(state, stack_val(state, 1)) else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let body = {
        let sim = borrow_state(state)?;
        let rows = &sim.gameplay.macros[..sim.gameplay.macros.len().min(MACRO_INFO_SLOTS)];
        select_macro_record(state, rows, input).map(|row| row.body.clone())
    };
    let value = body.map_or(Val::Nil, |body| create_string(state, &body));
    state.push(value);
    Ok(1)
}

fn select_macro_record<'a>(
    state: &LuaState,
    rows: &'a [MacroInfo],
    input: Val,
) -> Option<&'a MacroInfo> {
    match input {
        Val::Num(number) => by_index(rows, number),
        Val::Str(handle) => select_string(rows, state.gc.string_arena.get(handle)?.data()),
        _ => None,
    }
}

fn select_string<'a>(rows: &'a [MacroInfo], bytes: &[u8]) -> Option<&'a MacroInfo> {
    match parse_numeric_string(bytes) {
        Some(number) => by_index(rows, number),
        None => by_name(rows, bytes),
    }
}

fn by_index(rows: &[MacroInfo], number: f64) -> Option<&MacroInfo> {
    rows.get(index(number)?).filter(|row| is_occupied(row))
}

fn get_loose_spell_icons(state: &mut LuaState) -> LuaResult<u32> {
    append_icons(state, "GetLooseMacroIcons", |sim| {
        IconEntries::Loose(sim.gameplay.macro_icons.loose_spells.clone())
    })
}

fn get_loose_item_icons(state: &mut LuaState) -> LuaResult<u32> {
    append_icons(state, "GetLooseMacroItemIcons", |sim| {
        IconEntries::Loose(sim.gameplay.macro_icons.loose_items.clone())
    })
}

fn get_spell_icons(state: &mut LuaState) -> LuaResult<u32> {
    append_icons(state, "GetMacroIcons", |sim| {
        IconEntries::Catalog(sim.gameplay.macro_icons.spells.clone())
    })
}

fn get_item_icons(state: &mut LuaState) -> LuaResult<u32> {
    append_icons(state, "GetMacroItemIcons", |sim| {
        IconEntries::Catalog(sim.gameplay.macro_icons.items.clone())
    })
}

fn append_icons(
    state: &mut LuaState,
    name: &str,
    supply: impl FnOnce(&crate::SimState) -> IconEntries,
) -> LuaResult<u32> {
    let table = match unwrap_secret(state, stack_val(state, 1))? {
        Val::Nil => create_table(state),
        value @ Val::Table(_) => value,
        _ => {
            return Err(lychee_lua_vm::runtime_error(format!(
                "Usage: {name}([table])"
            )));
        }
    };
    let Val::Table(table_ref) = table else {
        unreachable!("table creation must return a table");
    };
    check_table_access(state, table_ref, None, TableAccess::GetLength)?;
    state.push(table);
    let output = lychee_lua_vm::Table::from_gc_ref(table_ref);
    let offset = output.raw_len(state) + 1;
    let entries = {
        let sim = borrow_state(state)?;
        supply(&sim)
    };
    match entries {
        IconEntries::Loose(entries) => {
            for (index, text) in (offset..).zip(entries) {
                let value = text
                    .as_deref()
                    .map_or(Val::Nil, |s| create_string(state, s));
                output.raw_set(state, Val::Num(index as f64), value)?;
            }
        }
        IconEntries::Catalog(entries) => {
            for (index, value) in (offset..).zip(entries) {
                output.raw_set(state, Val::Num(index as f64), Val::Num(f64::from(value)))?;
            }
        }
    }
    Ok(1)
}
fn macro_id(state: &mut LuaState) -> LuaResult<Option<u32>> {
    let value = unwrap_secret(state, crate::bridge::stack_val(state, 1))
        .map_err(|_| runtime_error("C_Macro getter requires an unsigned macro ID"))?;
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(handle) => parse_numeric_string(
            state
                .gc
                .string_arena
                .get(handle)
                .map_or(&[], |text| text.data()),
        ),
        _ => None,
    };
    Ok(number.and_then(|number| {
        (number.is_finite() && number >= 1.0 && number <= f64::from(u32::MAX))
            .then_some(number as u32)
    }))
}

fn get_macro_name(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = macro_id(state)? else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let name = {
        let sim = borrow_state(state)?;
        macro_at_one_based_id(&sim.gameplay.macros, id).map(|row| row.name.clone())
    };
    let value = name.map_or(Val::Nil, |name| create_string(state, &name));
    state.push(value);
    Ok(1)
}

fn get_selected_macro_icon(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = macro_id(state)? else {
        state.push(Val::Num(f64::from(QUESTION_MARK_ICON)));
        return Ok(1);
    };
    let icon = {
        let sim = borrow_state(state)?;
        macro_at_one_based_id(&sim.gameplay.macros, id)
            .and_then(|row| resolved_macro_icon_in(&sim.gameplay.macro_icons, &row.icon))
            .unwrap_or(QUESTION_MARK_ICON)
    };
    state.push(Val::Num(f64::from(icon)));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    for (name, f) in [
        ("GetNumMacros", get_num_macros as RustFn),
        ("GetMacroInfo", get_macro_info),
        ("GetMacroBody", get_macro_body),
        ("GetLooseMacroIcons", get_loose_spell_icons),
        ("GetLooseMacroItemIcons", get_loose_item_icons),
        ("GetMacroIcons", get_spell_icons),
        ("GetMacroItemIcons", get_item_icons),
    ] {
        state.register_function(name, f)?;
    }
    execution::install(state)?;
    mutations::install(state)?;
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        super::register_namespace(
            state,
            "C_Macro",
            &[
                ("GetNumMacros", get_num_macros),
                ("GetMacroName", get_macro_name),
                ("GetSelectedMacroIcon", get_selected_macro_icon),
            ],
        )?;
    }
    Ok(())
}
