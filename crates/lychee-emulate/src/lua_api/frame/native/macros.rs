/// Each row names a Lua method, its native handler, and optionally the first
/// mainline interface version that exposes it.
macro_rules! reg_methods {
    ($($name:ident $(@ $version:literal)? => $handler:expr),* $(,)?) => {
        &[$((stringify!($name), $handler, reg_methods!(@min $($version)?))),*]
    };
    (@min) => { 0 };
    (@min $version:literal) => { $version };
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
    ($name:ident, |$state:ident| $arg:expr, |$frame:ident, $value:ident| $write:expr, $access:ident) => {
        pub(super) fn $name($state: &mut LuaState) -> LuaResult<u32> {
            let id = frame_id_from_stack($state, 1)?;
            let $value = $arg;
            if let Some($frame) = borrow_state_mut($state)?.widgets.$access(id) {
                $write;
            }
            Ok(0)
        }
    };
}

macro_rules! frame_visual_set {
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
