// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/startup.rs, GPL-3.0-only).
use crate::lua_api::{frame, methods::*, sim, sim_mut};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(crate) fn bind_roots(state: &mut LuaState) -> LuaResult<()> {
    let (world, _) = frame::allocate(state, "WorldFrame", Some("WorldFrame".into()), None)?;
    frame::allocate(state, "Frame", Some("UIParent".into()), Some(world))?;
    Ok(())
}
pub fn boot(state: &mut LuaState) -> LuaResult<()> {
    if sim(state)?.started {
        return Ok(());
    }
    let eager = sim(state)?.addons.eager();
    for name in eager {
        crate::loader::load(state, &name)?;
    }
    sim_mut(state)?.started = true;
    for name in [
        "VARIABLES_LOADED",
        "DISPLAY_SIZE_CHANGED",
        "UI_SCALE_CHANGED",
        "PLAYER_LOGIN",
    ] {
        frame::event(state, name, &[])?;
    }
    frame::event(
        state,
        "PLAYER_ENTERING_WORLD",
        &[Val::Bool(true), Val::Bool(false)],
    )?;
    Ok(())
}
pub fn advance(state: &mut LuaState, delta: u64) -> LuaResult<()> {
    sim_mut(state)?.clock.advance_us(delta);
    let dt = delta as f64 / 1_000_000.;
    {
        let mut s = sim_mut(state)?;
        for d in s.message_frames.values_mut() {
            d.update_wrath_rows(dt);
        }
        let ids = s.widgets.iter_ids().collect::<Vec<_>>();
        let dirty = ids
            .into_iter()
            .filter(|i| {
                s.widgets.is_rect_dirty(*i)
                    || s.widgets.get(*i).is_some_and(|f| f.layout_rect.is_none())
            })
            .collect::<Vec<_>>();
        for id in dirty {
            s.resolve_rect_if_dirty(id);
            s.widgets.clear_rect_dirty(id);
        }
    }
    let sizes = sim_mut(state)?.widgets.drain_size_changes();
    for (id, (w, h)) in sizes {
        frame::fire(
            state,
            id,
            "OnSizeChanged",
            &[Val::Num(w.into()), Val::Num(h.into())],
        )?;
    }
    crate::lua_api::animation_runtime::advance(state, dt)?;
    crate::lua_api::editbox_update::flush(state)?;
    let pending = sim_mut(state)?.events.drain();
    for event in pending {
        let args = event
            .args
            .iter()
            .map(|arg| match arg {
                crate::event::EventArg::Nil => Val::Nil,
                crate::event::EventArg::Boolean(b) => Val::Bool(*b),
                crate::event::EventArg::Number(n) => Val::Num(*n),
                crate::event::EventArg::String(s) => create_string(state, s),
            })
            .collect::<Vec<_>>();
        frame::event(state, &event.name, &args)?;
    }
    let tick = registry_get(state, "timer.tick");
    call_function_state(state, tick, &[])?;
    let ids = sim(state)?.widgets.iter_ids().collect::<Vec<_>>();
    for index in ids {
        if sim(state)?.widgets.is_ancestor_visible(index) {
            frame::fire(
                state,
                index,
                "OnUpdate",
                &[Val::Num(delta as f64 / 1_000_000.)],
            )?;
        }
    }
    Ok(())
}
