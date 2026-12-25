// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/utility_system_spell/spell_api.rs, GPL-3.0-only).
use crate::{SourceFamily, bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val, vm::state::LuaState};
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    if borrow_state(lua.state_mut())?
        .profile
        .source_family
        .is_mainline_family()
    {
        globals_table! { lua;
            UnitCastingDuration => |s| cast_duration(s, CastSlot::Casting, false),
            UnitChannelDuration => |s| cast_duration(s, CastSlot::Channeling, false),
            UnitEmpoweredChannelDuration => |s| cast_duration(s, CastSlot::Channeling, true),
        }?;
    }
    globals_table! { lua;
        UnitCastingInfo => unit_casting_info,
        UnitChannelInfo => unit_channel_info,
    }?;
    lua.register_function("SpellStopCasting", |s| {
        let mut host = borrow_state_mut(s)?;
        let stopped = host.gameplay.cast.take().is_some() || host.gameplay.channel.take().is_some();
        drop(host);
        s.push(Val::Bool(stopped));
        Ok(1)
    })?;
    lua.register_function("SpellIsTargeting", |s| {
        let targeting = borrow_state(s)?.gameplay.pending_spell.is_some();
        s.push(Val::Bool(targeting));
        Ok(1)
    })?;
    lua.register_function("SpellStopTargeting", |s| {
        let cleared = borrow_state_mut(s)?.gameplay.pending_spell.take().is_some();
        s.push(Val::Bool(cleared));
        Ok(1)
    })?;
    lua.register_function("GetSpellBaseCooldown", |s| {
        let spell_id = stack_val(s, 1).as_number().map(|n| n as u32).unwrap_or(0);
        if spell_id == 0 {
            return Ok(0);
        }
        // Returns (cooldownMS, gcdMS) matching WoW GetSpellBaseCooldown contract.
        s.push(Val::Num(0.0));
        s.push(Val::Num(1500.0));
        Ok(2)
    })
}
#[derive(Clone, Copy)]
pub(crate) enum CastSlot {
    Casting,
    Channeling,
}
impl CastSlot {
    pub(crate) fn for_channel(channel: bool) -> Self {
        if channel {
            Self::Channeling
        } else {
            Self::Casting
        }
    }

    fn get<'a>(self, game: &'a crate::GameplayState, unit: &str) -> Option<&'a CastInfoSnapshot> {
        match (self, unit) {
            (Self::Casting, "player") => game.cast.as_ref(),
            (Self::Channeling, "player") => game.channel.as_ref(),
            (Self::Casting, _) => game.unit_casts.get(unit),
            (Self::Channeling, _) => game.unit_channels.get(unit),
        }
    }

    pub(crate) fn replace(
        self,
        game: &mut crate::GameplayState,
        unit: &str,
        next: Option<CastInfoSnapshot>,
    ) -> Option<CastInfoSnapshot> {
        let map = match (self, unit) {
            (Self::Casting, "player") => return std::mem::replace(&mut game.cast, next),
            (Self::Channeling, "player") => return std::mem::replace(&mut game.channel, next),
            (Self::Casting, _) => &mut game.unit_casts,
            (Self::Channeling, _) => &mut game.unit_channels,
        };
        match next {
            Some(cast) => map.insert(unit.to_owned(), cast),
            None => map.remove(unit),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct CastInfoSnapshot {
    pub spell_name: String,
    pub spell_subtext: String,
    pub icon_path: String,
    pub start_time: f64,
    pub end_time: f64,
    pub cast_id: u32,
    pub spell_id: u32,
    pub num_empower_stages: u32,
    pub delay_time: f64,
}
fn cast_duration(s: &mut LuaState, slot: CastSlot, empowered: bool) -> LuaResult<u32> {
    let unit = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
    let host = borrow_state(s)?;
    let cast = slot.get(&host.gameplay, &unit);
    let times = cast
        .filter(|c| (!empowered || c.num_empower_stages > 0) && c.end_time >= host.clock.seconds())
        .map(|c| (c.start_time, c.end_time));
    drop(host);
    match times {
        Some((start, end)) => crate::c_api::duration::push_cast(s, start, end),
        None => Ok(0),
    }
}
fn unit_casting_info(state: &mut LuaState) -> LuaResult<u32> {
    push_unit_cast_info(state, CastSlot::Casting)
}

fn unit_channel_info(state: &mut LuaState) -> LuaResult<u32> {
    push_unit_cast_info(state, CastSlot::Channeling)
}

fn push_unit_cast_info(state: &mut LuaState, slot: CastSlot) -> LuaResult<u32> {
    if wrath(state) && !matches!(stack_val(state, 1), Val::Str(_)) {
        let usage = match slot {
            CastSlot::Casting => "Usage: UnitCastingInfo(\"unit\")",
            CastSlot::Channeling => "Usage: UnitChannelInfo(\"unit\")",
        };
        return Err(lychee_lua_vm::runtime_error(usage));
    }
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let Some(cast_info) = ({
        let s = borrow_state(state)?;
        slot.get(&s.gameplay, &unit)
            .filter(|cast| !wrath(state) || cast.end_time > s.clock.seconds())
            .cloned()
    }) else {
        return Ok(0);
    };
    if matches!(slot, CastSlot::Channeling) {
        return Ok(push_channel_info(state, &cast_info));
    }
    Ok(push_cast_info(state, &cast_info))
}

fn legacy_cast_icon_filename(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let filename = path.replace('/', "\\");
    if filename.to_ascii_lowercase().starts_with("interface\\") {
        filename
    } else {
        format!("Interface\\{filename}")
    }
}

fn push_common_cast_fields(state: &mut LuaState, cast_info: &CastInfoSnapshot) {
    let spell_name_val = create_string(state, &cast_info.spell_name);
    // INFERRED: display-override and localized-channel inputs are not modeled.
    let spell_name_display_val = create_string(state, &cast_info.spell_name);
    let icon_path_val = if wrath(state) {
        let filename = legacy_cast_icon_filename(&cast_info.icon_path);
        create_string(state, &filename)
    } else {
        create_string(state, &cast_info.icon_path)
    };
    state.push(spell_name_val);
    if wrath(state) {
        let rank = create_string(state, &cast_info.spell_subtext);
        state.push(rank);
    }
    state.push(spell_name_display_val);
    state.push(icon_path_val);
    state.push(Val::Num(cast_info.start_time * 1000.0));
    state.push(Val::Num(cast_info.end_time * 1000.0));
    state.push(Val::Bool(false));
}

fn push_cast_info(state: &mut LuaState, cast_info: &CastInfoSnapshot) -> u32 {
    push_common_cast_fields(state, cast_info);
    if wrath(state) {
        state.push(Val::Num(cast_info.cast_id as f64));
        state.push(Val::Bool(false));
        return 9;
    }
    if modern(state) {
        let guid = format!("Cast-Sim-{}", cast_info.cast_id);
        let value = create_string(state, &guid);
        state.push(value);
    } else {
        state.push(Val::Num(cast_info.cast_id as f64));
    }
    state.push(Val::Bool(false));
    state.push(Val::Num(cast_info.spell_id as f64));
    if modern(state) {
        state.push(Val::Num(cast_info.cast_id as f64));
        state.push(Val::Num(cast_info.delay_time * 1000.0));
        11
    } else {
        9
    }
}

fn push_channel_info(state: &mut LuaState, cast_info: &CastInfoSnapshot) -> u32 {
    push_common_cast_fields(state, cast_info);
    if wrath(state) {
        state.push(Val::Bool(false));
        return 8;
    }
    state.push(Val::Bool(false));
    state.push(Val::Num(cast_info.spell_id as f64));
    state.push(Val::Bool(cast_info.num_empower_stages > 0));
    state.push(Val::Num(cast_info.num_empower_stages as f64));
    if modern(state) {
        state.push(Val::Num(cast_info.cast_id as f64));
        11
    } else {
        10
    }
}
fn wrath(state: &LuaState) -> bool {
    borrow_state(state).is_ok_and(|s| s.profile.source_family == SourceFamily::WrathTitan)
}
fn modern(state: &LuaState) -> bool {
    borrow_state(state).is_ok_and(|s| s.profile.source_family.is_mainline_family())
}
