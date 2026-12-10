/// Each row names a Lua method, its native handler, and optionally the first
/// mainline interface version that exposes it.
macro_rules! reg_methods {
    ($($name:ident $(@ $version:literal)? => $handler:expr),* $(,)?) => {
        &[$((stringify!($name), $handler, reg_methods!(@min $($version)?))),*]
    };
    (@min) => { 0 };
    (@min $version:literal) => { $version };
}

// Inline readers in the method registry use the same access checks as named getters.
macro_rules! frame_value {
    ($check:expr, $read:expr) => {
        |state| read_frame_checked(state, $check, $read)?.into_stack(state)
    };
    ($read:expr) => {
        |state| read_frame(state, $read)?.into_stack(state)
    };
}

macro_rules! frame_get {
    ($name:ident, $read:expr) => {
        pub(super) fn $name(state: &mut LuaState) -> LuaResult<u32> {
            read_frame(state, $read)?.into_stack(state)
        }
    };
}

// Validate the receiver before decoding arguments, then mark the appropriate
// widget epoch using the same registry operation as a hand-written setter.
macro_rules! frame_set {
    ($name:ident, |$state:ident| $arg:expr, |$frame:ident, $value:ident| $write:expr, $access:ident $(, $protected:literal)?) => {
        pub(super) fn $name($state: &mut LuaState) -> LuaResult<u32> {
            let id = frame_id_from_stack($state, 1)?;
            let $value = $arg;
            $(if !can_change_protected_state_for($state, id) {
                emit_addon_action_blocked($state, id, $protected);
                return Ok(0);
            })?
            if let Some($frame) = borrow_state_mut($state)?.widgets.$access(id) {
                $write;
            }
            Ok(0)
        }
    };
}

macro_rules! frame_visual_set {
    (|$state:ident| $arg:expr; $($name:ident => |$frame:ident, $value:ident| $write:expr;)+) => {$(
        frame_set!($name, |$state| $arg, |$frame, $value| $write, get_mut_visual);
    )+};
    ($name:ident, |$state:ident| $arg:expr, |$frame:ident, $value:ident| $write:expr) => {
        frame_set!(
            $name,
            |$state| $arg,
            |$frame, $value| $write,
            get_mut_visual
        );
    };
}

macro_rules! frame_prop {
    ($field:ident, $get:ident, $set:ident, |$state:ident| $arg:expr) => {
        frame_get!($get, |frame| frame.$field);
        frame_visual_set!($set, |$state| $arg, |frame, value| frame.$field = value);
    };
}

macro_rules! frame_bool_prop {
    ($field:ident, $get:ident, $set:ident) => {
        frame_prop!($field, $get, $set, |state| strict_bool_arg(state, 2));
    };
}

macro_rules! frame_properties {
    (|$state:ident| $arg:expr; $($field:ident => $get:ident, $set:ident;)+) => {$(
        frame_prop!($field, $get, $set, |$state| $arg);
    )+};
}

// Field assignments with a shared argument decoder and epoch policy.
macro_rules! frame_writes {
    ($access:ident, |$state:ident| $read:expr; $($name:ident $( @ $protected:literal)? => $($field:ident).+;)+) => {$(
        frame_set!($name, |$state| $read, |frame, value| frame.$($field).+ = value, $access $(, $protected)?);
    )+};
}
