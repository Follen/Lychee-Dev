use std::{env, error::Error, fs, path::PathBuf};

use lychee_lua_vm::{compiler::compile, vm::dump::dump};

fn main() -> Result<(), Box<dyn Error>> {
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    for (path, name) in [
        ("compat/offline", "=(string)"),
        ("compat/enums", "=(string)"),
        ("lua_api/globals", "@engine/globals.lua"),
        ("lua_api/stub_api", "@engine/stub_api.lua"),
        ("lua_api/frame/frame", "@engine/frame.lua"),
    ] {
        let source = format!("src/{path}.lua");
        println!("cargo:rerun-if-changed={source}");
        let proto = compile(&fs::read(source)?, name)?;
        let filename = path.rsplit('/').next().unwrap_or(path);
        fs::write(
            output.join(format!("{filename}.luac")),
            dump(&proto, None, false),
        )?;
    }
    Ok(())
}
