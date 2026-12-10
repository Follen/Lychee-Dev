use crate::{
    bridge::stack_val,
    event::EventArg,
    lua_api::{
        methods::{borrow_state, create_string},
        sim,
    },
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/combat_log_history.rs, GPL-3.0-only).
c_ns_fns! { combat_log_internal, "C_CombatLogInternal";
    "GetCurrentEventInfo" => super::combat_log::current_info,
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_combat_text.rs, GPL-3.0-only).

c_ns_fns! { combat_text, "C_CombatText";
    "GetCurrentEventInfo" => get_current_event_info,
    "GetActiveUnit" => get_active_unit,
    "SetActiveUnit" => sim_set!(|h, unit: String| h.gameplay.combat_text_active_unit = Some(unit)),
}
fn get_active_unit(state: &mut LuaState) -> LuaResult<u32> {
    let unit = borrow_state(state)?
        .gameplay
        .combat_text_active_unit
        .clone();
    lua_values!(
        state,
        match unit {
            Some(unit) => create_string(state, &unit),
            None => Val::Nil,
        }
    )
}

fn get_current_event_info(state: &mut LuaState) -> LuaResult<u32> {
    let payload = borrow_state(state)?.gameplay.current_combat_text.clone();
    let count = payload.len() as u32;
    for value in payload {
        let value = match value {
            EventArg::Number(number) => Val::Num(number),
            EventArg::String(text) => create_string(state, &text),
            EventArg::Nil => Val::Nil,
            EventArg::Boolean(value) => Val::Bool(value),
        };
        state.push(value);
    }
    Ok(count)
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_limited_input.rs, GPL-3.0-only).

fn allowed(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let kind = match value {
        Val::Num(n) if (0.0..=3.0).contains(&n) && n.fract() == 0.0 => n as usize,
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "LimitedInputType must be MouseMove (0), MouseDown (1), MouseUp (2), or MouseWheel (3)",
            ));
        }
    };
    let allowed = sim(state)?.gameplay.limited_input_allowed[kind];
    lua_values!(state, Val::Bool(allowed))
}
c_ns_fns! { limited_input, "C_LimitedInput";
    "LimitedInputAllowed" => allowed,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_spectating_ui.rs, GPL-3.0-only).

c_ns_fns! { spectating_ui, "C_SpectatingUI";
    "IsSpectating" => sim_get!(|h| h.gameplay.spectating),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_spell_diminish.rs, GPL-3.0-only).

c_ns_fns! { spell_diminish, "C_SpellDiminish";
    "IsSystemSupported" => sim_get!(|h| h.profile.source_family != crate::SourceFamily::Forever),
}
