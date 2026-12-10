// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-lua-bridge/src/into_stack.rs, GPL-3.0-only).
//! [`IntoStack`] trait and implementations for pushing typed values
//! onto the rilua call stack.

use lychee_lua_vm::LuaResult;
use lychee_lua_vm::Val;
use lychee_lua_vm::vm::state::LuaState;

/// Push a typed Rust value onto the rilua stack.
///
/// Returns the number of `Val`s pushed (0 or more). Pushing multiple values
/// is only meaningful for tuple impls that need to return several Lua values
/// from a single `RustFn`.
///
/// The `state.push()` method handles stack growth; callers do not need to
/// call `ensure_stack` manually.
pub trait IntoStack {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32>;
}

impl IntoStack for Val {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        state.push(self);
        Ok(1)
    }
}

impl IntoStack for () {
    /// Pushes nothing; returns 0.
    fn into_stack(self, _state: &mut LuaState) -> LuaResult<u32> {
        Ok(0)
    }
}

impl IntoStack for bool {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        state.push(Val::Bool(self));
        Ok(1)
    }
}

impl IntoStack for f32 {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        f64::from(self).into_stack(state)
    }
}

impl IntoStack for f64 {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        state.push(Val::Num(self));
        Ok(1)
    }
}

fn push_number(state: &mut LuaState, value: f64) -> LuaResult<u32> {
    state.push(Val::Num(value));
    Ok(1)
}

macro_rules! impl_into_stack_int {
    ($($ty:ty),*) => {$(
        impl IntoStack for $ty {
            fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
                push_number(state, self as f64)
            }
        }
    )*};
}

impl_into_stack_int!(i32, i64, u32, u64);

impl IntoStack for String {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        let str_ref = state.gc.intern_string(self.as_bytes());
        state.push(Val::Str(str_ref));
        Ok(1)
    }
}

impl IntoStack for &str {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        let str_ref = state.gc.intern_string(self.as_bytes());
        state.push(Val::Str(str_ref));
        Ok(1)
    }
}

impl<T: IntoStack> IntoStack for Option<T> {
    /// Pushes nil for `None`; pushes `T` for `Some(T)`.
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        match self {
            None => {
                state.push(Val::Nil);
                Ok(1)
            }
            Some(v) => v.into_stack(state),
        }
    }
}

impl IntoStack for crate::widget::Color {
    fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
        (self.r, self.g, self.b, self.a).into_stack(state)
    }
}

macro_rules! tuple_into_stack {
    ($($ty:ident: $index:tt),+) => {
        impl<$($ty: IntoStack),+> IntoStack for ($($ty,)+) {
            fn into_stack(self, state: &mut LuaState) -> LuaResult<u32> {
                Ok(0 $(+ self.$index.into_stack(state)?)+)
            }
        }
    };
}

tuple_into_stack!(A: 0);
tuple_into_stack!(A: 0, B: 1);
tuple_into_stack!(A: 0, B: 1, C: 2);
tuple_into_stack!(A: 0, B: 1, C: 2, D: 3);
