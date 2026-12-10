// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_click_bindings.rs, GPL-3.0-only).
use crate::{
    bridge::stack_val,
    c_api::set_table_array,
    lua_api::methods::{
        borrow_state, borrow_state_mut, create_string, create_table, create_table_with_fields,
        table_get_static, val_to_string,
    },
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    reset_profile(s)?;
    super::register_namespace(
        s,
        "C_ClickBindings",
        &[
            ("GetBindingType", query_binding_type),
            ("GetEffectiveInteractionButton", resolve_button),
            ("GetProfileInfo", copy_profile),
            ("SetProfileByInfo", replace_profile),
            ("ResetCurrentProfile", reset_profile),
            ("GetTutorialShown", get_tutorial_shown),
            ("SetTutorialShown", set_tutorial_shown),
        ],
    )
}
// Retail/Forever ClickBindingsConstantsDocumentation.lua:6–31.
const TYPE_NONE: f64 = 0.0;
const TYPE_INTERACTION: f64 = 3.0;
const INTERACTION_TARGET: f64 = 1.0;
const INTERACTION_MENU: f64 = 2.0;
const TARGET_BUTTON: &str = "LeftButton";
const MENU_BUTTON: &str = "RightButton";

#[derive(Clone, Debug)]
pub struct ClickBindingInfo {
    pub binding_type: f64,
    pub action_id: f64,
    pub button: String,
    pub modifiers: f64,
}

fn reset_profile(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED simulator defaults; the native initial profile is unknown.
    borrow_state_mut(state)?.gameplay.click_binding_profile = [
        (TARGET_BUTTON, INTERACTION_TARGET),
        (MENU_BUTTON, INTERACTION_MENU),
    ]
    .into_iter()
    .map(|(button, action_id)| ClickBindingInfo {
        binding_type: TYPE_INTERACTION,
        action_id,
        button: button.into(),
        modifiers: 0.0,
    })
    .collect();
    Ok(0)
}

fn lookup_binding(state: &LuaState) -> LuaResult<Option<(f64, f64)>> {
    let button = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let modifiers = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?;
    let (Val::Str(button), Val::Num(modifiers)) = (button, modifiers) else {
        return Ok(None);
    };
    lookup_by_key(state, button, modifiers)
}

fn lookup_by_key(
    state: &LuaState,
    button: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::string::LuaString>,
    modifiers: f64,
) -> LuaResult<Option<(f64, f64)>> {
    let Some(button) = state.gc.string_arena.get(button).map(|text| text.data()) else {
        return Ok(None);
    };
    let sim = borrow_state(state)?;
    Ok(sim
        .gameplay
        .click_binding_profile
        .iter()
        .find(|info| info.button.as_bytes() == button && info.modifiers == modifiers)
        .map(|info| (info.binding_type, info.action_id)))
}

fn query_binding_type(state: &mut LuaState) -> LuaResult<u32> {
    let binding_type = lookup_binding(state)?.map_or(TYPE_NONE, |(kind, _)| kind);
    state.push(Val::Num(binding_type));
    Ok(1)
}

fn resolve_button(state: &mut LuaState) -> LuaResult<u32> {
    let button = match lookup_binding(state)? {
        Some((TYPE_INTERACTION, INTERACTION_TARGET)) => create_string(state, TARGET_BUTTON),
        Some((TYPE_INTERACTION, INTERACTION_MENU)) => create_string(state, MENU_BUTTON),
        _ => stack_val(state, 1),
    };
    state.push(button);
    Ok(1)
}

fn copy_profile(state: &mut LuaState) -> LuaResult<u32> {
    let profile = borrow_state(state)?.gameplay.click_binding_profile.clone();
    let list = create_table(state);
    state.push(list);
    for (index, info) in profile.iter().enumerate() {
        let button = create_string(state, &info.button);
        let row = create_table_with_fields(
            state,
            &[
                ("type", Val::Num(info.binding_type)),
                ("actionID", Val::Num(info.action_id)),
                ("button", button),
                ("modifiers", Val::Num(info.modifiers)),
            ],
        );
        set_table_array(state, list, (index + 1) as i64, row);
    }
    Ok(1)
}

fn replace_profile(state: &mut LuaState) -> LuaResult<u32> {
    let entry = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Table(list) = entry else {
        return Err(runtime_error("ClickBindingInfo vector must be a table"));
    };
    let mut profile = Vec::new();
    for index in 1.. {
        let row = state
            .gc
            .tables
            .get(list)
            .map_or(Val::Nil, |t| t.get_int(index));
        if row == Val::Nil {
            break;
        }
        profile.push(read_binding(state, row)?);
    }
    borrow_state_mut(state)?.gameplay.click_binding_profile = profile;
    Ok(0)
}

fn read_binding(state: &mut LuaState, row: Val) -> LuaResult<ClickBindingInfo> {
    let (Val::Num(binding_type), Val::Num(action_id), Val::Str(button), Val::Num(modifiers)) = (
        table_get_static(state, row, "type"),
        table_get_static(state, row, "actionID"),
        table_get_static(state, row, "button"),
        table_get_static(state, row, "modifiers"),
    ) else {
        return Err(runtime_error("invalid ClickBindingInfo"));
    };
    let button = val_to_string(state, Val::Str(button))
        .ok_or_else(|| runtime_error("invalid ClickBindingInfo button"))?;
    Ok(ClickBindingInfo {
        binding_type,
        action_id,
        button,
        modifiers,
    })
}

fn get_tutorial_shown(state: &mut LuaState) -> LuaResult<u32> {
    let shown = borrow_state(state)?.gameplay.click_binding_tutorial_shown;
    state.push(Val::Bool(shown));
    Ok(1)
}

fn set_tutorial_shown(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED: the original tutorial's OnHide marks it as seen.
    borrow_state_mut(state)?
        .gameplay
        .click_binding_tutorial_shown = true;
    Ok(0)
}
