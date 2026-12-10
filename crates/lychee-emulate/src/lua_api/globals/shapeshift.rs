// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/real/shapeshift.rs, GPL-3.0-only).
use super::*;
fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i32),
        _ => None,
    }
}

fn form_index_to_zero_based(index: i32) -> Option<usize> {
    usize::try_from(index.checked_sub(1)?).ok()
}

fn push_form_info(state: &mut LuaState, form: &ShapeshiftForm) -> u32 {
    let texture = match form.texture.parse::<u32>() {
        Ok(icon) => Val::Num(f64::from(icon)),
        Err(_) => create_string(state, &form.texture),
    };
    state.push(texture);
    if wrath(state) {
        let name = create_string(state, &form.name);
        state.push(name);
        state.push(if form.is_active {
            Val::Num(1.0)
        } else {
            Val::Nil
        });
        let castable = form.is_active || form.is_castable;
        state.push(if castable { Val::Num(1.0) } else { Val::Nil });
    } else {
        state.push(Val::Bool(form.is_active));
        state.push(Val::Bool(form.is_castable));
        state.push(Val::Num(form.spell_id as f64));
    }
    4
}

fn push_missing_form_info(state: &mut LuaState) -> u32 {
    if wrath(state) {
        return 0;
    }
    state.push(Val::Nil);
    1
}

fn form_info_index(state: &LuaState) -> LuaResult<Option<i32>> {
    if !wrath(state) {
        return Ok(stack_i32(state, 1));
    }
    let value = stack_val(state, 1);
    let number = match value {
        Val::Num(number) => Some(number),
        Val::Str(_) => val_to_string(state, value).and_then(|s| s.trim().parse::<f64>().ok()),
        _ => None,
    }
    .filter(|number| *number != 0.0)
    .ok_or_else(|| lychee_lua_vm::runtime_error("Usage: GetShapeshiftFormInfo(index)"))?;
    Ok(Some(number as i32))
}

fn get_num_shapeshift_forms(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.shapes.forms.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn get_shapeshift_form(state: &mut LuaState) -> LuaResult<u32> {
    let active_index = borrow_state(state)?
        .gameplay
        .shapes
        .forms
        .iter()
        .position(|form| form.is_active)
        .map(|index| index + 1)
        .unwrap_or(0);
    state.push(Val::Num(active_index as f64));
    Ok(1)
}

fn get_shapeshift_form_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = form_info_index(state)? else {
        return Ok(push_missing_form_info(state));
    };
    let Some(zero_based) = form_index_to_zero_based(index) else {
        return Ok(push_missing_form_info(state));
    };
    let form = borrow_state(state)?
        .gameplay
        .shapes
        .forms
        .get(zero_based)
        .cloned();
    let Some(form) = form else {
        return Ok(push_missing_form_info(state));
    };
    let pushed = push_form_info(state, &form);
    Ok(pushed)
}

fn get_shapeshift_form_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let index = stack_i32(state, 1).unwrap_or(0);
    let (start, duration) = form_cooldown_times(&*borrow_state(state)?, index);
    state.push(Val::Num(start));
    state.push(Val::Num(duration));
    state.push(Val::Num(1.0));
    Ok(3)
}

fn cast_shapeshift_form(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = stack_i32(state, 1) else {
        return Ok(0);
    };
    let Some(zero_based) = form_index_to_zero_based(index) else {
        return Ok(0);
    };
    let updated = {
        let mut sim = borrow_state_mut(state)?;
        let in_range = zero_based < sim.gameplay.shapes.forms.len();
        if !in_range {
            return Ok(0);
        }
        let was_active = sim.gameplay.shapes.forms[zero_based].is_active;
        for form in sim.gameplay.shapes.forms.iter_mut() {
            form.is_active = false;
        }
        sim.gameplay.shapes.forms[zero_based].is_active = !was_active;
        let sim = &mut *sim;
        sim.gameplay.shapes.sync_power(&mut sim.world);
        true
    };
    if updated {
        crate::lua_api::frame::event(state, "UPDATE_SHAPESHIFT_FORM", &[])?;
        let player = crate::lua_api::methods::create_string(state, "player");
        crate::lua_api::frame::event(state, "UNIT_DISPLAYPOWER", &[player])?;
    }
    Ok(0)
}

fn cancel_shapeshift_form(state: &mut LuaState) -> LuaResult<u32> {
    {
        let mut sim = borrow_state_mut(state)?;
        if !sim.world.units.contains_key("player") {
            return Ok(0);
        }
        let Some(form) = sim
            .gameplay
            .shapes
            .forms
            .iter_mut()
            .find(|form| form.is_active)
        else {
            return Ok(0);
        };
        form.is_active = false;
        let sim = &mut *sim;
        sim.gameplay.shapes.sync_power(&mut sim.world);
    }
    crate::lua_api::frame::event(state, "UPDATE_SHAPESHIFT_FORM", &[])?;
    let player = create_string(state, "player");
    crate::lua_api::frame::event(state, "UNIT_DISPLAYPOWER", &[player])?;
    Ok(0)
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    LuaApiMut::register_function(lua, "GetShapeshiftFormID", |s| {
        let h = sim(s)?;
        let shapes = &h.gameplay.shapes;
        let v = shapes
            .forms
            .iter()
            .find(|f| f.is_active)
            .and_then(|f| shapes.form_ids.get(&f.spell_id))
            .copied();
        drop(h);
        v.into_stack(s)
    })?;
    LuaApiMut::register_function(lua, "GetNumShapeshiftForms", get_num_shapeshift_forms)?;
    LuaApiMut::register_function(lua, "GetShapeshiftForm", get_shapeshift_form)?;
    LuaApiMut::register_function(lua, "GetShapeshiftFormInfo", get_shapeshift_form_info)?;
    LuaApiMut::register_function(
        lua,
        "GetShapeshiftFormCooldown",
        get_shapeshift_form_cooldown,
    )?;
    LuaApiMut::register_function(lua, "CastShapeshiftForm", cast_shapeshift_form)?;
    if borrow_state(lua.state_mut())?.profile.source_family == crate::SourceFamily::Mainline {
        LuaApiMut::register_function(lua, "CancelShapeshiftForm", cancel_shapeshift_form)?;
    }
    Ok(())
}
fn wrath(state: &LuaState) -> bool {
    borrow_state(state).is_ok_and(|s| s.profile.source_family == crate::SourceFamily::WrathTitan)
}
fn form_cooldown_times(sim: &crate::SimState, index: i32) -> (f64, f64) {
    sim.gameplay
        .shapes
        .cooldowns
        .get(&index)
        .filter(|(start, duration)| start + duration > sim.clock.seconds())
        .copied()
        .unwrap_or_default()
}
#[derive(Default)]
pub struct Shapes {
    pub forms: Vec<ShapeshiftForm>,
    pub form_ids: std::collections::BTreeMap<u32, u32>,
    pub cooldowns: std::collections::BTreeMap<i32, (f64, f64)>,
    pub power_types: std::collections::BTreeMap<u32, u8>,
    pub base_power: Option<u8>,
}
impl Shapes {
    fn sync_power(&mut self, world: &mut crate::WorldState) {
        let Some(unit) = world.units.get_mut("player") else {
            return;
        };
        if let Some(power) = self
            .forms
            .iter()
            .find(|f| f.is_active)
            .and_then(|f| self.power_types.get(&f.spell_id))
        {
            self.base_power.get_or_insert(unit.power_type);
            unit.power_type = *power;
        } else if let Some(old) = self.base_power.take() {
            unit.power_type = old
        }
    }
}
#[derive(Clone)]
pub struct ShapeshiftForm {
    pub name: String,
    pub texture: String,
    pub spell_id: u32,
    pub is_active: bool,
    pub is_castable: bool,
}
