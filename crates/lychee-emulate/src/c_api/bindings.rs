//! Common adapter shapes at the Lua stack boundary.

// All namespaces use the same binding path, including the profile-aware stub registry.
macro_rules! c_ns {
    ($state:expr, $namespace:literal, { $($name:literal => $method:expr),* $(,)? }) => {
        $crate::c_api::register_namespace($state, $namespace, &[$(($name, $method)),*])
    };
}

macro_rules! c_ns_fns {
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
    (|$host:ident $(, $arg:ident : $ty:ty)*| $action:expr) => {
        |state| {
            lua_args!(state; $($arg : $ty),*);
            let mut $host = $crate::lua_api::sim_mut(state)?;
            $action;
            Ok(0)
        }
    };
}

// Evaluate and push each result in order; later expressions may inspect the Lua stack.
macro_rules! lua_values {
    ($state:ident, $($value:expr),+ $(,)?) => {{
        let mut count = 0;
        $(
            let value = $value;
            $state.push(value);
            count += 1;
        )+
        Ok(count)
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
    ($state:ident, $table:ident, { $($key:literal => $value:expr),* $(,)? }) => {{
        $(
            let value = $value;
            $crate::lua_api::methods::table_set_static($state, $table, $key, value);
        )*
    }};
}

// All WoW array-shaped return tables use one-based integer keys.
macro_rules! lua_array {
    ($state:ident, $item:pat in $items:expr => $value:expr $(,)?) => {{
        let array = $crate::lua_api::methods::create_table($state);
        for (index, $item) in ($items).into_iter().enumerate() {
            let value = $value;
            $crate::c_api::set_table_array($state, array, index as i64 + 1, value);
        }
        array
    }};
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
