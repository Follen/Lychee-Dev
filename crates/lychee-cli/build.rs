fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Full FrameXML startup nests native widget constructors and Lua callbacks on the owner thread.
    if std::env::var_os("CARGO_FEATURE_EMULATE").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=lycheedev=/STACK:8388608");
    }
}
