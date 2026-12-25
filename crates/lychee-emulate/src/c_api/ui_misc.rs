use crate::c_api::source_family;
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{
        globals::cursor::{Cursor, ItemOrigin},
        methods::{
            borrow_state, borrow_state_mut, create_table, frame_ref, table_set_num, val_to_string,
        },
        sim, sim_mut,
    },
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/permanent_shims/c_browser.rs, GPL-3.0-only).

c_ns_fns! { browser, "C_Browser";
    "CloseFullscreenBrowser" => sim_noop!(),
}

pub(super) fn client_scene(s: &mut LuaState) -> LuaResult<()> {
    if source_family(s)?.is_mainline_family() {
        c_ns!(s, "C_ClientScene", {
            "IsSceneTypeActive" => sim_get!(|host, requested: Option<u32>| {
                let scenes = &host.gameplay.active_client_scenes;
                requested.map_or_else(|| !scenes.is_empty(), |id| scenes.contains(&id))
            }),
        })?;
        c_ns!(s, "C_CharacterServicesPublic", {
            "ShouldSeeControlPopup" => sim_get!(gameplay.show_service_popup),
        })?;
    }
    Ok(())
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_cursor.rs, GPL-3.0-only).

c_ns_fns! { cursor, "C_Cursor";
    "GetCursorItem" => get_cursor_item,
}
fn get_cursor_item(state: &mut LuaState) -> LuaResult<u32> {
    let origin = match &borrow_state(state)?.gameplay.cursor {
        Some(Cursor::Item { origin, .. }) => Some(origin.clone()),
        _ => None,
    };
    let location = match origin {
        Some(ItemOrigin::Bag { bag, slot } | ItemOrigin::SplitBag { bag, slot }) => {
            lua_record!(state, {
                "bagID" => Val::Num(bag.into()),
                "slotIndex" => Val::Num(slot.into()),
            })
        }
        Some(ItemOrigin::Equipped { slot }) => {
            lua_record!(state, { "equipmentSlotIndex" => Val::Num(slot.into()) })
        }
        _ => {
            state.push(Val::Nil);
            return Ok(1);
        }
    };
    attach_item_location_mixin(state, location);
    lua_values!(state, location)
}

/// Copy `ItemLocationMixin`'s methods (`IsBagAndSlot`, `IsEquipmentSlot`,
/// `GetBagAndSlot`, `GetEquipmentSlot`, `IsEqualTo`, etc.) onto the location
/// table so the addon can call `loc:IsEquipmentSlot()` directly. Mirrors
/// what the Lua `Mixin(t, ItemLocationMixin)` helper does. Silently skips
/// when the mixin global hasn't been loaded yet — the data fields still
/// satisfy direct field reads.
fn attach_item_location_mixin(state: &mut LuaState, location: Val) {
    let Val::Table(target_ref) = location else {
        return;
    };
    let Val::Table(mixin_ref) = state.get_global_val("ItemLocationMixin") else {
        return;
    };
    let entries = match state.gc.tables.get(mixin_ref) {
        Some(table) => table.hash_entries(),
        None => return,
    };
    for (key, value) in entries {
        if let Some(target) = state.gc.tables.get_mut(target_ref) {
            let _ = target.raw_set(key, value, &state.gc.string_arena);
        }
    }
    state.gc.barrier_back(target_ref);
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_debug.rs, GPL-3.0-only).

fn append_debug_output(state: &mut LuaState) -> LuaResult<u32> {
    let nargs = (state.top as i32 - state.base as i32).max(0) as usize;
    let line = (1..=nargs)
        .map(|index| format_stack_value(state, stack_val(state, index as i32)))
        .collect::<Vec<_>>()
        .join("\t");
    sim_mut(state)?.gameplay.console_output.push(line);
    Ok(0)
}

fn format_stack_value(state: &LuaState, value: Val) -> String {
    match value {
        Val::Nil => "nil".to_string(),
        Val::Bool(true) => "true".to_string(),
        Val::Bool(false) => "false".to_string(),
        Val::Num(number) => format_stack_number(number),
        Val::Str(_) => val_to_string(state, value).unwrap_or_default(),
        _ => format!("{value:?}"),
    }
}

fn format_stack_number(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}
c_ns_fns! { debug, "C_Debug";
    "PrintToDebugWindow" => append_debug_output,
    "ViewInDebugWindow" => append_debug_output,
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_key_bindings.rs, GPL-3.0-only).

pub(super) fn key_bindings(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_KeyBindings", {
        "ActivateBindingContext" => activate,
        "DeactivateBindingContext" => deactivate,
        "IsBindingContextActive" => is_active,
        "GetBindingContextForAction" => sim_get!(|h, action: String| {
            h.gameplay.binding_contexts.get(&action).copied()
        }),
    })?;
    let channel = borrow_state(state)?.profile.channel;
    if matches!(
        channel,
        lychee_core::ChannelId::Ptr2 | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_KeyBindings", {
            "SetOverrideBindingSignal" => set_override_binding_signal,
        })?;
    }
    Ok(())
}

fn set_override_binding_signal(state: &mut LuaState) -> LuaResult<u32> {
    if borrow_state(state)?.world.in_combat {
        return Ok(0);
    }
    let owner = crate::lua_api::methods::frame_id_from_stack(state, 1).unwrap_or(0);
    let priority = matches!(stack_val(state, 2), Val::Bool(true));
    let key = String::from_stack(state, 3)?;
    let arg = Option::<String>::from_stack(state, 5)?.unwrap_or_default();
    let action = if arg.is_empty() {
        "SIGNAL".to_owned()
    } else {
        format!("SIGNAL:{arg}")
    };
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay
        .override_bindings
        .retain(|b| !(b.owner == owner && b.key == key));
    sim.gameplay
        .override_bindings
        .push(crate::lua_api::globals::bindings::OverrideBinding {
            owner,
            priority,
            key,
            action,
        });
    Ok(0)
}
fn read_context(state: &LuaState) -> LuaResult<i32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    match value {
        Val::Num(value) if (0.0..=9.0).contains(&value) && value.fract() == 0.0 => Ok(value as i32),
        _ => Err(lychee_lua_vm::runtime_error(
            "binding context must be an integer in 0..9",
        )),
    }
}

fn activate(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    // Cached Basic/Expert modes activate both a specific and a shared context.
    // INFERRED: repeated activation is idempotent; this is not a routing-priority model.
    borrow_state_mut(state)?
        .gameplay
        .active_binding_contexts
        .insert(context);
    Ok(0)
}

fn deactivate(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    borrow_state_mut(state)?
        .gameplay
        .active_binding_contexts
        .remove(&context);
    Ok(0)
}

fn is_active(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    lua_values!(
        state,
        borrow_state(state)?
            .gameplay
            .active_binding_contexts
            .contains(&context)
    )
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_log.rs, GPL-3.0-only).

c_ns_fns! { log, "C_Log";
    "LogMessage" => log_message,
    "LogErrorMessage" => log_message,
}

fn log_message(s: &mut LuaState) -> LuaResult<u32> {
    let message = String::from_stack(s, 1)?;
    sim_mut(s)?.prints.push(message);
    Ok(0)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/missing_surface/small_probes, GPL-3.0-only).

c_ns_fns! { system, "C_System";
    "GetFrameStack" => get_frame_stack,
}

fn get_frame_stack(state: &mut LuaState) -> LuaResult<u32> {
    let ids = sim(state)?.frame_stack();
    let array = create_table(state);
    if let Val::Table(t) = array {
        for (idx, id) in ids.into_iter().enumerate() {
            let frame = frame_ref(state, id)?;
            table_set_num(state, t, (idx + 1) as f64, frame);
        }
    }
    array.into_stack(state)
}
