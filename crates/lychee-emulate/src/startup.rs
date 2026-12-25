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
    sim_mut(state)?.booting = true;
    let res = boot_inner(state);
    if let Ok(mut host) = sim_mut(state) {
        host.booting = false;
    }
    res
}

fn boot_inner(state: &mut LuaState) -> LuaResult<()> {
    let eager = {
        let s = sim(state)?;
        s.addons.eager(s.boot_mode)
    };
    for name in eager {
        crate::loader::load(state, &name)?;
    }
    crate::loader::bootstrap_on_demand(state)?;
    for name in [
        "VARIABLES_LOADED",
        "DISPLAY_SIZE_CHANGED",
        "UI_SCALE_CHANGED",
    ] {
        frame::event(state, name, &[])?;
    }
    sim_mut(state)?.started = true;
    frame::event(state, "PLAYER_LOGIN", &[])?;
    frame::event(
        state,
        "PLAYER_ENTERING_WORLD",
        &[Val::Bool(true), Val::Bool(false)],
    )?;
    for name in ["UPDATE_CHAT_WINDOWS", "UPDATE_FLOATING_CHAT_WINDOWS"] {
        frame::event(state, name, &[])?;
    }
    advance(state, 0)
}
pub fn advance(state: &mut LuaState, delta: u64) -> LuaResult<()> {
    sim_mut(state)?.clock.advance_us(delta);
    let dt = delta as f64 / 1_000_000.;
    {
        let mut s = sim_mut(state)?;
        for d in s.message_frames.values_mut() {
            d.update_wrath_rows(dt);
        }
        crate::scene_emit::resolve_layout(&mut s);
    }
    crate::input_dispatch::mouse::reconcile_hover(state)?;
    let sizes = sim_mut(state)?.widgets.drain_size_changes();
    for (id, (w, h)) in sizes {
        frame::fire_async(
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
    crate::c_api::timer::advance(state)?;
    let ids = sim(state)?.active_on_update_ids();
    for index in ids {
        let run = {
            use crate::c_api::on_update::OnUpdateMode;
            let host = sim(state)?;
            let Some(f) = host.widgets.get(index) else {
                continue;
            };
            let mode = f.on_update_mode;
            let due = mode != OnUpdateMode::Disabled
                && (!mode.requires_visibility() || host.widgets.is_ancestor_visible(index));
            drop(host);
            if due && mode.is_one_shot() {
                let mut h = sim_mut(state)?;
                if let Some(f) = h.widgets.get_mut_layout(index) {
                    f.on_update_mode = OnUpdateMode::Disabled;
                }
                h.widgets.bump_visibility_epoch();
            }
            due
        };
        if run {
            frame::fire_async(
                state,
                index,
                "OnUpdate",
                &[Val::Num(delta as f64 / 1_000_000.)],
            )?;
        }
    }
    {
        let mut s = sim_mut(state)?;
        if s.widgets.has_pending_layout_work() {
            crate::scene_emit::resolve_layout(&mut s);
        }
    }
    Ok(())
}
