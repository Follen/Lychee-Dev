// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/portraits.rs, GPL-3.0-only).
use super::*;
const UNKNOWN_PORTRAIT: &[u8] = b"Interface\\ICONS\\INV_Misc_QuestionMark";
const CLASS_PORTRAITS: &[u8] = b"Interface\\TargetingFrame\\UI-Classes-Circles";

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    // Retail UnitDocumentation.lua:563–572; Forever:572–581.
    LuaApiMut::register_function(lua, "SetPortraitTexture", set_unit_portrait)?;
    // Retail UnitDocumentation.lua:575–583; Forever:584–592.
    LuaApiMut::register_function(
        lua,
        "SetPortraitTextureFromCreatureDisplayID",
        set_creature_portrait,
    )?;
    Ok(())
}

fn set_unit_portrait(state: &mut LuaState) -> LuaResult<u32> {
    let texture = stack_val(state, 1);
    if matches!(texture, Val::Nil) {
        return Ok(0);
    }
    let unit = Option::<String>::from_stack(state, 2)?.unwrap_or_default();
    let res = {
        let sim = borrow_state(state)?;
        sim.profile.caps.secret_values_12_0
            && super::unit_identity::unit(&sim, &unit)
                .is_some_and(|u| sim.gameplay.secrecy.hidden_unit_guids.contains(&u.guid))
    };
    if res {
        return apply_portrait_file(state, texture, None);
    }
    let (file, class) = resolve_unit_art(state, &unit)?;
    if let Some(class) = class
        && file.is_none()
        && let Some(coords) = class_portrait_coords(state, &class)?
    {
        let art = Val::Str(state.gc.intern_string_static(CLASS_PORTRAITS));
        call_texture_method(state, texture, b"SetTexture", &[art])?;
        call_texture_method(state, texture, b"SetTexCoord", &coords)?;
        return Ok(0);
    }
    apply_portrait_file(state, texture, file)?;
    let full_texture = [Val::Num(0.0), Val::Num(1.0), Val::Num(0.0), Val::Num(1.0)];
    call_texture_method(state, texture, b"SetTexCoord", &full_texture)?;
    Ok(0)
}

fn resolve_unit_art(state: &LuaState, unit: &str) -> LuaResult<(Option<u32>, Option<String>)> {
    let sim = borrow_state(state)?;
    let record = super::unit_identity::unit(&sim, unit);
    let file = record.and_then(|u| sim.gameplay.unit_portraits.get(&u.guid).copied());
    let class = record
        .filter(|u| u.guid.starts_with("Player-"))
        .map(|u| u.class_file.clone());
    Ok((file, class))
}

fn class_portrait_coords(state: &mut LuaState, class: &str) -> LuaResult<Option<[Val; 4]>> {
    let coords = table_get(state, Val::Table(state.global), "CLASS_ICON_TCOORDS");
    let coords = table_get(state, coords, class);
    if !matches!(coords, Val::Table(_)) {
        return Ok(None);
    }
    let mut bounds = [Val::Nil; 4];
    for (index, bound) in bounds.iter_mut().enumerate() {
        *bound = state.gettable(coords, Val::Num((index + 1) as f64))?;
    }
    Ok(Some(bounds))
}

fn set_creature_portrait(state: &mut LuaState) -> LuaResult<u32> {
    let texture = stack_val(state, 1);
    if matches!(texture, Val::Nil) {
        return Ok(0);
    }
    let display = Option::<u32>::from_stack(state, 2)?;
    let file = {
        let sim = borrow_state(state)?;
        display.and_then(|display| sim.gameplay.creature_portraits.get(&display).copied())
    };
    apply_portrait_file(state, texture, file)
}

fn apply_portrait_file(state: &mut LuaState, texture: Val, file: Option<u32>) -> LuaResult<u32> {
    let art = match file {
        Some(file) => Val::Num(file.into()),
        None => Val::Str(state.gc.intern_string_static(UNKNOWN_PORTRAIT)),
    };
    call_texture_method(state, texture, b"SetTexture", &[art])?;
    Ok(0)
}

fn call_texture_method(
    state: &mut LuaState,
    texture: Val,
    method: &'static [u8],
    values: &[Val],
) -> LuaResult<()> {
    let key = state.gc.intern_string_static(method);
    let setter = state.gettable(texture, Val::Str(key))?;
    let mut args = Vec::with_capacity(1 + values.len());
    args.push(texture);
    args.extend_from_slice(values);
    call_function_state(state, setter, &args)?;
    Ok(())
}
