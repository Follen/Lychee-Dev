// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_nameplate_manager.rs, GPL-3.0-only).
use crate::{
    bridge::stack_val,
    lua_api::methods::{borrow_state, borrow_state_mut},
};
use lychee_lua_vm::table_security::unwrap_secret;
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_NamePlateManager",
        &[
            ("GetNamePlateHitTestInsets", get_name_plate_hit_test_insets),
            ("SetNamePlateHitTestInsets", set_name_plate_hit_test_insets),
        ],
    )
}
fn parse_get_name_plate_type(value: Val) -> LuaResult<usize> {
    match value {
        Val::Num(0.0) => Ok(0), // Enum.NamePlateType.Friendly
        Val::Num(1.0) => Ok(1), // Enum.NamePlateType.Enemy
        _ => Err(lychee_lua_vm::runtime_error(
            "NamePlateType must be Friendly (0) or Enemy (1)",
        )),
    }
}

fn get_name_plate_hit_test_insets(state: &mut LuaState) -> LuaResult<u32> {
    // VM authentication implements AllowedWhenUntainted without clearing taint.
    let value = unwrap_secret(state, stack_val(state, 1))?;
    let kind = parse_get_name_plate_type(value)?;
    let insets = borrow_state(state)?.gameplay.nameplate_hit_test_insets[kind];
    for value in insets {
        state.push(Val::Num(f64::from(value)));
    }
    Ok(4)
}

const UI_UNIT_SCALE: f32 = 1.0_f32 / 1024.0_f32;
const NAMEPLATE_INSET_SCALE: f32 = 0.8_f32;

fn parse_set_name_plate_type(state: &LuaState, value: Val) -> LuaResult<usize> {
    if matches!(value, Val::Nil) {
        return Err(lychee_lua_vm::runtime_error("NamePlateType is required"));
    }
    let Some(number) = coerce_number(state, value) else {
        return Ok(0);
    };
    if !number.is_finite() {
        return Err(lychee_lua_vm::runtime_error(
            "NamePlateType is outside the signed 32-bit range",
        ));
    }
    if number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
        return Err(lychee_lua_vm::runtime_error(
            "NamePlateType is outside the signed 32-bit range",
        ));
    }
    let signed_value = number as i32;
    let low_byte = signed_value as u8;
    match low_byte {
        0 => Ok(0), // Enum.NamePlateType.Friendly
        1 => Ok(1), // Enum.NamePlateType.Enemy
        _ => Err(lychee_lua_vm::runtime_error(
            "NamePlateType must be Friendly (0) or Enemy (1)",
        )),
    }
}

fn coerce_number(state: &LuaState, value: Val) -> Option<f64> {
    match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => {
            let text = crate::lua_api::methods::val_to_string(state, value)?;
            parse_lua_number(&text)
        }
        _ => None,
    }
}

fn parse_lua_number(text: &str) -> Option<f64> {
    let text = text.trim_matches(|character: char| character.is_ascii_whitespace());
    let (sign, unsigned) = if let Some(unsigned) = text.strip_prefix('-') {
        (-1.0, unsigned)
    } else if let Some(unsigned) = text.strip_prefix('+') {
        (1.0, unsigned)
    } else {
        (1.0, text)
    };
    if let Some(hex) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16)
            .ok()
            .map(|number| sign * number as f64);
    }
    text.parse().ok()
}

fn read_inset(state: &LuaState, index: i32) -> LuaResult<f32> {
    let value = coerce_number(state, stack_val(state, index)).ok_or_else(|| {
        lychee_lua_vm::runtime_error(format!(
            "SetNamePlateHitTestInsets argument {index} must be a number",
        ))
    })?;
    let value = value as f32;
    Ok(value * UI_UNIT_SCALE * NAMEPLATE_INSET_SCALE)
}

fn set_name_plate_hit_test_insets(state: &mut LuaState) -> LuaResult<u32> {
    // VERIFIED (Retail 12.1.5.70688): HasRestrictions blocks only when source
    // metadata and a restriction-state pointer exist, and its permission is false.
    // VERIFIED (Retail 12.1.5.70688): A secret argument passes when unmarked or
    // when that pointer is null. With a mark and pointer, mode 0 denies, mode 1
    // denies only for nonzero source metadata, and other modes allow.
    // VERIFIED (Retail 12.1.5.70688): The exact native denial reason is:
    // "Usage: C_NamePlateManager.SetNamePlateHitTestInsets(type, left, right, top, bottom). Secret values are not allowed for this argument."
    // UNKNOWN in simulator: neither conditional access rule is modeled. The
    // meaning of the native permission value is also UNKNOWN.
    let kind = parse_set_name_plate_type(state, stack_val(state, 1))?;
    let insets = [
        read_inset(state, 2)?,
        read_inset(state, 3)?,
        read_inset(state, 4)?,
        read_inset(state, 5)?,
    ];
    borrow_state_mut(state)?.gameplay.nameplate_hit_test_insets[kind] = insets;
    Ok(0)
}
