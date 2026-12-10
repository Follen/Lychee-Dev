// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/keybindings, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, vm::state::LuaState};

pub struct OverrideBinding {
    pub owner: u64,
    pub priority: bool,
    pub key: String,
    pub action: String,
}

pub(crate) fn normalize_chord(raw: &str) -> String {
    format_chord(raw, false, false, false)
}

pub(crate) fn format_chord(key: &str, mut shift: bool, mut ctrl: bool, mut alt: bool) -> String {
    let upper = key.to_ascii_uppercase();
    let mut key = upper.as_str();
    while let Some((modifier, rest)) = key.split_once('-') {
        match modifier {
            "ALT" => alt = true,
            "CTRL" => ctrl = true,
            "SHIFT" => shift = true,
            _ => break,
        }
        key = rest;
    }
    if key.is_empty() {
        return String::new();
    }
    let mut chord = String::new();
    if alt {
        chord.push_str("ALT-");
    }
    if ctrl {
        chord.push_str("CTRL-");
    }
    if shift {
        chord.push_str("SHIFT-");
    }
    chord.push_str(if key == "RETURN" { "ENTER" } else { key });
    chord
}

pub(crate) fn resolve_binding(host: &SimState, chord: &str) -> Option<String> {
    host.gameplay
        .override_bindings
        .iter()
        .filter(|b| b.key == chord)
        // max_by_key returns the last entry at the winning priority.
        .max_by_key(|b| b.priority)
        .map(|b| &b.action)
        .or_else(|| host.gameplay.bindings.get(chord))
        .cloned()
}

fn binding_action(s: &LuaState, index: i32, click: bool) -> LuaResult<String> {
    let action = Option::<String>::from_stack(s, index)?.unwrap_or_default();
    if !click || action.is_empty() {
        return Ok(action);
    }
    let button = Option::<String>::from_stack(s, index + 1)?;
    let button = button
        .as_deref()
        .filter(|n| !n.is_empty())
        .unwrap_or("LeftButton");
    Ok(format!("CLICK {action}:{button}"))
}

fn set_binding(s: &mut LuaState, click: bool) -> LuaResult<u32> {
    let key = normalize_chord(&Option::<String>::from_stack(s, 1)?.unwrap_or_default());
    let action = binding_action(s, 2, click)?;
    let mut host = sim_mut(s)?;
    let allowed = !key.is_empty() && !host.world.in_combat;
    if allowed {
        if action.is_empty() {
            host.gameplay.bindings.remove(&key);
        } else {
            host.gameplay.bindings.insert(key, action);
        }
    }
    drop(host);
    allowed.into_stack(s)
}

fn set_override(s: &mut LuaState, click: bool) -> LuaResult<u32> {
    let owner = crate::lua_api::methods::frame_id_from_stack(s, 1)?;
    let priority = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
    let key = normalize_chord(&String::from_stack(s, 3)?);
    let action = binding_action(s, 4, click)?;
    let mut host = sim_mut(s)?;
    if host.world.in_combat || key.is_empty() {
        return Ok(0);
    }
    let overrides = &mut host.gameplay.override_bindings;
    overrides.retain(|b| b.owner != owner || b.key != key);
    if !action.is_empty() {
        overrides.push(OverrideBinding {
            owner,
            priority,
            key,
            action,
        });
    }
    Ok(0)
}

const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("ENTER", "OPENCHAT"),
    ("ESCAPE", "TOGGLEGAMEMENU"),
    ("BACKSPACE", "TOGGLEBACKPACK"),
    ("F8", "TOGGLEBAG1"),
    ("F9", "TOGGLEBAG2"),
    ("F10", "TOGGLEBAG3"),
    ("F11", "TOGGLEBAG4"),
    ("B", "OPENALLBAGS"),
    ("C", "TOGGLECHARACTER0"),
    ("U", "TOGGLECHARACTER2"),
    ("S", "TOGGLESPELLBOOK"),
    ("N", "TOGGLETALENTS"),
    ("A", "TOGGLEACHIEVEMENT"),
    ("L", "TOGGLEGROUPFINDER"),
    ("O", "TOGGLESOCIAL"),
    ("J", "TOGGLEGUILDTAB"),
    ("M", "TOGGLEWORLDMAP"),
    ("F1", "TARGETSELF"),
    ("F2", "TARGETPARTYMEMBER1"),
    ("F3", "TARGETPARTYMEMBER2"),
    ("F4", "TARGETPARTYMEMBER3"),
    ("F5", "TARGETPARTYMEMBER4"),
    ("F6", "TARGETNEARESTENEMY"),
    ("TAB", "TARGETNEARESTENEMY"),
    ("1", "ACTIONBUTTON1"),
    ("2", "ACTIONBUTTON2"),
    ("3", "ACTIONBUTTON3"),
    ("4", "ACTIONBUTTON4"),
    ("5", "ACTIONBUTTON5"),
    ("6", "ACTIONBUTTON6"),
    ("7", "ACTIONBUTTON7"),
    ("8", "ACTIONBUTTON8"),
    ("9", "ACTIONBUTTON9"),
    ("0", "ACTIONBUTTON10"),
    ("-", "ACTIONBUTTON11"),
    ("=", "ACTIONBUTTON12"),
    ("CTRL-P", "TOGGLESIMCOMMANDS"),
    ("CTRL-Q", "QUIT"),
];
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    sim_mut(lua.state_mut())?
        .gameplay
        .bindings
        .extend(DEFAULT_KEYS.iter().map(|&(k, a)| (k.into(), a.into())));
    lua.register_function("GetNumBindings", |s| {
        let h = sim(s)?;
        let count = h
            .gameplay
            .bindings
            .values()
            .collect::<std::collections::BTreeSet<_>>()
            .len() as u32;
        drop(h);
        count.into_stack(s)
    })?;
    lua.register_function("GetBinding", |s| {
        let index = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let actions = h
            .gameplay
            .bindings
            .values()
            .collect::<std::collections::BTreeSet<_>>();
        let Some(action) = index
            .checked_sub(1)
            .and_then(|i| actions.into_iter().nth(i as usize))
        else {
            return Ok(0);
        };
        let keys = h
            .gameplay
            .bindings
            .iter()
            .filter(|(_, a)| *a == action)
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        let action = action.clone();
        drop(h);
        (action, "BINDING_HEADER_MISC").into_stack(s)?;
        let count = keys.len();
        for key in keys {
            key.into_stack(s)?;
        }
        Ok(2 + count as u32)
    })?;
    lua.register_function("SetOverrideBinding", |s| set_override(s, false))?;
    lua.register_function("SetOverrideBindingClick", |s| set_override(s, true))?;
    lua.register_function("ClearOverrideBindings", |s| {
        let owner = crate::lua_api::methods::frame_id_from_stack(s, 1)?;
        let mut host = sim_mut(s)?;
        if !host.world.in_combat {
            host.gameplay.override_bindings.retain(|b| b.owner != owner);
        }
        Ok(0)
    })?;
    lua.register_function("GetBindingKey", keys)?;
    lua.register_function("GetBindingAction", |s| {
        let key = normalize_chord(&Option::<String>::from_stack(s, 1)?.unwrap_or_default());
        let include = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
        let host = sim(s)?;
        let action = if include {
            resolve_binding(&host, &key)
        } else {
            host.gameplay.bindings.get(&key).cloned()
        };
        drop(host);
        action.unwrap_or_default().into_stack(s)
    })?;
    lua.register_function("GetBindingText", |s| {
        Option::<String>::from_stack(s, 1)?
            .unwrap_or_default()
            .into_stack(s)
    })?;
    lua.register_function("IsBindingForGamePad", |s| {
        let k = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        k.split('-')
            .next_back()
            .is_some_and(|key| key.starts_with("PAD"))
            .into_stack(s)
    })?;
    lua.register_function("SetBinding", |s| set_binding(s, false))?;
    lua.register_function("SetBindingClick", |s| set_binding(s, true))
}
fn keys(s: &mut LuaState) -> LuaResult<u32> {
    let action = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
    let bind = sim(s)?;
    let mut keys = bind
        .gameplay
        .bindings
        .iter()
        .filter_map(|(k, a)| (a == &action).then_some(k));
    let pair = (keys.next().cloned(), keys.next().cloned());
    drop(bind);
    pair.into_stack(s)
}
