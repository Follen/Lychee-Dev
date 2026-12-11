use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use lychee_lua_vm::table_security::{register_table_security, revoke_secret_access};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{CancelHandle, Lua, LuaApiMut, LuaError, LuaResult, Val, runtime_error};

#[test]
fn cancelling_a_running_vm_leaves_another_thread_free_to_execute() {
    struct Rendezvous {
        handle: CancelHandle,
        ready: mpsc::Sender<CancelHandle>,
        resume: mpsc::Receiver<()>,
    }

    let (ready, started) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let worker = thread::spawn(move || {
        let mut lua = Lua::new().unwrap();
        let handle = lua.cancel_handle();
        lua.state_mut().set_app_data(Rendezvous {
            handle,
            ready,
            resume: paused,
        });
        lua.register_function("first_iteration", |state| {
            let sync = state.app_data::<Rendezvous>().unwrap();
            sync.ready.send(sync.handle.clone()).unwrap();
            sync.resume.recv().unwrap();
            Ok(0)
        })
        .unwrap();
        // A broken interrupt must fail the assertion without hanging the test.
        lua.set_instruction_budget(Some(100_000));
        let error = lua.exec("local first = true; while true do if first then first_iteration(); first = false end end").unwrap_err();
        assert!(matches!(error, LuaError::Runtime(e) if e.message.contains("interrupted!")));
        lua.clear_interrupt();
        lua.exec("assert(2 + 2 == 4)").unwrap();
    });

    let mut other = Lua::new().unwrap();
    let handle = started.recv().unwrap();
    handle.cancel();
    assert!(!other.cancel_handle().is_cancelled());
    other
        .exec("local n = 0; for i = 1, 1000 do n = n + i end; assert(n == 500500)")
        .unwrap();
    assert!(handle.is_cancelled());
    resume.send(()).unwrap();
    worker.join().unwrap();
    assert!(!handle.is_cancelled());
}

#[test]
fn nested_watchdog_restores_the_outer_deadline_on_ok_and_err() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    lua.register_function("nested", |state| {
        let fail_inner = matches!(state.stack_get(state.base + 1), Val::Bool(true));
        state.with_instruction_owner("outer", |state| {
            state.with_execution_watchdog(Duration::ZERO, 1, |state| {
                let inner = state.with_instruction_owner("inner", |state| {
                    state.with_execution_watchdog(Duration::from_secs(60), 1, |_| {
                        if fail_inner {
                            Err(runtime_error("inner error"))
                        } else {
                            Ok(())
                        }
                    })
                });
                if fail_inner {
                    assert_eq!(inner.unwrap_err().to_string(), "inner error");
                } else {
                    inner?;
                }
                state.call_function(state.base, 0)?;
                Ok(0)
            })
        })
    })?;
    lua.exec(
        r"
        local function work() end
        for _, fail_inner in ipairs({false, true}) do
            local ok, message = pcall(nested, work, fail_inner)
            assert(not ok and string.find(message, 'script ran too long', 1, true))
            work()
        end
    ",
    )
}

#[test]
fn numeric_loop_stops_at_each_instruction_budget_boundary() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    const SOURCE: &str =
        "local t = {} for i=1,80 do local k='x'..(i%5); t[k]=(t[k] or 0)+i*3 end result=t.x0";
    lua.reset_instruction_count();
    lua.exec(SOURCE)?;
    let expected: f64 = lua.global("result")?;
    let total = lua.instruction_count();
    for limit in [31, 255, 256, 257, total - 1] {
        lua.reset_instruction_count();
        lua.set_instruction_budget(Some(limit));
        assert!(
            matches!(lua.exec(SOURCE), Err(LuaError::Runtime(e)) if e.message == "instruction budget exceeded")
        );
        assert_eq!(lua.instruction_count(), limit);
    }
    lua.reset_instruction_count();
    lua.set_instruction_budget(Some(total));
    lua.exec(SOURCE)?;
    assert_eq!(lua.global::<f64>("result")?, expected);
    assert_eq!(lua.instruction_count(), total);
    Ok(())
}

#[test]
fn instruction_budget_counts_dispatches_across_calls_and_coroutines() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    lua.set_instruction_budget(Some(0));
    assert!(
        matches!(lua.exec("return"), Err(LuaError::Runtime(e)) if e.message == "instruction budget exceeded")
    );
    assert_eq!(lua.instruction_count(), 0);
    lua.set_instruction_budget(Some(1));
    lua.exec("return")?;
    assert!(
        matches!(lua.exec("return"), Err(LuaError::Runtime(e)) if e.message == "instruction budget exceeded")
    );
    assert_eq!(lua.instruction_count(), 1);

    for _ in 0..2 {
        lua.reset_instruction_count();
        lua.set_instruction_budget(Some(31));
        lua.exec("return")?;
        assert_eq!(lua.instruction_count(), 1);
        let error = lua
            .exec("coroutine.resume(coroutine.create(function() for i = 1, 1000 do end end))")
            .unwrap_err();
        assert!(
            matches!(error, LuaError::Runtime(e) if e.message == "instruction budget exceeded")
        );
        assert_eq!(lua.instruction_count(), 31);
    }

    lua.reset_instruction_count();
    lua.exec("return")?;
    lua.set_instruction_budget(None);
    lua.exec("local n = 0; for i = 1, 100 do n = n + i end; assert(n == 5050)")?;
    assert!(lua.instruction_count() > 31);
    Ok(())
}

#[test]
fn vm_sources_do_not_catch_panics() -> std::io::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut directories = vec![root.join("src"), root.join("tests")];
    // This check also scans its own source.
    const FORBIDDEN: &str = concat!("catch_", "unwind");
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                assert!(
                    !std::fs::read_to_string(&path)?.contains(FORBIDDEN),
                    "{}",
                    path.display()
                );
            }
        }
    }
    Ok(())
}

#[test]
fn taint_and_secret_access_follow_the_active_frame() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    register_table_security(&mut lua)?;
    lua.register_function("drop_access", |state: &mut LuaState| {
        revoke_secret_access(state)?;
        Ok(0)
    })?;
    lua.exec(
        r"
        debug.settaintmode(true)
        local secret = secretwrap('payload')
        local function addon()
            assert(debug.getstacktaint() == 'Addon')
            debug.setstacktaint(nil)
            assert(secretunwrap(secret) == 'payload')
            drop_access()
            assert(debug.getstacktaint() == nil)
            assert(not pcall(secretunwrap, secret))
        end
        debug.setobjecttaint(addon, 'Addon')
        addon()
        assert(debug.getstacktaint() == nil)
        assert(secretunwrap(secret) == 'payload')
    ",
    )
}

#[test]
fn while_loop_closures_capture_distinct_iteration_locals() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    lua.exec(
        r"
        local entries = {
            { name = 'A', enabled = true },
            { name = 'B', enabled = true },
            { name = 'C', enabled = false },
            { name = 'D', enabled = true },
        }
        local getters = {}
        local function build(manager, list)
            local index = 1
            while index <= #list do
                local entry = list[index]
                if entry.enabled then
                    local tag = 'item:' .. index
                    getters[#getters + 1] = function()
                        return manager, tag, type(entry), entry.name
                    end
                end
                index = index + 1
            end
        end
        build('mgr', entries)
        assert(#getters == 3)
        local m1, t1, k1, n1 = getters[1]()
        local m2, t2, k2, n2 = getters[2]()
        local m3, t3, k3, n3 = getters[3]()
        assert(m1 == 'mgr' and t1 == 'item:1' and k1 == 'table' and n1 == 'A')
        assert(m2 == 'mgr' and t2 == 'item:2' and k2 == 'table' and n2 == 'B')
        assert(m3 == 'mgr' and t3 == 'item:4' and k3 == 'table' and n3 == 'D')
    ",
    )
}
