// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_duration_object/core.rs, GPL-3.0-only).
use crate::{
    bridge::{IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::{
        methods::{create_table, registry_get, registry_set},
        sim,
    },
};
use lychee_lua_vm::{
    LuaResult, RustFn, Val, runtime_error, table_security,
    vm::{state::LuaState, value::Userdata},
};

model_defaults! {
    #[derive(Clone, Copy)]
    struct Timing {
        start: f64 = 0.,
        base: f64 = 0.,
        rate: f64 = 1.,
        secret: bool,
    }
}
impl Timing {
    fn span(self) -> f64 {
        self.base / self.rate
    }
    fn end(self) -> f64 {
        self.start + self.span()
    }
    fn elapsed(self, now: f64) -> f64 {
        (now - self.start).clamp(0., self.span())
    }
}
fn object(s: &mut LuaState, at: i32) -> LuaResult<&mut Timing> {
    let Val::Userdata(id) = stack_val(s, at) else {
        return Err(runtime_error("expected LuaDurationObject"));
    };
    s.gc.userdata
        .get_mut(id)
        .and_then(|u| u.downcast_mut::<Timing>())
        .ok_or_else(|| runtime_error("expected LuaDurationObject"))
}
/// Read `(span, elapsed, secret)` from a `LuaDurationObject`, if `val` is one.
pub(crate) fn timing_snapshot(s: &LuaState, val: Val) -> Option<(f64, f64, bool)> {
    let Val::Userdata(id) = val else {
        return None;
    };
    let timing = *s.gc.userdata.get(id)?.downcast_ref::<Timing>()?;
    let now = sim(s).ok()?.clock.seconds();
    Some((timing.span(), timing.elapsed(now), timing.secret))
}
/// Transfer native timing directly to a widget. The receiver retains the secrecy bit.
pub(crate) fn apply_to_cooldown(s: &mut LuaState, id: u64, clear_if_zero: bool) -> LuaResult<()> {
    let timing = *object(s, 2)?;
    let mut host = crate::lua_api::sim_mut(s)?;
    let frame = host
        .widgets
        .get_mut_visual(id)
        .ok_or_else(|| runtime_error("unknown cooldown"))?;
    if timing.base == 0. && !clear_if_zero {
        frame.secret_timing |= timing.secret;
        return Ok(());
    }
    frame.cooldown_start = if timing.base == 0. { 0. } else { timing.start };
    frame.cooldown_duration = timing.span();
    frame.cooldown_mod_rate = if timing.base == 0. { 1. } else { timing.rate };
    frame.cooldown_display_duration_ms = timing.span() * 1000.;
    frame.secret_timing = timing.secret;
    Ok(())
}
fn push(s: &mut LuaState, timing: Timing) -> LuaResult<u32> {
    let Val::Table(mt) = registry_get(s, "duration.methods") else {
        return Err(runtime_error("missing duration metatable"));
    };
    let id =
        s.gc.alloc_userdata(Userdata::with_metatable(Box::new(timing), mt));
    lua_values!(s, Val::Userdata(id))
}
pub(crate) fn push_cast(s: &mut LuaState, start: f64, end: f64) -> LuaResult<u32> {
    push(
        s,
        Timing {
            start,
            base: (end - start).max(0.),
            ..Timing::default()
        },
    )
}
pub(crate) fn push_cooldown(
    s: &mut LuaState,
    start: f64,
    duration: f64,
    mod_rate: f64,
    secret: bool,
) -> LuaResult<u32> {
    push(
        s,
        Timing {
            start,
            base: duration.max(0.),
            rate: if mod_rate > 0. { mod_rate } else { 1. },
            secret,
        },
    )
}
fn number(s: &LuaState, i: i32) -> LuaResult<f64> {
    table_security::unwrap_secret(s, stack_val(s, i))?
        .as_number()
        .filter(|n| n.is_finite())
        .ok_or_else(|| runtime_error("expected finite duration value"))
}
#[derive(Clone, Copy)]
enum Endpoint {
    Start,
    End,
    Span,
}
fn set(s: &mut LuaState, which: Endpoint) -> LuaResult<u32> {
    if object(s, 1)?.secret && !table_security::can_access_secrets(s) {
        return Err(runtime_error("secret duration"));
    }
    let a = number(s, 2)?;
    let b = number(s, 3)?;
    let rate = if stack_val(s, 4).is_nil() || matches!(which, Endpoint::Span) {
        1.
    } else {
        number(s, 4)?
    };
    let (start, base) = match which {
        Endpoint::Start => (a, b),
        Endpoint::End => (a - b / rate, b),
        Endpoint::Span => (a, b - a),
    };
    let secret = (s.base + 1..s.top).any(|i| table_security::is_secret_value(s, s.stack_get(i)));
    let t = Timing {
        start,
        base,
        rate,
        secret,
    };
    if rate <= 0. || base < 0. || !t.end().is_finite() || !t.span().is_finite() {
        return Err(runtime_error("invalid duration endpoints"));
    }
    *object(s, 1)? = t;
    Ok(0)
}
pub(super) fn remaining(s: &mut LuaState, v: Val) -> LuaResult<Val> {
    if let Val::Num(_) = v {
        return Ok(v);
    }
    let Val::Userdata(id) = v else {
        return Err(runtime_error("expected duration"));
    };
    let t = *s
        .gc
        .userdata
        .get(id)
        .and_then(|u| u.downcast_ref::<Timing>())
        .ok_or_else(|| runtime_error("expected duration"))?;
    let val = Val::Num(t.span() - t.elapsed(sim(s)?.clock.seconds()));
    if t.secret {
        table_security::wrap_secret(s, val)
    } else {
        Ok(val)
    }
}
fn query(s: &mut LuaState, project: fn(Timing, f64) -> Val) -> LuaResult<u32> {
    let t = *object(s, 1)?;
    let now = sim(s)?.clock.seconds();
    let v = project(t, now);
    let v = if t.secret {
        table_security::wrap_secret(s, v)?
    } else {
        v
    };
    v.into_stack(s)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::duration_text_binding::install(s)?;
    let mt = create_table(s);
    let Val::Table(id) = mt else { unreachable!() };
    registry_set(s, "duration.methods", mt);
    lua_fields!(s, mt, { "__index" => mt, "__metatable" => false });
    let methods: &[(&str, RustFn)] = &[
        ("SetTimeFromStart", |s| set(s, Endpoint::Start)),
        ("SetTimeFromEnd", |s| set(s, Endpoint::End)),
        ("SetTimeSpan", |s| set(s, Endpoint::Span)),
        ("Reset", |s| reset(s, false)),
        ("SetToDefaults", |s| reset(s, true)),
        ("Copy", |s| {
            let t = *object(s, 1)?;
            push(s, t)
        }),
        ("Assign", |s| {
            let t = *object(s, 2)?;
            if object(s, 1)?.secret && !table_security::can_access_secrets(s) {
                return Err(runtime_error("secret duration"));
            }
            *object(s, 1)? = t;
            Ok(0)
        }),
        ("GetStartTime", |s| query(s, |t, _| Val::Num(t.start))),
        ("GetEndTime", |s| query(s, |t, _| Val::Num(t.end()))),
        ("GetTotalDuration", |s| query(s, |t, _| Val::Num(t.span()))),
        ("GetModRate", |s| query(s, |t, _| Val::Num(t.rate))),
        ("GetRemainingDuration", |s| {
            query(s, |t, now| Val::Num(t.span() - t.elapsed(now)))
        }),
        ("GetElapsedDuration", |s| {
            query(s, |t, now| Val::Num(t.elapsed(now)))
        }),
        ("GetElapsedPercent", |s| {
            query(s, |t, now| {
                Val::Num(if t.span() > 0. {
                    t.elapsed(now) / t.span()
                } else {
                    0.
                })
            })
        }),
        ("GetRemainingPercent", |s| {
            query(s, |t, now| {
                Val::Num(if t.span() > 0. {
                    1. - t.elapsed(now) / t.span()
                } else {
                    0.
                })
            })
        }),
        ("HasExpired", |s| {
            query(s, |t, now| Val::Bool(now >= t.end()))
        }),
        ("HasStarted", |s| {
            query(s, |t, now| Val::Bool(now >= t.start))
        }),
        ("IsZero", |s| query(s, |t, _| Val::Bool(t.base == 0.))),
        ("IsActive", |s| {
            query(s, |t, n| Val::Bool(n >= t.start && n < t.end()))
        }),
        ("HasSecretValues", lua_get!(|s| object(s, 1)?.secret)),
    ];
    for &(name, f) in methods {
        table_set_rust_fn_static(s, id, name, f)?;
    }
    c_ns!(s, "C_DurationUtil", {
        "CreateDuration" => |s| push(s, Timing::default()),
        "GetCurrentTime" => sim_get!(clock.seconds()),
    })
}
fn reset(s: &mut LuaState, defaults: bool) -> LuaResult<u32> {
    if object(s, 1)?.secret && !table_security::can_access_secrets(s) {
        return Err(runtime_error("secret duration"));
    }
    let secret = !defaults && object(s, 1)?.secret;
    *object(s, 1)? = Timing {
        secret,
        ..Timing::default()
    };
    Ok(0)
}
