// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/keybindings, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{sim, sim_mut},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, vm::state::LuaState};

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
    lua.register_function("GetBindingKey", keys)?;
    lua.register_function("GetBindingAction", |s| {
        let key = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let action = sim(s)?
            .gameplay
            .bindings
            .get(&key)
            .cloned()
            .unwrap_or_default();
        action.into_stack(s)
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
    lua.register_function("SetBinding", |s| {
        let key = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let action = Option::<String>::from_stack(s, 2)?.unwrap_or_default();
        if key.is_empty() || sim(s)?.world.in_combat {
            return false.into_stack(s);
        }
        let mut world = sim_mut(s)?;
        if action.is_empty() {
            world.gameplay.bindings.remove(&key);
        } else {
            world.gameplay.bindings.insert(key, action);
        }
        drop(world);
        true.into_stack(s)
    })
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
