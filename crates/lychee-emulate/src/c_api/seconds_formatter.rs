use crate::{
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::{methods::*, sim},
    ports::{DurationPart, Unit, Whitespace, Width},
};
use lychee_lua_vm::{
    LuaResult, RustFn, Val, runtime_error, table_security,
    vm::{state::LuaState, value::Userdata},
};

struct Formatter;
const DEFAULTS: &[(&str, Val)] = &[
    ("MinInterval", Val::Num(0.0)),
    ("MaxInterval", Val::Num(3.0)),
    ("DesiredUnitCount", Val::Num(1.0)),
    ("Rounding", Val::Num(1.0)),
    ("DefaultAbbreviation", Val::Num(0.0)),
    ("StripIntervalWhitespace", Val::Num(0.0)),
    ("MillisecondsThreshold", Val::Num(0.0)),
    ("ApproximationSeconds", Val::Num(0.0)),
    ("CanRoundUpIntervals", Val::Bool(true)),
    ("CanRoundUpLastUnit", Val::Bool(true)),
    ("ConvertToLower", Val::Bool(false)),
];
fn reset_fields(s: &mut LuaState, env: Val) {
    for &(key, val) in DEFAULTS {
        table_set(s, env, key, val);
    }
    for key in [
        "MinIntervalCurve",
        "MaxIntervalCurve",
        "DesiredUnitCountCurve",
    ] {
        table_set(s, env, key, Val::Nil);
    }
}
fn fields(s: &LuaState) -> LuaResult<Val> {
    let Val::Userdata(id) = stack_val(s, 1) else {
        return Err(runtime_error("expected SecondsFormatter"));
    };
    let env =
        s.gc.userdata
            .get(id)
            .filter(|u| u.downcast_ref::<Formatter>().is_some())
            .and_then(|u| u.env());
    env.map(Val::Table)
        .ok_or_else(|| runtime_error("expected SecondsFormatter"))
}
fn get(s: &mut LuaState, key: &str) -> LuaResult<u32> {
    let env = fields(s)?;
    if !table_get(s, env, &format!("{key}Curve")).is_nil() {
        return Val::Nil.into_stack(s);
    }
    table_get(s, env, key).into_stack(s)
}
fn set_num(s: &mut LuaState, key: &str, min: f64, max: f64, integer: bool) -> LuaResult<u32> {
    let env = fields(s)?;
    let n = f64::from_stack(s, 2)?;
    if !n.is_finite() || n < min || n > max || integer && n.fract() != 0. {
        return Err(runtime_error(format!("invalid {key}")));
    }
    table_set(s, env, key, Val::Num(n));
    table_set(s, env, &format!("{key}Curve"), Val::Nil);
    Ok(0)
}
fn set_bool(s: &mut LuaState, key: &str) -> LuaResult<u32> {
    let env = fields(s)?;
    let value = stack_val(s, 2);
    if !matches!(value, Val::Bool(_)) {
        return Err(runtime_error(format!("{key} expects a boolean")));
    }
    table_set(s, env, key, value);
    Ok(0)
}
fn set_curve(s: &mut LuaState, key: &str) -> LuaResult<u32> {
    let env = fields(s)?;
    let curve = stack_val(s, 2);
    if !curve.is_nil() {
        super::curve::numeric_sample(s, curve, 0.)?;
    }
    table_set(s, env, &format!("{key}Curve"), curve);
    Ok(0)
}
fn setting(s: &mut LuaState, env: Val, key: &str, sec: f64) -> LuaResult<f64> {
    let curve = table_get(s, env, &format!("{key}Curve"));
    if curve.is_nil() {
        table_get(s, env, key)
            .as_number()
            .ok_or_else(|| runtime_error("missing SecondsFormatter configuration"))
    } else {
        super::curve::numeric_sample(s, curve, sec)
    }
}
fn input(s: &LuaState) -> LuaResult<(f64, bool)> {
    let input = stack_val(s, 2);
    let n = table_security::unwrap_secret(s, input)?
        .as_number()
        .filter(|v| v.is_finite())
        .ok_or_else(|| runtime_error("expected finite seconds"))?;
    Ok((n, table_security::is_secret_value(s, input)))
}
fn publish(s: &mut LuaState, value: Val, secret: bool) -> LuaResult<u32> {
    let value = if secret {
        table_security::wrap_secret(s, value)?
    } else {
        value
    };
    value.into_stack(s)
}
fn evaluate(s: &mut LuaState, key: &str) -> LuaResult<u32> {
    let env = fields(s)?;
    let (n, secret) = input(s)?;
    let value = setting(s, env, key, n)?;
    publish(s, Val::Num(value), secret)
}
fn format_seconds(s: &mut LuaState, zero: bool) -> LuaResult<u32> {
    let env = fields(s)?;
    let (value, secret) = if zero { (0., false) } else { input(s)? };
    let approx = setting(s, env, "ApproximationSeconds", value)?;
    let (prefix, sec) = if value > 0. && value < approx {
        ("< ", approx)
    } else if value < 0. {
        ("-", value.abs())
    } else {
        ("", value)
    };
    let intervals = [1., 60., 3600., 86400.];
    let interval = |n: f64| -> LuaResult<usize> {
        if (0.0..=3.0).contains(&n) && n.fract() == 0. {
            Ok(n as usize)
        } else {
            Err(runtime_error("invalid interval curve result"))
        }
    };
    let min = interval(setting(s, env, "MinInterval", sec)?)?;
    let max = interval(setting(s, env, "MaxInterval", sec)?)?.max(min);
    let count = setting(s, env, "DesiredUnitCount", sec)?;
    if count < 1. || count.fract() != 0. {
        return Err(runtime_error("invalid unit count"));
    }
    let first = |n: f64| {
        (min..=max)
            .rev()
            .find(|&i| n >= intervals[i])
            .unwrap_or(min)
    };
    let last = |i: usize| {
        i.saturating_sub((count as usize).saturating_sub(1))
            .max(min)
    };
    let digits = if sec > 0. && sec < setting(s, env, "MillisecondsThreshold", sec)? {
        3
    } else {
        0
    };
    let quantum = intervals[last(first(sec))] / 10f64.powi(digits);
    let rounded = if setting(s, env, "Rounding", sec)? == 0.
        && table_get(s, env, "CanRoundUpLastUnit") == Val::Bool(true)
    {
        (sec / quantum).ceil() * quantum
    } else {
        (sec / quantum).floor() * quantum
    };
    let first = if table_get(s, env, "CanRoundUpIntervals") == Val::Bool(true) {
        first(rounded)
    } else {
        first(sec)
    };
    let mut remaining = rounded;
    let mut parts = Vec::new();
    for i in (last(first)..=first).rev() {
        let final_part = i == last(first);
        let x = if final_part {
            remaining / intervals[i]
        } else {
            (remaining / intervals[i]).floor()
        };
        parts.push(DurationPart {
            unit: [Unit::Second, Unit::Minute, Unit::Hour, Unit::Day][i],
            value: x,
            fraction_digits: if final_part { digits as u8 } else { 0 },
        });
        remaining -= x * intervals[i];
    }
    let width = Option::<u32>::from_stack(s, if zero { 2 } else { 3 })?.unwrap_or(setting(
        s,
        env,
        "DefaultAbbreviation",
        sec,
    )? as u32);
    let width = match width {
        0 => Width::Wide,
        1 => Width::Short,
        2 => Width::Narrow,
        _ => return Err(runtime_error("invalid abbreviation")),
    };
    let whitespace = match setting(s, env, "StripIntervalWhitespace", sec)? as u8 {
        1 => Whitespace::Locale,
        2 => Whitespace::Strip,
        _ => Whitespace::Keep,
    };
    let mut out = {
        let g = sim(s)?;
        g.intl_provider
            .format_duration_units(&g.profile.locale, &parts, width, whitespace)
            .ok_or_else(|| runtime_error("duration formatting unavailable"))?
    };
    if table_get(s, env, "ConvertToLower") == Val::Bool(true) {
        out = out.to_lowercase();
    }
    let result = create_string(s, &format!("{prefix}{out}"));
    publish(s, result, secret)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    if !sim(s)?.profile.source_family.is_mainline_family() {
        return Ok(());
    }
    let mt = lychee_lua_vm::stdlib::new_metatable(s, "SecondsFormatter")?;
    table_set_static(s, Val::Table(mt), "__index", Val::Table(mt));
    table_set_static(s, Val::Table(mt), "__metatable", Val::Bool(false));
    let methods: &[(&str, RustFn)] = &[
        ("SetMinInterval", |s| {
            set_num(s, "MinInterval", 0., 3., true)
        }),
        ("GetMinInterval", |s| get(s, "MinInterval")),
        ("SetMaxInterval", |s| {
            set_num(s, "MaxInterval", 0., 3., true)
        }),
        ("GetMaxInterval", |s| get(s, "MaxInterval")),
        ("SetDesiredUnitCount", |s| {
            set_num(s, "DesiredUnitCount", 1., 4., true)
        }),
        ("GetDesiredUnitCount", |s| get(s, "DesiredUnitCount")),
        ("SetRounding", |s| set_num(s, "Rounding", 0., 1., true)),
        ("GetRounding", |s| get(s, "Rounding")),
        ("SetDefaultAbbreviation", |s| {
            set_num(s, "DefaultAbbreviation", 0., 2., true)
        }),
        ("GetDefaultAbbreviation", |s| get(s, "DefaultAbbreviation")),
        ("SetStripIntervalWhitespace", |s| {
            set_num(s, "StripIntervalWhitespace", 0., 2., true)
        }),
        ("GetStripIntervalWhitespace", |s| {
            get(s, "StripIntervalWhitespace")
        }),
        ("SetMillisecondsThreshold", |s| {
            set_num(s, "MillisecondsThreshold", 0., f64::MAX, false)
        }),
        ("GetMillisecondsThreshold", |s| {
            get(s, "MillisecondsThreshold")
        }),
        ("SetApproximationSeconds", |s| {
            set_num(s, "ApproximationSeconds", 0., f64::MAX, false)
        }),
        ("GetApproximationSeconds", |s| {
            get(s, "ApproximationSeconds")
        }),
        ("SetCanRoundUpIntervals", |s| {
            set_bool(s, "CanRoundUpIntervals")
        }),
        ("CanRoundUpIntervals", |s| get(s, "CanRoundUpIntervals")),
        ("SetCanRoundUpLastUnit", |s| {
            set_bool(s, "CanRoundUpLastUnit")
        }),
        ("CanRoundUpLastUnit", |s| get(s, "CanRoundUpLastUnit")),
        ("SetConvertToLower", |s| set_bool(s, "ConvertToLower")),
        ("GetConvertToLower", |s| get(s, "ConvertToLower")),
        ("SetMinIntervalCurve", |s| set_curve(s, "MinInterval")),
        ("GetMinIntervalCurve", |s| get(s, "MinIntervalCurve")),
        ("EvaluateMinInterval", |s| evaluate(s, "MinInterval")),
        ("SetMaxIntervalCurve", |s| set_curve(s, "MaxInterval")),
        ("GetMaxIntervalCurve", |s| get(s, "MaxIntervalCurve")),
        ("EvaluateMaxInterval", |s| evaluate(s, "MaxInterval")),
        ("SetDesiredUnitCountCurve", |s| {
            set_curve(s, "DesiredUnitCount")
        }),
        ("GetDesiredUnitCountCurve", |s| {
            get(s, "DesiredUnitCountCurve")
        }),
        ("EvaluateDesiredUnitCount", |s| {
            evaluate(s, "DesiredUnitCount")
        }),
        ("Reset", |s| {
            let env = fields(s)?;
            reset_fields(s, env);
            Ok(0)
        }),
        ("CanApproximate", |s| {
            let env = fields(s)?;
            let (n, secret) = input(s)?;
            let b = n > 0. && n < setting(s, env, "ApproximationSeconds", n)?;
            publish(s, Val::Bool(b), secret)
        }),
        ("Format", |s| format_seconds(s, false)),
        ("FormatNumber", |s| format_seconds(s, false)),
        ("FormatZero", |s| format_seconds(s, true)),
    ];
    for &(key, f) in methods {
        table_set_rust_fn_static(s, mt, key, f)?;
    }
    super::register_namespace(
        s,
        "C_StringUtil",
        &[("CreateSecondsFormatter", |s| {
            let mt = lychee_lua_vm::stdlib::new_metatable(s, "SecondsFormatter")?;
            let mut value = Userdata::with_metatable(Box::new(Formatter), mt);
            let Val::Table(env) = create_table(s) else {
                unreachable!()
            };
            value.set_env(Some(env));
            let handle = Val::Userdata(s.gc.alloc_userdata(value));
            s.push(handle);
            reset_fields(s, Val::Table(env));
            Ok(1)
        })],
    )
}
