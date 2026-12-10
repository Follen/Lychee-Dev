// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_minimap_tracking, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::{frame, methods::*, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, table_security, vm::state::LuaState};
pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_Minimap",
        &[
            ("ShouldUseHybridMinimap", |s| {
                let v = sim(s)?.gameplay.hybrid_minimap;
                v.into_stack(s)
            }),
            ("GetNumTrackingTypes", |s| {
                let n = sim(s)?.gameplay.minimap_tracking.len();
                (n as f64).into_stack(s)
            }),
            ("GetTrackingInfo", info),
            ("GetTrackingFilter", filter),
            ("SetTracking", set),
            ("ClearAllTracking", clear),
            ("GetViewRadius", |s| {
                let radius = sim(s)?.gameplay.minimap_radius.unwrap_or(200.0);
                radius.into_stack(s)
            }),
        ],
    )?;
    if !sim(state)?.profile.source_family.is_mainline_family() {
        table_set_rust_fn_static(state, state.global, "GetTrackingTexture", texture)?;
    }
    Ok(())
}
fn texture(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let icon = s
        .gameplay
        .minimap_tracking
        .iter()
        .find(|row| s.gameplay.tracking_mask & row.mask != 0)
        .map(|row| row.texture);
    drop(s);
    icon.into_stack(state)
}
fn info(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?.checked_sub(1);
    let s = sim(state)?;
    let record = index
        .and_then(|i| s.gameplay.minimap_tracking.get(i as usize))
        .cloned();
    let mask = s.gameplay.tracking_mask;
    drop(s);
    let Some(r) = record else {
        return Val::Nil.into_stack(state);
    };
    let name = create_string(state, &r.name);
    let kind = create_string(state, &r.kind);
    create_table_with_fields(
        state,
        &[
            ("name", name),
            ("type", kind),
            ("subType", Val::Num(r.subtype.into())),
            ("texture", Val::Num(r.texture.into())),
            ("active", Val::Bool(mask & r.mask != 0)),
        ],
    )
    .into_stack(state)
}
fn filter(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let pair = s
        .gameplay
        .tracking_filter
        .or_else(|| (!s.profile.source_family.is_mainline_family()).then_some((0, 0)));
    drop(s);
    let t = if let Some((filter, spell)) = pair {
        create_table_with_fields(
            state,
            &[
                ("filterID", Val::Num(filter.into())),
                ("spellID", Val::Num(spell.into())),
            ],
        )
    } else {
        create_table(state)
    };
    t.into_stack(state)
}
fn set(state: &mut LuaState) -> LuaResult<u32> {
    let i = u32::from_stack(state, 1)?.checked_sub(1);
    let s = sim(state)?;
    let bits = i
        .and_then(|i| s.gameplay.minimap_tracking.get(i as usize))
        .map(|r| r.mask);
    drop(s);
    let Some(mask) = bits else { return Ok(0) };
    let Val::Bool(enabled) = table_security::unwrap_secret(state, stack_val(state, 2))? else {
        return Err(lychee_lua_vm::runtime_error(
            "SetTracking requires a boolean",
        ));
    };
    update(state, if enabled { mask } else { 0 }, mask)
}
fn clear(state: &mut LuaState) -> LuaResult<u32> {
    let mask = sim(state)?
        .gameplay
        .minimap_tracking
        .iter()
        .fold(0, |bits, r| bits | r.mask);
    update(state, 0, mask)
}
fn update(state: &mut LuaState, bits: u32, mask: u32) -> LuaResult<u32> {
    let mut s = sim_mut(state)?;
    let before = s.gameplay.tracking_mask;
    s.gameplay.tracking_mask = (before & !mask) | bits;
    let changed = before != s.gameplay.tracking_mask;
    drop(s);
    if changed {
        frame::event(state, "MINIMAP_UPDATE_TRACKING", &[])?;
    }
    Ok(0)
}
