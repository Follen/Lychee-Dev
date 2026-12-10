// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/color_conversions.rs, GPL-3.0-only).
//! Unpacked HSL/HSV conversions. The hue unit is a normalized turn.
//! Preserve the simulator's existing normalized-input color arithmetic.

use crate::bridge::{FromStack, stack_val};
use crate::lua_api::methods::{create_string, table_get_static, val_to_string};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    if crate::lua_api::sim(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        // Retail and Forever ColorUtilDocumentation.lua:11,30,51,70.
        crate::c_api::register_namespace(
            state,
            "C_ColorUtil",
            &[
                ("ConvertHSLToHSV", hsl_to_hsv),
                ("ConvertHSVToRGB", hsv_to_rgb),
                ("ConvertHSVToHSL", hsv_to_hsl),
                ("ConvertRGBToHSV", rgb_to_hsv),
            ],
        )?;
    }
    // ColorUtilDocumentation.lua: Retail 91,107,124; Mists 87,102,118.
    crate::c_api::register_namespace(
        state,
        "C_ColorUtil",
        &[
            ("GenerateTextColorCode", generate_color_code),
            ("WrapTextInColor", wrap_text_color),
            ("WrapTextInColorCode", wrap_text_code),
        ],
    )
}

fn color_code(state: &mut LuaState, color: Val) -> LuaResult<String> {
    if !matches!(color, Val::Table(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "ColorUtil requires a color table",
        ));
    }
    let red = color_byte(state, color, "r");
    let green = color_byte(state, color, "g");
    let blue = color_byte(state, color, "b");
    // INFERRED: retain truncation and the documented opaque alpha.
    Ok(format!("ff{red:02x}{green:02x}{blue:02x}"))
}

fn color_byte(state: &mut LuaState, color: Val, field: &'static str) -> u8 {
    let channel = table_get_static(state, color, field)
        .as_number()
        .unwrap_or(1.0);
    (channel * 255.0).floor() as u8
}

fn generate_color_code(state: &mut LuaState) -> LuaResult<u32> {
    let code = color_code(state, stack_val(state, 1))?;
    let value = create_string(state, &code);
    state.push(value);
    Ok(1)
}

fn wrap_text_color(state: &mut LuaState) -> LuaResult<u32> {
    let code = color_code(state, stack_val(state, 2))?;
    wrap_text(state, &code)
}

fn wrap_text_code(state: &mut LuaState) -> LuaResult<u32> {
    let code = val_to_string(state, stack_val(state, 2)).unwrap_or_else(|| "ffffffff".into());
    let code = code.strip_prefix("|c").unwrap_or(&code);
    wrap_text(state, code)
}

fn wrap_text(state: &mut LuaState, code: &str) -> LuaResult<u32> {
    let text = match stack_val(state, 1) {
        Val::Num(number) => number.to_string(),
        value => val_to_string(state, value).unwrap_or_default(),
    };
    let value = create_string(state, &format!("|c{code}{text}|r"));
    state.push(value);
    Ok(1)
}

fn read_normalized_color(state: &mut LuaState) -> LuaResult<(f64, f64, f64)> {
    let hue = Option::<f64>::from_stack(state, 1)?
        .unwrap_or_default()
        .rem_euclid(1.0);
    let saturation = Option::<f64>::from_stack(state, 2)?
        .unwrap_or_default()
        .clamp(0.0, 1.0);
    let value = Option::<f64>::from_stack(state, 3)?
        .unwrap_or_default()
        .clamp(0.0, 1.0);
    Ok((hue, saturation, value))
}

fn push_color(state: &mut LuaState, (first, second, third): (f64, f64, f64)) -> LuaResult<u32> {
    state.push(Val::Num(first));
    state.push(Val::Num(second));
    state.push(Val::Num(third));
    Ok(3)
}

fn hsl_to_hsv(state: &mut LuaState) -> LuaResult<u32> {
    let (hue, saturation, lightness) = read_normalized_color(state)?;
    let value = lightness + saturation * lightness.min(1.0 - lightness);
    let saturation = if value == 0.0 {
        0.0
    } else {
        2.0 * (1.0 - lightness / value)
    };
    push_color(state, (hue, saturation, value))
}

fn hsv_to_rgb(state: &mut LuaState) -> LuaResult<u32> {
    let (hue, saturation, value) = read_normalized_color(state)?;
    let sector = (hue * 6.0).floor();
    let fraction = hue * 6.0 - sector;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * fraction);
    let t = value * (1.0 - saturation * (1.0 - fraction));
    let color = match sector as u32 % 6 {
        0 => (value, t, p),
        1 => (q, value, p),
        2 => (p, value, t),
        3 => (p, q, value),
        4 => (t, p, value),
        _ => (value, p, q),
    };
    push_color(state, color)
}

fn hsv_to_hsl(state: &mut LuaState) -> LuaResult<u32> {
    let (hue, saturation, value) = read_normalized_color(state)?;
    let lightness = value * (1.0 - saturation / 2.0);
    let saturation = if lightness == 0.0 || lightness == 1.0 {
        0.0
    } else {
        (value - lightness) / lightness.min(1.0 - lightness)
    };
    push_color(state, (hue, saturation, lightness))
}

fn rgb_to_hsv(state: &mut LuaState) -> LuaResult<u32> {
    let red = Option::<f64>::from_stack(state, 1)?
        .unwrap_or_default()
        .clamp(0.0, 1.0);
    let green = Option::<f64>::from_stack(state, 2)?
        .unwrap_or_default()
        .clamp(0.0, 1.0);
    let blue = Option::<f64>::from_stack(state, 3)?
        .unwrap_or_default()
        .clamp(0.0, 1.0);
    let maximum = red.max(green).max(blue);
    let delta = maximum - red.min(green).min(blue);
    if delta == 0.0 {
        return push_color(state, (-1.0, 0.0, maximum));
    }
    let sector = if maximum == red {
        (green - blue) / delta
    } else if maximum == green {
        (blue - red) / delta + 2.0
    } else {
        (red - green) / delta + 4.0
    };
    push_color(
        state,
        ((sector / 6.0).rem_euclid(1.0), delta / maximum, maximum),
    )
}

use crate::DataLookup;
use crate::bridge::IntoStack;
use crate::lua_api::methods::{
    call_function_state, create_table, create_table_with_fields, table_set_num,
};
use crate::lua_api::sim;
use lychee_lua_vm::runtime_error;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    register(state)?;
    super::register_namespace(state, "C_ClassColor", &[("GetClassColor", class_color)])?;
    super::register_namespace(
        state,
        "C_ColorOverrides",
        &[
            ("GetColorForQuality", quality_color),
            ("GetDefaultColorForQuality", default_quality_color),
            ("SetColorOverride", set_override),
            ("ClearColorOverrides", clear_overrides),
            ("GetColorOverrideInfo", override_info),
            ("RemoveColorOverride", remove_override),
        ],
    )?;
    super::register_namespace(state, "C_UIColor", &[("GetColors", get_colors)])?;
    Ok(())
}
fn get_colors(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let rows = data.all_global_colors();
    drop(s);
    let DataLookup::Found { value: rows, .. } = rows else {
        return Ok(0);
    };
    let mixin = state.get_global_val("ColorMixin");
    let mix = state.get_global_val("Mixin");
    if !rows.is_empty() && mixin.is_nil() {
        return Err(runtime_error("unable to find ColorMixin"));
    }
    let list = create_table(state);
    let Val::Table(listref) = list else {
        unreachable!()
    };
    state.push(list);
    for (i, (tag, color)) in rows.into_iter().enumerate() {
        let [a, r, g, b] = color.to_be_bytes().map(|c| f64::from(f32::from(c) / 255.));
        let c = create_table_with_fields(
            state,
            &[
                ("r", Val::Num(r)),
                ("g", Val::Num(g)),
                ("b", Val::Num(b)),
                ("a", Val::Num(a)),
            ],
        );
        call_function_state(state, mix, &[c, mixin])?;
        let tag = create_string(state, &tag);
        let row = create_table_with_fields(state, &[("baseTag", tag), ("color", c)]);
        table_set_num(state, listref, (i + 1) as f64, row);
    }
    Ok(1)
}

pub(super) fn make_color(state: &mut LuaState, rgba: [f64; 4]) -> LuaResult<Val> {
    let create = state.get_global_val("CreateColor");
    if !create.is_nil() {
        return call_function_state(state, create, &rgba.map(Val::Num));
    }
    Ok(create_table_with_fields(
        state,
        &[
            ("r", Val::Num(rgba[0])),
            ("g", Val::Num(rgba[1])),
            ("b", Val::Num(rgba[2])),
            ("a", Val::Num(rgba[3])),
        ],
    ))
}
fn class_color(state: &mut LuaState) -> LuaResult<u32> {
    let class = String::from_stack(state, 1)?.to_ascii_uppercase();
    let projection = sim(state)?.data_provider.class_color(&class);
    let mut rgb = if let DataLookup::Found { value, .. } = projection {
        value.map(|v| f64::from(v) / 255.)
    } else {
        match class.as_str() {
            "WARRIOR" => [0.78, 0.61, 0.43],
            "PALADIN" => [0.96, 0.55, 0.73],
            "HUNTER" => [0.67, 0.83, 0.45],
            "ROGUE" => [1.00, 0.96, 0.41],
            "PRIEST" => [1.00, 1.00, 1.00],
            "DEATHKNIGHT" => [0.77, 0.12, 0.23],
            "SHAMAN" => [0.00, 0.44, 0.87],
            "MAGE" => [0.25, 0.78, 0.92],
            "WARLOCK" => [0.53, 0.53, 0.93],
            "MONK" => [0.00, 1.00, 0.60],
            "DRUID" => [1.00, 0.49, 0.04],
            "DEMONHUNTER" => [0.64, 0.19, 0.79],
            "EVOKER" => [0.20, 0.58, 0.50],
            "ADVENTURER" => [1.00, 1.00, 1.00],
            "TRAVELER" => [1.00, 1.00, 1.00],
            _ => return Ok(0),
        }
    };
    if let Val::Table(_) = stack_val(state, 2) {
        let tint = stack_val(state, 2);
        for (channel, key) in rgb.iter_mut().zip(["r", "g", "b"]) {
            *channel *= table_get_static(state, tint, key)
                .as_number()
                .ok_or_else(|| runtime_error("expected RGB tint"))?;
        }
    }
    make_color(state, [rgb[0], rgb[1], rgb[2], 1.])?.into_stack(state)
}
fn default_quality(state: &mut LuaState, quality: i32) -> u32 {
    const TAGS: [(&str, u32); 9] = [
        ("ITEM_POOR_COLOR", 0xff9d9d9d),
        ("ITEM_STANDARD_COLOR", 0xffffffff),
        ("ITEM_GOOD_COLOR", 0xff1eff00),
        ("ITEM_SUPERIOR_COLOR", 0xff0070dd),
        ("ITEM_EPIC_COLOR", 0xffa335ee),
        ("ITEM_LEGENDARY_COLOR", 0xffff8000),
        ("ITEM_ARTIFACT_COLOR", 0xffe6cc80),
        ("ITEM_SCALING_STAT_COLOR", 0xff00ccff),
        ("ITEM_WOW_TOKEN_COLOR", 0xff00ccff),
    ];
    let Some(&(tag, fallback)) = TAGS.get(quality as usize) else {
        return 0xffff00ff;
    };
    let color = state.get_global_val(tag);
    if let [Some(r), Some(g), Some(b)] =
        ["r", "g", "b"].map(|k| table_get_static(state, color, k).as_number())
    {
        let [r, g, b] = [r, g, b].map(|v| (v * 255.).round() as u8);
        return u32::from_be_bytes([255, r, g, b]);
    }
    match sim(state).map(|s| s.data_provider.global_color(tag)) {
        Ok(DataLookup::Found { value, .. }) => value,
        _ => fallback,
    }
}
pub(super) fn quality(state: &mut LuaState, id: i32) -> u32 {
    let active = u8::try_from(id)
        .ok()
        .and_then(|id| sim(state).ok()?.gameplay.color_overrides.get(&id).copied());
    active.unwrap_or_else(|| default_quality(state, id))
}
fn quality_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = enum_id(state, 8)?;
    let packed = quality(state, i32::from(id));
    publish_color(state, packed)
}
fn default_quality_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = enum_id(state, 8)?;
    let packed = default_quality(state, i32::from(id));
    publish_color(state, packed)
}
fn enum_id(state: &LuaState, max: u8) -> LuaResult<u8> {
    let val = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let n = val
        .as_number()
        .filter(|v| v.is_finite() && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(v))
        .ok_or_else(|| runtime_error("expected numeric color enum"))?;
    let id = (n as i32).rem_euclid(256) as u8;
    if id > max {
        return Err(runtime_error("invalid color enum"));
    }
    Ok(id)
}
fn publish_color(state: &mut LuaState, packed: u32) -> LuaResult<u32> {
    let [a, r, g, b] = packed.to_be_bytes().map(|v| f64::from(v) / 255.0);
    make_color(state, [r, g, b, a])?.into_stack(state)
}
fn set_override(state: &mut LuaState) -> LuaResult<u32> {
    use lychee_lua_vm::table_security::{TableAccess, check_table_access, unwrap_secret};
    let id = enum_id(state, 7)?;
    let color = unwrap_secret(state, stack_val(state, 2))?;
    let Val::Table(t) = color else {
        return Err(runtime_error("expected color table"));
    };
    check_table_access(state, t, None, TableAccess::Iterate)?;
    let mut channels = [0; 4];
    for (ch, key) in channels.iter_mut().zip(["a", "r", "g", "b"]) {
        let value = table_get_static(state, color, key);
        let v = unwrap_secret(state, value)?
            .as_number()
            .filter(|v| v.is_finite())
            .ok_or_else(|| runtime_error("expected finite RGBA channel"))?;
        *ch = (v.clamp(0., 1.) * 255.).round() as u8;
    }
    crate::lua_api::sim_mut(state)?
        .gameplay
        .color_overrides
        .insert(id, u32::from_be_bytes(channels));
    override_updated(state, id)
}
fn override_updated(state: &mut LuaState, id: u8) -> LuaResult<u32> {
    crate::lua_api::frame::event(state, "COLOR_OVERRIDE_UPDATED", &[Val::Num(f64::from(id))])?;
    Ok(0)
}
fn remove_override(state: &mut LuaState) -> LuaResult<u32> {
    let id = enum_id(state, 7)?;
    crate::lua_api::sim_mut(state)?
        .gameplay
        .color_overrides
        .remove(&id);
    override_updated(state, id)
}
fn clear_overrides(state: &mut LuaState) -> LuaResult<u32> {
    crate::lua_api::sim_mut(state)?
        .gameplay
        .color_overrides
        .clear();
    crate::lua_api::frame::event(state, "COLOR_OVERRIDES_RESET", &[])?;
    Ok(0)
}
fn override_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = enum_id(state, 7)?;
    let packed = sim(state)?.gameplay.color_overrides.get(&id).copied();
    let Some(packed) = packed else {
        return Val::Nil.into_stack(state);
    };
    let [_, r, g, b] = packed.to_be_bytes().map(|v| f64::from(v) / 255.0);
    let color = make_color(state, [r, g, b, 1.])?;
    let label = create_string(state, &format!("{packed:08x}"));
    create_table_with_fields(
        state,
        &[
            ("overrideType", Val::Num(id.into())),
            ("overrideColor", color),
            ("overrideColorString", label),
        ],
    )
    .into_stack(state)
}

use lychee_lua_vm::LuaApiMut;
