// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_curve_util.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn_static},
    lua_api::{methods::*, sim},
};
use lychee_lua_vm::{
    LuaResult, RustFn, Val, runtime_error, table_security,
    vm::{state::LuaState, value::Userdata},
};

#[derive(Clone, Copy)]
enum Sample {
    Number(f64),
    Color([f64; 4]),
}

impl Sample {
    fn interpolate(self, next: Self, t: f64) -> Self {
        match (self, next) {
            (Self::Number(a), Self::Number(b)) => Self::Number(a + (b - a) * t),
            (Self::Color(a), Self::Color(b)) => {
                Self::Color(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
            }
            _ => unreachable!("curve sample types match"),
        }
    }
    fn publish(self, state: &mut LuaState) -> LuaResult<Val> {
        match self {
            Self::Number(n) => Ok(Val::Num(n)),
            Self::Color(rgba) => super::color::make_color(state, rgba),
        }
    }
}
#[derive(Clone)]
struct Curve {
    id: u64,
    points: Vec<(f64, Sample)>,
    curve_type: i32,
    color: bool,
}
impl Curve {
    fn evaluate(&self, x: f64) -> LuaResult<Sample> {
        let Some(&(first, value)) = self.points.first() else {
            return Ok(if self.color {
                Sample::Color([0.; 4])
            } else {
                Sample::Number(0.)
            });
        };
        if self.points.len() == 1 {
            return Ok(value);
        }
        if self.color && x < first {
            return Err(runtime_error(
                "color curve lower extrapolation is not modeled",
            ));
        }
        if self.curve_type == 1 {
            let mut result = value;
            for &(point, sample) in self.points.iter().skip(1) {
                if x < point {
                    break;
                }
                result = sample;
            }
            return Ok(result);
        }
        if self.color && self.curve_type != 0 {
            return Err(runtime_error(
                "color curve interpolation type is not modeled",
            ));
        }
        for pair in self.points.windows(2) {
            let [(left, a), (right, b)] = [pair[0], pair[1]];
            if x <= right {
                return Ok(if right == left {
                    b
                } else {
                    a.interpolate(b, (x - left) / (right - left))
                });
            }
        }
        Ok(self.points.last().unwrap().1)
    }
}
fn metatable_key(color: bool) -> &'static str {
    if color { "curve.color" } else { "curve.number" }
}
fn create(state: &mut LuaState, mut curve: Curve) -> LuaResult<u32> {
    let id = registry_get(state, "curve.serial")
        .as_number()
        .unwrap_or(0.0)
        + 1.0;
    registry_set(state, "curve.serial", Val::Num(id));
    curve.id = id as u64;
    let Val::Table(mt) = registry_get(state, metatable_key(curve.color)) else {
        return Err(runtime_error("missing curve metatable"));
    };
    let mut object = Userdata::with_metatable(Box::new(curve), mt);
    let Val::Table(fields) = create_table(state) else {
        unreachable!()
    };
    object.set_env(Some(fields));
    let value = Val::Userdata(state.gc.alloc_userdata(object));
    value.into_stack(state)
}
fn curve(state: &mut LuaState) -> LuaResult<&mut Curve> {
    let Val::Userdata(id) = stack_val(state, 1) else {
        return Err(runtime_error("expected curve object"));
    };
    state
        .gc
        .userdata
        .get_mut(id)
        .and_then(|u| u.downcast_mut())
        .ok_or_else(|| runtime_error("expected curve object"))
}
fn read_color(state: &mut LuaState, value: Val) -> LuaResult<[f64; 4]> {
    let mut rgba = [0.; 4];
    for (i, key) in ["r", "g", "b", "a"].into_iter().enumerate() {
        rgba[i] = table_get_static(state, value, key)
            .as_number()
            .ok_or_else(|| runtime_error("expected RGBA channels"))?;
    }
    Ok(rgba)
}
fn add_point(state: &mut LuaState) -> LuaResult<u32> {
    let x = Option::<f64>::from_stack(state, 2)?.unwrap_or_default();
    if curve(state)?.color {
        let y = read_color(state, stack_val(state, 3))?;
        curve(state)?.points.push((x, Sample::Color(y)));
    } else {
        let y = Option::<f64>::from_stack(state, 3)?.unwrap_or_default();
        let points = &mut curve(state)?.points;
        let at = points.partition_point(|(p, _)| *p <= x);
        points.insert(at, (x, Sample::Number(y)));
    }
    Ok(0)
}
pub(crate) fn sample_observation(s: &mut LuaState, obj: Val, ratio: f64) -> LuaResult<Val> {
    let Val::Userdata(id) = obj else {
        return Err(runtime_error("expected a curve"));
    };
    let sample =
        s.gc.userdata
            .get(id)
            .and_then(|u| u.downcast_ref::<Curve>())
            .ok_or_else(|| runtime_error("expected a curve"))?
            .evaluate(ratio)?;
    sample.publish(s)
}
pub(super) fn is_curve_object(s: &LuaState, obj: Val, name: &str) -> bool {
    let Val::Userdata(id) = obj else { return false };
    s.gc.userdata
        .get(id)
        .and_then(|u| u.downcast_ref::<Curve>())
        .is_some_and(|curve| curve.color == (name == "LuaColorCurveObject"))
}
pub(super) fn numeric_sample(s: &LuaState, obj: Val, x: f64) -> LuaResult<f64> {
    let Val::Userdata(id) = obj else {
        return Err(runtime_error("expected a numeric curve"));
    };
    let curve =
        s.gc.userdata
            .get(id)
            .and_then(|u| u.downcast_ref::<Curve>())
            .filter(|c| !c.color)
            .ok_or_else(|| runtime_error("expected a numeric curve"))?;
    match curve.evaluate(x)? {
        Sample::Number(v) => Ok(v),
        _ => unreachable!(),
    }
}
fn evaluate(state: &mut LuaState) -> LuaResult<u32> {
    let x = stack_val(state, 2);
    let secret = table_security::is_secret_value(state, x);
    let plain = table_security::unwrap_secret(state, x)?
        .as_number()
        .unwrap_or(0.);
    let result = curve(state)?.evaluate(plain)?.publish(state)?;
    let value = if secret {
        table_security::wrap_secret(state, result)?
    } else {
        result
    };
    value.into_stack(state)
}
fn unpacked(state: &mut LuaState) -> LuaResult<u32> {
    let x = Option::<f64>::from_stack(state, 2)?.unwrap_or(0.);
    let Sample::Color([r, g, b, a]) = curve(state)?.evaluate(x)? else {
        return Err(runtime_error("expected color curve"));
    };
    (r, g, b, a).into_stack(state)
}
fn point(state: &mut LuaState, (x, y): (f64, Sample)) -> LuaResult<Val> {
    let value = y.publish(state)?;
    Ok(create_table_with_fields(
        state,
        &[("x", Val::Num(x)), ("y", value)],
    ))
}
fn get_point(state: &mut LuaState) -> LuaResult<u32> {
    let i = u32::from_stack(state, 2)?;
    let p = i
        .checked_sub(1)
        .and_then(|i| curve(state).ok()?.points.get(i as usize).copied());
    match p {
        Some(p) => point(state, p)?.into_stack(state),
        None => Val::Nil.into_stack(state),
    }
}
fn get_points(state: &mut LuaState) -> LuaResult<u32> {
    let points = curve(state)?.points.clone();
    let array = create_table(state);
    let Val::Table(t) = array else { unreachable!() };
    state.push(array);
    for (i, p) in points.into_iter().enumerate() {
        let v = point(state, p)?;
        table_set_num(state, t, (i + 1) as f64, v);
    }
    Ok(1)
}
fn set_points(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Table(rows) = stack_val(state, 2) else {
        return Err(runtime_error("expected curve points"));
    };
    let mut points = Vec::new();
    for i in 1.. {
        let p = table_get_num(state, rows, i as f64);
        if p.is_nil() {
            break;
        }
        let x = table_get_static(state, p, "x")
            .as_number()
            .ok_or_else(|| runtime_error("expected point.x"))?;
        let y = table_get_static(state, p, "y");
        points.push((x, Sample::Color(read_color(state, y)?)));
    }
    curve(state)?.points = points;
    Ok(0)
}
fn remove_point(state: &mut LuaState) -> LuaResult<u32> {
    let i = u32::from_stack(state, 2)?;
    let points = &mut curve(state)?.points;
    if i > 0 && i as usize <= points.len() {
        points.remove(i as usize - 1);
    }
    Ok(0)
}
fn fields(state: &LuaState) -> LuaResult<Val> {
    let Val::Userdata(id) = stack_val(state, 1) else {
        return Err(runtime_error("expected curve object"));
    };
    state
        .gc
        .userdata
        .get(id)
        .and_then(Userdata::env)
        .map(Val::Table)
        .ok_or_else(|| runtime_error("missing curve fields"))
}
fn index(state: &mut LuaState) -> LuaResult<u32> {
    let key = stack_val(state, 2);
    let color = curve(state)?.color;
    let mt = registry_get(state, metatable_key(color));
    let methods = table_get_static(state, mt, "methods");
    let value = state.gettable(methods, key)?;
    let value = if value.is_nil() {
        state.gettable(fields(state)?, key)?
    } else {
        value
    };
    value.into_stack(state)
}
fn new_index(state: &mut LuaState) -> LuaResult<u32> {
    let key = stack_val(state, 2);
    let color = curve(state)?.color;
    let mt = registry_get(state, metatable_key(color));
    let methods = table_get_static(state, mt, "methods");
    if !state.gettable(methods, key)?.is_nil() {
        return Err(runtime_error("read-only curve method"));
    }
    state.settable(fields(state)?, key, stack_val(state, 3))?;
    Ok(0)
}
fn select_color(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Bool(test) = stack_val(state, 1) else {
        return Err(runtime_error("boolean expected"));
    };
    let a = read_color(state, stack_val(state, 2))?;
    let b = read_color(state, stack_val(state, 3))?;
    super::color::make_color(state, if test { a } else { b })?.into_stack(state)
}
fn select_channel(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Bool(test) = stack_val(state, 1) else {
        return Err(runtime_error("boolean expected"));
    };
    let a = f64::from_stack(state, 2)?;
    let b = f64::from_stack(state, 3)?;
    (if test { a } else { b }).into_stack(state)
}
pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    for color in [false, true] {
        let val = create_table(state);
        let Val::Table(mt) = val else { unreachable!() };
        registry_set(state, metatable_key(color), val);
        let methods = create_table(state);
        let Val::Table(t) = methods else {
            unreachable!()
        };
        table_set_static(state, val, "methods", methods);
        table_set_static(state, val, "__metatable", Val::Bool(false));
        table_set_rust_fn_static(state, mt, "__tostring", |s| {
            let curve = curve(s)?;
            let prefix = if curve.color {
                "LuaColorCurveObject"
            } else {
                "LuaCurveObject"
            };
            let label = format!("{prefix}:{}", curve.id);
            label.into_stack(s)
        })?;
        table_set_rust_fn_static(state, mt, "__index", index)?;
        table_set_rust_fn_static(state, mt, "__newindex", new_index)?;
        let common: &[(&str, RustFn)] = &[
            ("AddPoint", add_point),
            ("Evaluate", evaluate),
            ("GetPointCount", |s| {
                let n = curve(s)?.points.len() as f64;
                n.into_stack(s)
            }),
            ("ClearPoints", |s| {
                curve(s)?.points.clear();
                Ok(0)
            }),
            ("GetType", |s| {
                let n = curve(s)?.curve_type;
                n.into_stack(s)
            }),
            ("SetType", |s| {
                let n = Option::<i32>::from_stack(s, 2)?.unwrap_or_default();
                curve(s)?.curve_type = n;
                Ok(0)
            }),
            ("Copy", |s| {
                let copy = curve(s)?.clone();
                create(s, copy)
            }),
        ];
        for &(name, func) in common {
            table_set_rust_fn_static(state, t, name, func)?;
        }
        if color {
            for (name, func) in [
                ("EvaluateUnpacked", unpacked as RustFn),
                ("GetPoint", get_point),
                ("GetPoints", get_points),
                ("SetPoints", set_points),
                ("RemovePoint", remove_point),
            ] {
                table_set_rust_fn_static(state, t, name, func)?;
            }
        }
    }
    super::register_namespace(
        state,
        "C_CurveUtil",
        &[
            ("CreateCurve", |s| {
                create(
                    s,
                    Curve {
                        id: 0,
                        points: vec![],
                        curve_type: 0,
                        color: false,
                    },
                )
            }),
            ("CreateColorCurve", |s| {
                create(
                    s,
                    Curve {
                        id: 0,
                        points: vec![],
                        curve_type: 0,
                        color: true,
                    },
                )
            }),
        ],
    )?;
    if sim(state)?.profile.caps.secret_values_12_0 {
        super::register_namespace(
            state,
            "C_CurveUtil",
            &[
                ("EvaluateColorFromBoolean", select_color),
                ("EvaluateColorValueFromBoolean", select_channel),
            ],
        )?;
    }
    Ok(())
}
