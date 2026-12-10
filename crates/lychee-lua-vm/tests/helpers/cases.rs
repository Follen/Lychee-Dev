/// Define one independently runnable test per row of arguments to a shared check.
macro_rules! test_cases {
    ($check:ident; $($name:ident => $($arg:expr),+;)+) => {
        $(
            #[test]
            fn $name() {
                $check($($arg),+);
            }
        )+
    };
}
