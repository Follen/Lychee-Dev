use std::io::{Read, Write};
use std::process::{Command, Stdio};

use lychee_lua_vm::{Lua, LuaApiMut, LuaResult};

const OUTPUT_START: &str = "@@lua-chunk-stdout@@\n";

// Lua's print and C stdio share the process streams. Run each chunk in a
// child so parallel tests can observe its real output and exit status.
pub fn run_chunk(code: &str) -> (String, String, i32) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "chunk::evaluate", "--nocapture"])
        .env("LYCHEE_LUA_TEST_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(code.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&result.stderr).replace("\r\n", "\n");
    let (_, output) = stdout
        .split_once(OUTPUT_START)
        .unwrap_or_else(|| panic!("Lua test subprocess did not start: {stderr}"));
    (
        output.to_owned(),
        stderr,
        result.status.code().unwrap_or(-1),
    )
}

#[test]
#[ignore = "entry point for run_chunk subprocesses"]
fn evaluate() {
    if std::env::var_os("LYCHEE_LUA_TEST_CHILD").is_none() {
        return;
    }
    print!("{OUTPUT_START}");
    std::io::stdout().flush().unwrap();
    let mut source = Vec::new();
    std::io::stdin().read_to_end(&mut source).unwrap();
    let result = (|| -> LuaResult<()> {
        let mut lua = Lua::new()?;
        lua.state_mut().set_named_nil_global_calls(true);
        let function = lua.load_bytes(&source, "=(command line)")?;
        lua.call_function_traced(&function, &[])?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("lua: {error}");
        std::process::exit(1);
    }
    std::process::exit(0);
}
