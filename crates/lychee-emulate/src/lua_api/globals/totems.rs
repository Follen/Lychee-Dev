// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (globals/real/totems, GPL-3.0-only).
use super::*;
#[derive(Default, Clone)]
pub struct Totem {
    pub name: String,
    pub start: f64,
    pub duration: f64,
    pub icon: u32,
    pub spell: u32,
    pub rate: Option<f64>,
    pub cannot_dismiss: bool,
}
fn slot(state: &LuaState) -> LuaResult<Option<usize>> {
    Ok(Option::<u32>::from_stack(state, 1)?
        .and_then(|i| i.checked_sub(1))
        .map(|i| i as usize))
}
fn active(state: &LuaState) -> LuaResult<Option<Totem>> {
    let index = slot(state)?;
    let h = sim(state)?;
    let now = h.clock.seconds();
    Ok(index
        .and_then(|i| h.gameplay.totems.get(i)?.as_ref())
        .filter(|t| t.duration > 0. && now < t.start + t.duration)
        .cloned())
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetTotemInfo", |s| {
        let t = active(s)?;
        let Some(t) = t else {
            (false, Val::Nil, 0., 0.).into_stack(s)?;
            Val::Nil.into_stack(s)?;
            return Ok(5);
        };
        (true, t.name, t.start, t.duration).into_stack(s)?;
        t.icon.into_stack(s)?;
        if sim(s)?.profile.source_family == crate::SourceFamily::Forever {
            (t.rate.unwrap_or(1.), t.spell).into_stack(s)?;
            return Ok(7);
        }
        Ok(5)
    })?;
    lua.register_function("GetNumTotemSlots", |s| {
        let n = sim(s)?.gameplay.totems.len() as u32;
        n.into_stack(s)
    })?;
    lua.register_function("GetTotemTimeLeft", |s| {
        let h = sim(s)?;
        let now = h.clock.seconds();
        let forever = h.profile.source_family == crate::SourceFamily::Forever;
        drop(h);
        let left = active(s)?.map_or(0., |t| {
            (t.start + t.duration - now)
                / if forever {
                    t.rate.filter(|r| *r > 0.).unwrap_or(1.)
                } else {
                    1.
                }
        });
        left.into_stack(s)
    })?;
    lua.register_function("GetTotemCannotDismiss", |s| {
        let value = active(s)?.map(|t| t.cannot_dismiss);
        value.into_stack(s)
    })?;
    lua.register_function("DestroyTotem", |s| {
        if active(s)?.is_some_and(|t| !t.cannot_dismiss)
            && let Some(index) = slot(s)?
        {
            sim_mut(s)?.gameplay.totems[index] = None;
            crate::lua_api::frame::event(s, "PLAYER_TOTEM_UPDATE", &[Val::Num(index as f64 + 1.)])?;
        }
        Ok(0)
    })
}
