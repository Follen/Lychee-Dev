// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/social_probes.rs, GPL-3.0-only).
use super::*;
use crate::c_api::specialization::{CLASS_FILES, selected_classes};
use crate::lua_api::frame::event as dispatch_event_now;
fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    }
}

fn get_num_titles(state: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(state)?.gameplay.titles.len() as f64;
    state.push(Val::Num(n));
    Ok(1)
}

fn get_title_name(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(0);
    let name = {
        let sim = borrow_state(state)?;
        usize::try_from(index.saturating_sub(1))
            .ok()
            .and_then(|idx| sim.gameplay.titles.get(idx).cloned())
    };
    match name {
        Some(name) => {
            let val = create_string(state, &name);
            state.push(val);
            state.push(Val::Bool(true));
        }
        None => {
            state.push(Val::Nil);
            state.push(Val::Nil);
        }
    }
    Ok(2)
}

fn is_title_known(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(0);
    let known = if index < 1 {
        false
    } else {
        let sim = borrow_state(state)?;
        usize::try_from(index - 1)
            .ok()
            .map(|idx| idx < sim.gameplay.titles.len())
            .unwrap_or(false)
    };
    state.push(Val::Bool(known));
    Ok(1)
}

fn get_current_title(state: &mut LuaState) -> LuaResult<u32> {
    let current = borrow_state(state)?.gameplay.current_title.unwrap_or(-1);
    state.push(Val::Num(current as f64));
    Ok(1)
}

fn set_current_title(state: &mut LuaState) -> LuaResult<u32> {
    let requested = stack_i32(state, 1).unwrap_or(-1);
    {
        let mut sim = borrow_state_mut(state)?;
        let resolved = if requested < 1 {
            -1
        } else if usize::try_from(requested - 1)
            .ok()
            .map(|idx| idx < sim.gameplay.titles.len())
            .unwrap_or(false)
        {
            requested
        } else {
            -1
        };
        sim.gameplay.current_title = Some(resolved);
    }
    let unit = create_string_static(state, "player");
    dispatch_event_now(state, "UNIT_NAME_UPDATE", &[unit])?;
    Ok(0)
}
fn get_num_classes(state: &mut LuaState) -> LuaResult<u32> {
    let count = selected_classes(sim(state)?.profile.source_family).len();
    (count as u32).into_stack(state)
}
fn get_class_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(1);
    let current = sim(state)?;
    let ids = selected_classes(current.profile.source_family);
    let Some(&id) = usize::try_from(index.saturating_sub(1))
        .ok()
        .and_then(|i| ids.get(i))
    else {
        return Ok(0);
    };
    let token = CLASS_FILES[id as usize - 1];
    let labels = current.data_provider.localized_classes(false);
    drop(current);
    let DataLookup::Found { value, .. } = labels else {
        return Err(runtime_error("ChrClasses projection unavailable"));
    };
    value
        .get(token)
        .map_or(token, String::as_str)
        .into_stack(state)?;
    token.into_stack(state)?;
    id.into_stack(state)?;
    Ok(3)
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetNumTitles", get_num_titles)?;
    lua.register_function("GetTitleName", get_title_name)?;
    lua.register_function("IsTitleKnown", is_title_known)?;
    lua.register_function("GetCurrentTitle", get_current_title)?;
    lua.register_function("SetCurrentTitle", set_current_title)?;
    lua.register_function("GetNumClasses", get_num_classes)?;
    lua.register_function("GetClassInfo", get_class_info)?;
    Ok(())
}
