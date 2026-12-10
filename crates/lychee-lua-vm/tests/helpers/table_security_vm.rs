use lychee_lua_vm::Lua;

fn run(code: &str) {
    let mut lua = Lua::new().unwrap();
    lychee_lua_vm::table_security::register_table_security(&mut lua).unwrap();
    lua.exec("debug.settaintmode(true)").unwrap();
    lua.exec("function call_tainted(fn) debug.setstacktaint('Addon'); return fn() end")
        .unwrap();
    lua.exec(code).unwrap();
}

#[test]
fn vm_security_rejects_tainted_existing_missing_and_numeric_access() {
    run(r#"
        local protected = { existing = 17, [1] = 23 }
        local ordinary = { existing = 31 }
        settablesecurity(protected, 0)
        assert(protected.existing == 17 and protected[1] == 23)
        local accessors = {
            function() return protected.existing end,
            function() return protected.missing end,
            function() return protected[1] end,
            function() protected.existing = 99 end,
            function() protected.missing = 99 end,
            function() protected[1] = 99 end,
        }
        for index, access in ipairs(accessors) do
            assert(not pcall(call_tainted, access), 'accessor ' .. index .. ' bypassed security')
        end
        assert(protected.existing == 17 and protected.missing == nil)
        assert(protected[1] == 23)
        local function normal() ordinary.existing = 32; return ordinary.existing end
        assert(call_tainted(normal) == 32)
    "#);
}

#[test]
fn vm_security_checks_proxy_before_metamethod_and_redirected_target() {
    run(r#"
        local calls = 0
        local protected = setmetatable({}, {
            __index = function() calls = calls + 1; return 17 end,
            __newindex = function() calls = calls + 1 end,
        })
        settablesecurity(protected, 0)
        local function read() return protected.x end
        local function write() protected.x = 2 end
        assert(not pcall(call_tainted, read), 'proxy read bypassed security')
        assert(not pcall(call_tainted, write), 'proxy write bypassed security')
        assert(calls == 0)
        local backing = { x = 9 }
        settablesecurity(backing, 0)
        local proxy = setmetatable({}, { __index = backing, __newindex = backing })
        local function redirected_read() return proxy.x end
        local function redirected_write() proxy.y = 2 end
        assert(not pcall(call_tainted, redirected_read), 'redirected read bypassed security')
        assert(not pcall(call_tainted, redirected_write), 'redirected write bypassed security')
        assert(backing.x == 9 and backing.y == nil)
        local function_proxy = setmetatable({}, {
            __index = function(_, key) return backing[key] end,
            __newindex = function(_, key, value) backing[key] = value end,
        })
        local function function_read() return function_proxy.x end
        local function function_write() function_proxy.z = 2 end
        assert(not pcall(call_tainted, function_read), 'function read bypassed security')
        assert(not pcall(call_tainted, function_write), 'function write bypassed security')
        assert(backing.z == nil)
    "#);
}

#[test]
fn vm_security_rejects_secret_keys_and_allows_unwrapping_proxy() {
    run(r#"
        local backing = { [42] = 'original' }
        settablesecurity(backing, 1)
        local key = secretwrap(42)
        assert(not pcall(function() return backing[key] end))
        assert(not pcall(function() backing[key] = 'bad' end))
        local proxy = setmetatable({}, {
            __index = function(_, k) return backing[secretunwrap(k)] end,
            __newindex = function(_, k, v) backing[secretunwrap(k)] = v end,
        })
        for i = 1, 50 do
            assert(proxy[secretwrap(42)] == 'original')
            assert(backing[42] == 'original')
        end
        proxy[key] = 'updated'
        assert(proxy[secretwrap(42)] == 'updated' and backing[42] == 'updated')
        local invoked = false
        local guarded = setmetatable({}, { __index = function() invoked = true end })
        settablesecurity(guarded, 1)
        assert(not pcall(function() return guarded[key] end))
        assert(not invoked)
    "#);
}

#[test]
fn tainted_table_error_text_matches_native_operations() {
    run(r#"
        local t = { value = 1 }
        settablesecurity(t, 0)
        local tests = {
            {function() return t.value end, 'index'},
            {function() t.value = 2 end, 'perform indexed assignment on'},
            {function() return #t end, 'get length of'},
            {function() return next(t) end, 'iterate'},
        }
        for _, case in ipairs(tests) do
            local ok, err = pcall(call_tainted, case[1])
            assert(not ok)
            err = err:gsub('^.-:%d+: ', '')
            assert(err == "attempted to " .. case[2] .. " a table that cannot be accessed while tainted (execution tainted by 'Addon')", err)
        end
    "#);
}

#[test]
fn secret_key_table_error_text_matches_native_template() {
    run(r#"
        local t = {}
        settablesecurity(t, 1)
        local key = secretwrap(1)
        local cases = {
            {function() return t[key] end, 'index'},
            {function() t[key] = 2 end, 'perform indexed assignment on'},
        }
        for _, case in ipairs(cases) do
            local ok, err = pcall(case[1])
            assert(not ok)
            err = err:gsub('^.-:%d+: ', '')
            assert(err == "attempted to " .. case[2] .. " a table that cannot be indexed with secret keys", err)
        end
    "#);
}
