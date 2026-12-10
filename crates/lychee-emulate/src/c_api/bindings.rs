//! Common adapter shapes at the Lua stack boundary.

use lychee_lua_vm::{Val, vm::state::LuaState};

/// A single Lua value. In particular, an absent optional value occupies one slot.
pub(super) trait LuaValue {
    fn lua_value(self, state: &mut LuaState) -> Val;
}

impl LuaValue for Val {
    fn lua_value(self, _: &mut LuaState) -> Val {
        self
    }
}

impl LuaValue for bool {
    fn lua_value(self, _: &mut LuaState) -> Val {
        Val::Bool(self)
    }
}

macro_rules! lua_numbers {
    ($($ty:ty),+ $(,)?) => {$(
        impl LuaValue for $ty {
            fn lua_value(self, _: &mut LuaState) -> Val { Val::Num(self as f64) }
        }
    )+};
}
lua_numbers!(i8, u8, i16, u16, i32, u32, i64, u64, isize, usize, f32, f64);

impl LuaValue for &str {
    fn lua_value(self, state: &mut LuaState) -> Val {
        crate::lua_api::methods::create_string(state, self)
    }
}

impl LuaValue for &String {
    fn lua_value(self, state: &mut LuaState) -> Val {
        self.as_str().lua_value(state)
    }
}

impl LuaValue for String {
    fn lua_value(self, state: &mut LuaState) -> Val {
        self.as_str().lua_value(state)
    }
}

impl<T: LuaValue> LuaValue for Option<T> {
    fn lua_value(self, state: &mut LuaState) -> Val {
        self.map_or(Val::Nil, |value| value.lua_value(state))
    }
}
macro_rules! c_methods {
    ($($name:literal => $method:expr),* $(,)?) => {
        &[$(($name, $method as lychee_lua_vm::RustFn)),*]
    };
}

// All namespaces use the same binding path, including the profile-aware stub registry.
macro_rules! c_ns {
    ($state:expr, $namespace:literal, { $($name:literal => $method:expr),* $(,)? }) => {
        $crate::c_api::register_namespace($state, $namespace, c_methods!($($name => $method),*))
    };
}

macro_rules! c_ns_fns {
    ($install:ident, $namespace:literal, when |$family:ident| $available:expr;
        $($name:literal => $method:expr),* $(,)?) => {
        pub(super) fn $install(state: &mut lychee_lua_vm::vm::state::LuaState) -> lychee_lua_vm::LuaResult<()> {
            let $family = $crate::c_api::source_family(state)?;
            if $available {
                c_ns!(state, $namespace, { $($name => $method),* })?;
            }
            Ok(())
        }
    };
    ($install:ident, $namespace:literal; $($name:literal => $method:expr),* $(,)?) => {
        pub(super) fn $install(state: &mut lychee_lua_vm::vm::state::LuaState) -> lychee_lua_vm::LuaResult<()> {
            c_ns!(state, $namespace, { $($name => $method),* })
        }
    };
}

macro_rules! install_all {
    ($state:ident; $($install:path),+ $(,)?) => {
        $($install($state)?;)+
    };
}

/// Declare exceptional simulator defaults beside their model fields.
macro_rules! model_defaults {
    ($(#[$attr:meta])* $vis:vis struct $model:ident {
        $($(#[$field_attr:meta])* $access:vis $field:ident: $ty:ty $(= $initial:expr)?),* $(,)?
    }) => {
        $(#[$attr])*
        $vis struct $model {
            $($(#[$field_attr])* $access $field: $ty),*
        }
        impl Default for $model {
            fn default() -> Self {
                Self { $($field: model_defaults!(@value $($initial)?)),* }
            }
        }
    };
    (@value $initial:expr) => { $initial };
    (@value) => { Default::default() };
}

// Keep the simulator's dynamic borrow while exposing only the selected family model.
macro_rules! gameplay_view {
    ($read:ident $(, $write:ident)? : $model:ty => $($field:ident).+) => {
        fn $read(state: &lychee_lua_vm::vm::state::LuaState) -> lychee_lua_vm::LuaResult<std::cell::Ref<'_, $model>> {
            Ok(std::cell::Ref::map($crate::lua_api::sim(state)?, |host| &host.gameplay.$($field).+))
        }
        gameplay_view!(@write [$($write)?] $model => $($field).+);
    };
    (@write [] $model:ty => $($field:ident).+) => {};
    (@write [$write:ident] $model:ty => $($field:ident).+) => {
        fn $write(state: &lychee_lua_vm::vm::state::LuaState) -> lychee_lua_vm::LuaResult<std::cell::RefMut<'_, $model>> {
            Ok(std::cell::RefMut::map($crate::lua_api::sim_mut(state)?, |host| &mut host.gameplay.$($field).+))
        }
    };
}

macro_rules! lua_args {
    ($state:ident;) => {};
    ($state:ident; $($arg:ident : $ty:ty),+) => {
        let mut index = 1;
        $crate::__lua_bridge_extract_args!($state, index, $($arg : $ty),+);
        let _ = index;
    };
}

// The host borrow ends before a string, tuple, or option is pushed to the VM.
macro_rules! sim_get {
    ($root:ident . $($field:tt)+) => {
        sim_get!(|host| host.$root.$($field)+)
    };
    (|$host:ident $(, $arg:ident : $ty:ty)*| $value:expr $(,)?) => {
        |state| {
            lua_args!(state; $($arg : $ty),*);
            let result = {
                let $host = $crate::lua_api::sim(state)?;
                $value
            };
            $crate::bridge::IntoStack::into_stack(result, state)
        }
    };
}

macro_rules! sim_set {
    ($ty:ty => $($field:ident).+) => {
        sim_set!(|host, value: $ty| host.$($field).+ = value)
    };
    (|$host:ident $(, $arg:ident : $ty:ty)*| $action:expr) => {
        sim_edit!(|$host $(, $arg : $ty)*| { $action; })
    };
}

macro_rules! sim_edit {
    (|$host:ident $(, $arg:ident : $ty:ty)*| $action:expr) => {
        |state| {
            lua_args!(state; $($arg : $ty),*);
            let result = {
                let mut $host = $crate::lua_api::sim_mut(state)?;
                $action
            };
            $crate::bridge::IntoStack::into_stack(result, state)
        }
    };
}

// Snapshot before allocating a Lua result so a serializer can call back into the VM.
macro_rules! sim_lookup {
    ($key:ty => $($field:ident).+) => {
        |state| {
            lua_args!(state; key: $key);
            let row = $crate::lua_api::sim(state)?.gameplay.$($field).+.get(&key).cloned();
            lua_values!(state, row.as_ref())
        }
    };
}

// Evaluate and push each result in order; later expressions may inspect the Lua stack.
macro_rules! lua_values {
    (|$state:ident $(, $arg:ident : $ty:ty)*| $($value:expr),+ $(,)?) => {
        |$state| {
            lua_args!($state; $($arg : $ty),*);
            lua_values!($state, $($value),+)
        }
    };
    ($state:ident, $($value:expr),+ $(,)?) => {
        Ok(lua_push_values!($state, $($value),+))
    };
}

macro_rules! lua_push_values {
    ($state:ident, $($value:expr),+ $(,)?) => {{
        let mut count = 0;
        $(
            let value = $value;
            let value = $crate::c_api::bindings::LuaValue::lua_value(value, $state);
            $state.push(value);
            count += 1;
        )+
        count
    }};
}

macro_rules! some_or_return {
    ($value:expr, $missing:expr $(,)?) => {{
        let Some(value) = $value else { return $missing };
        value
    }};
}

macro_rules! lua_obj {
    ($state:ident, { $($key:literal => $value:expr),* $(,)? }) => {{
        let table = $crate::lua_api::methods::create_table($state);
        lua_fields!($state, table, { $($key => $value),* });
        table
    }};
}

// Materialize fields before allocating the pre-sized table, as create_table_with_fields does.
macro_rules! lua_record {
    ($state:ident, { $($key:literal => $value:expr),* $(,)? }) => {{
        let fields = [$(($key, $crate::c_api::bindings::LuaValue::lua_value($value, $state))),*];
        $crate::lua_api::methods::create_table_with_fields($state, &fields)
    }};
}

macro_rules! lua_get {
    (|$state:ident $(, $arg:ident : $ty:ty)*| $value:expr $(,)?) => {
        |$state| {
            lua_args!($state; $($arg : $ty),*);
            let value = $value;
            $crate::bridge::IntoStack::into_stack(value, $state)
        }
    };
}

macro_rules! lua_action {
    (|$state:ident $(, $arg:ident : $ty:ty)*| $action:expr $(,)?) => {
        |$state| {
            lua_args!($state; $($arg : $ty),*);
            $action;
            Ok(0)
        }
    };
}

macro_rules! lua_fields {
    ($state:ident, $table:ident, $fields:tt) => {
        lua_fields!($state, $table, table_set_static; $fields)
    };
    ($state:ident, $table:ident, $setter:ident; { $($key:literal => $value:expr),* $(,)? }) => {{
        $(
            let value = $value;
            let value = $crate::c_api::bindings::LuaValue::lua_value(value, $state);
            $crate::lua_api::methods::$setter($state, $table, $key, value);
        )*
    }};
    ($state:ident, $table:ident, optional $setter:ident; { $($key:literal => $value:expr),* $(,)? }) => {{
        $(
            if let Some(value) = $value {
                let value = $crate::c_api::bindings::LuaValue::lua_value(value, $state);
                $crate::lua_api::methods::$setter($state, $table, $key, value);
            }
        )*
    }};
}

// All WoW array-shaped return tables use one-based integer keys.
macro_rules! lua_array {
    ($state:ident, $item:pat in $items:expr => $value:expr $(,)?) => {{
        let array = $crate::lua_api::methods::create_table($state);
        lua_fill_array!($state, array, $item in $items => $value);
        array
    }};
    ($state:ident, capacity $capacity:expr; $item:pat in $items:expr => $value:expr $(,)?) => {{
        let array = $crate::lua_api::methods::create_table_with_capacity($state, $capacity);
        lua_fill_array!($state, array, $item in $items => $value);
        array
    }};
}

macro_rules! lua_fill_array {
    ($state:ident, $array:ident, $item:pat in $items:expr => $value:expr $(,)?) => {
        for (index, $item) in ($items).into_iter().enumerate() {
            let value = $value;
            let value = $crate::c_api::bindings::LuaValue::lua_value(value, $state);
            $crate::c_api::set_table_array($state, $array, index as i64 + 1, value);
        }
    };
}

macro_rules! lua_call {
    (|$state:ident $(, $arg:ident : $ty:ty)*| $call:expr $(,)?) => {
        |$state| {
            lua_args!($state; $($arg : $ty),*);
            $call
        }
    };
}

macro_rules! sim_noop {
    () => {
        |_| Ok(0)
    };
}

macro_rules! sim_empty_table {
    () => {
        |state| lua_values!(state, $crate::lua_api::methods::create_table(state))
    };
}

macro_rules! sim_const {
    ($value:expr) => {
        |state| $crate::bridge::IntoStack::into_stack($value, state)
    };
}
