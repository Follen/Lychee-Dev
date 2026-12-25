// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/cursor_model.rs, lua_api/globals/inventory_verbs.rs, GPL-3.0-only).
use super::*;
#[derive(Debug, Clone, PartialEq)]
pub enum ItemOrigin {
    Bag { bag: i32, slot: u32 },
    SplitBag { bag: i32, slot: u32 },
    Equipped { slot: u32 },
    GuildBank,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Cursor {
    BattlePet(String),
    Spell {
        spell_id: u32,
        book_slot: u32,
    },
    EquipmentSet(i32),
    Item {
        item_id: u32,
        stack_count: u32,
        origin: ItemOrigin,
    },
    Money(u64),
    Macro(u32),
}
impl Cursor {
    fn mode(&self) -> u8 {
        match self {
            Self::Item { .. } => 1,
            Self::Money(_) => 2,
            Self::Spell { .. } => 3,
            Self::Macro(_) => 7,
            Self::EquipmentSet(_) => 12,
            Self::BattlePet(_) => 16,
        }
    }
}
fn mode(cursor: Option<&Cursor>) -> u8 {
    cursor.map_or(0, Cursor::mode)
}
pub(crate) fn place(s: &mut LuaState, next: Option<Cursor>) -> LuaResult<()> {
    let (previous, current, modern) = {
        let mut host = borrow_state_mut(s)?;
        let next_mode = mode(next.as_ref());
        let previous = std::mem::replace(&mut host.gameplay.cursor, next);
        (
            mode(previous.as_ref()),
            next_mode,
            host.profile.source_family == crate::SourceFamily::Mainline,
        )
    };
    if previous == 0 && current == 0 {
        return Ok(());
    }
    let args = [
        Val::Bool(current == 0),
        Val::Num(current.into()),
        Val::Num(previous.into()),
        Val::Num(0.),
    ];
    crate::lua_api::frame::event(s, "CURSOR_CHANGED", if modern { &args } else { &[] })?;
    if modern && current == 0 && previous == 16 {
        crate::lua_api::frame::event(s, "BATTLE_PET_CURSOR_CLEAR", &[])?;
    }
    Ok(())
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let host = borrow_state(s)?;
    let cur = host.gameplay.cursor.clone();
    let set = if let Some(Cursor::EquipmentSet(id)) = cur {
        host.gameplay
            .equipment_manager
            .sets
            .iter()
            .find(|v| v.id == id)
            .map(|v| v.name.clone())
    } else {
        None
    };
    drop(host);
    match cur {
        None => Ok(0),
        Some(Cursor::EquipmentSet(_)) => match set {
            Some(name) => ("equipmentset", name).into_stack(s),
            None => Ok(0),
        },
        Some(Cursor::BattlePet(id)) => ("battlepet", id).into_stack(s),
        Some(Cursor::Spell {
            spell_id,
            book_slot,
        }) => {
            ("spell", book_slot, "spell", spell_id).into_stack(s)?;
            s.push(Val::Nil);
            Ok(5)
        }
        Some(Cursor::Item { item_id, .. }) => {
            let lookup = borrow_state(s)?
                .data_provider
                .item_tooltip(crate::ports::ItemTooltipQuery::Item(item_id));
            let link = match lookup {
                crate::DataLookup::Found { value, .. } => value.link,
                _ => None,
            };
            ("item", item_id, link).into_stack(s)
        }
        Some(Cursor::Money(copper)) => ("money", copper as f64).into_stack(s),
        Some(Cursor::Macro(id)) => ("macro", id).into_stack(s),
    }
}
fn is_mode(s: &mut LuaState, wanted: u8) -> LuaResult<u32> {
    let matched = mode(borrow_state(s)?.gameplay.cursor.as_ref()) == wanted;
    matched.into_stack(s)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("SetCursor", |s| {
        let cursor = match stack_val(s, 1) {
            Val::Num(id) => Some(id.to_string()),
            value => val_to_string(s, value).filter(|name| !name.is_empty()),
        };
        sim_mut(s)?.custom_cursor = cursor;
        true.into_stack(s)
    })?;
    globals_table! { lua;
        GetCursorPosition => sim_global_get!(|host| host.cursor_position()),
        GetCursorInfo => info,
    }?;
    lua.register_function("ClearCursor", |s| {
        let restore = {
            let host = borrow_state(s)?;
            match host.gameplay.cursor {
                Some(Cursor::Item {
                    item_id,
                    stack_count,
                    origin: ItemOrigin::SplitBag { bag, slot },
                }) => Some((bag, slot, item_id, stack_count)),
                _ => None,
            }
        };
        if let Some((bag, slot, item_id, stack_count)) = restore
            && let Some(idx) = slot.checked_sub(1)
        {
            let mut host = borrow_state_mut(s)?;
            if let Some(entry) = host
                .bags
                .get_mut(&bag)
                .and_then(|slots| slots.get_mut(idx as usize))
            {
                match entry {
                    Some((id, count)) if *id == item_id => {
                        *count = count.saturating_add(stack_count);
                    }
                    None => {
                        *entry = Some((item_id, stack_count));
                    }
                    _ => {}
                }
            }
        }
        place(s, None)?;
        Ok(0)
    })?;
    globals_table! { lua;
        CursorHasItem => |s| is_mode(s, 1),
        CursorHasMoney => |s| is_mode(s, 2),
        CursorHasSpell => |s| is_mode(s, 3),
        CursorHasMacro => |s| is_mode(s, 7),
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (real/modifier_keys, GPL-3.0-only).
pub(super) fn install_modifier_keys(lua: &mut Lua) -> LuaResult<()> {
    for name in [
        "IsShiftKeyDown",
        "IsLeftShiftKeyDown",
        "IsRightShiftKeyDown",
    ] {
        lua.register_function(name, sim_global_get!(|host| host.gameplay.keyboard.shift))?;
    }
    for name in ["IsAltKeyDown", "IsLeftAltKeyDown", "IsRightAltKeyDown"] {
        lua.register_function(name, sim_global_get!(|host| host.gameplay.keyboard.alt))?;
    }
    for name in [
        "IsControlKeyDown",
        "IsLeftControlKeyDown",
        "IsRightControlKeyDown",
    ] {
        lua.register_function(name, sim_global_get!(|host| host.gameplay.keyboard.control))?;
    }
    lua.register_function("IsModifierKeyDown", |s| {
        let sim = sim(s)?;
        let keys = &sim.gameplay.keyboard;
        let down = keys.shift || keys.control || keys.alt;
        drop(sim);
        down.into_stack(s)
    })?;
    lua.register_function("IsKeyDown", |s| {
        let key = String::from_stack(s, 1)?.to_ascii_uppercase();
        if key.is_empty() {
            return Ok(0);
        }
        let down = sim(s)?.gameplay.keyboard.pressed.contains(&key);
        down.into_stack(s)
    })?;
    lua.register_function("IsMouseButtonDown", |s| {
        let arg = stack_val(s, 1);
        let button = match arg {
            Val::Nil => None,
            Val::Num(n) => match n as i64 {
                1 => Some(crate::MouseButton::Left),
                2 => Some(crate::MouseButton::Right),
                3 => Some(crate::MouseButton::Middle),
                4 => Some(crate::MouseButton::Button4),
                5 => Some(crate::MouseButton::Button5),
                _ => return false.into_stack(s),
            },
            Val::Str(_) => {
                let name = String::from_stack(s, 1)?;
                if name.eq_ignore_ascii_case("LeftButton") || name == "1" {
                    Some(crate::MouseButton::Left)
                } else if name.eq_ignore_ascii_case("RightButton") || name == "2" {
                    Some(crate::MouseButton::Right)
                } else if name.eq_ignore_ascii_case("MiddleButton") || name == "3" {
                    Some(crate::MouseButton::Middle)
                } else if name.eq_ignore_ascii_case("Button4") || name == "4" {
                    Some(crate::MouseButton::Button4)
                } else if name.eq_ignore_ascii_case("Button5") || name == "5" {
                    Some(crate::MouseButton::Button5)
                } else {
                    return false.into_stack(s);
                }
            }
            _ => return false.into_stack(s),
        };
        let down = sim(s)?.is_mouse_button_down(button);
        down.into_stack(s)
    })?;
    lua.register_function("GetMouseFoci", |s| {
        let ids = sim(s)?.mouse_foci();
        let array = create_table(s);
        if let Val::Table(t) = array {
            for (idx, id) in ids.into_iter().enumerate() {
                let frame = crate::lua_api::frame::reference(s, id);
                table_set_num(s, t, (idx + 1) as f64, frame);
            }
        }
        array.into_stack(s)
    })?;
    lua.register_function("GetMouseFocus", |s| {
        let top = sim(s)?.mouse_foci().into_iter().next();
        match top {
            Some(id) => crate::lua_api::frame::reference(s, id).into_stack(s),
            None => Val::Nil.into_stack(s),
        }
    })?;
    lua.register_function("GetCurrentKeyBoardFocus", |s| {
        let focused = crate::input_dispatch::focused(&*sim(s)?);
        match focused {
            Some(id) => crate::lua_api::frame::reference(s, id).into_stack(s),
            None => Val::Nil.into_stack(s),
        }
    })
}
