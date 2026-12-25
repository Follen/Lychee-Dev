//! Observable runtime contracts for the bounded Lua GC, coroutine and taint models.

use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val};

#[test]
fn nested_resume_reports_normal_then_running() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        local outer = coroutine.create(function()
            local me = coroutine.running()
            local child = coroutine.create(function()
                assert(coroutine.status(me) == "normal")
            end)
            assert(coroutine.resume(child))
            assert(coroutine.status(me) == "running")
        end)
        assert(coroutine.resume(outer))
        assert(coroutine.status(outer) == "dead")
    "#,
    )
}

#[test]
fn forceinsecure_updates_the_callers_context() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        local function caller()
            forceinsecure()
            assert(debug.getstacktaint() == "")
        end
        caller()
        assert(issecure())
    "#,
    )
}

#[test]
fn inherited_origin_labels_table_writes() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode(true)
        local target = {}
        local function write() target.field = 17 end
        local function addon() write() end
        debug.setobjecttaint(addon, "Owner")
        addon()
        local clean, owner = issecurevariable(target, "field")
        assert(clean == false and owner == "Owner")
    "#,
    )
}

#[test]
fn post_hooks_observe_original_arguments_in_order() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        local order = ""
        local t = { run = function(a,b) order = "f"; return b,nil,a end }
        hooksecurefunc(t, "run", function(a,b) order = order .. a .. b; return 99 end)
        hooksecurefunc(t, "run", function() order = order .. "h" end)
        local x,y,z = t.run("a", "b")
        assert(order == "fabh" and x == "b" and y == nil and z == "a")

        local seen = 0
        function HookTarget(ok) assert(ok,"original failure"); return 17 end
        hooksecurefunc("HookTarget", function() error("observer failure") end)
        hooksecurefunc("HookTarget", function() seen=seen+1 end)
        assert(HookTarget(true)==17 and seen==1)
        local ok,msg=pcall(HookTarget,false)
        assert(not ok and string.find(msg,"original failure") and seen==1)
    "#,
    )
}

#[test]
fn weak_to_strong_preserves_entries_in_the_current_cycle() -> LuaResult<()> {
    use lychee_lua_vm::vm::{gc::Color, state::LuaState, table::Table};
    let mut s = LuaState::new();
    let meta = s.gc.alloc_table(Table::new());
    let weak = s.gc.alloc_table(Table::new());
    let value = s.gc.alloc_table(Table::new());
    let key = Val::Str(s.gc.intern_string_static(b"__mode"));
    let mode = Val::Str(s.gc.intern_string_static(b"v"));
    s.gc.tables
        .get_mut(meta)
        .unwrap()
        .raw_set(key, mode, &s.gc.string_arena)?;
    let table = s.gc.tables.get_mut(weak).unwrap();
    table.set_metatable(Some(meta));
    table.raw_set(Val::Num(1.0), Val::Table(value), &s.gc.string_arena)?;
    s.push(Val::Table(weak));
    while s.gc.tables.color(weak) != Some(Color::Black) {
        s.gc_singlestep()?;
        assert_eq!(
            s.gc.gc_state.phase,
            lychee_lua_vm::vm::gc::collector::GcPhase::Propagate
        );
    }
    s.gc.tables
        .get_mut(meta)
        .unwrap()
        .raw_set(key, Val::Nil, &s.gc.string_arena)?;
    while !s.gc_step(256)? {}
    assert!(s.gc.tables.is_valid(value));
    Ok(())
}

#[test]
fn host_metatable_write_requeues_a_marked_table() -> LuaResult<()> {
    use lychee_lua_vm::{LuaApi, vm::gc::Color};
    let mut lua = Lua::new()?;
    let table = lua.create_table();
    lua.set_global("root", table)?;
    while lua.state().gc.tables.color(table.gc_ref()) != Some(Color::Black) {
        lua.state_mut().gc_singlestep()?;
        assert_eq!(
            lua.state().gc.gc_state.phase,
            lychee_lua_vm::vm::gc::collector::GcPhase::Propagate
        );
    }
    let meta = lua.create_table();
    table.set_metatable(lua.state_mut(), Some(meta))?;
    assert_ne!(
        lua.state().gc.tables.color(table.gc_ref()),
        Some(Color::Black)
    );
    while !lua.state_mut().gc_step(256)? {}
    assert!(lua.state().gc.tables.is_valid(meta.gc_ref()));
    Ok(())
}

#[test]
fn frozen_table_keeps_its_string_contents() -> LuaResult<()> {
    use lychee_lua_vm::vm::{state::LuaState, table::Table};
    let mut s = LuaState::new();
    let table = s.gc.alloc_table(Table::new());
    let label = s.gc.intern_string(b"retained label");
    s.gc.tables.get_mut(table).unwrap().raw_set(
        Val::Num(1.0),
        Val::Str(label),
        &s.gc.string_arena,
    )?;
    s.gc.freeze_table(table);
    s.full_gc()?;
    assert!(s.gc.string_arena.is_valid(label));
    Ok(())
}

#[test]
fn atomic_revisits_changed_thread_global() -> LuaResult<()> {
    use lychee_lua_vm::vm::{state::LuaState, table::Table};
    let mut s = LuaState::new();
    s.gc_singlestep()?;
    let env = s.gc.alloc_table(Table::new());
    s.global = env;
    while !s.gc_step(256)? {}
    assert!(s.gc.tables.is_valid(env));
    Ok(())
}

#[test]
fn finalizer_gc_request_preserves_callback_order() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        collectgarbage("stop")
        local log = ""
        for i=1,2 do
            local p = newproxy(true)
            getmetatable(p).__gc = function()
                log = log .. i
                collectgarbage("collect")
                assert(not collectgarbage("step",0))
                log = log .. i
            end
        end
        collectgarbage("collect")
        assert(log == "2211", log)
    "#,
    )
}
#[test]
fn raw_and_constructor_writes_label_slots() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode(true)
        local t = {}
        local function make()
            rawset(t, "name", 9)
            return {1}
        end
        debug.setobjecttaint(make, "Writer")
        local list = make()
        local _, a = issecurevariable(t, "name")
        local _, b = issecurevariable(list, 1)
        assert(a == "Writer" and b == "Writer")
    "#,
    )
}

#[test]
fn raw_read_reports_the_slots_origin_to_its_caller() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode(true)
        local t = {}
        local function write() t.x = 47 end
        debug.setobjecttaint(write, "Writer")
        write()
        assert(rawget(t,"x") == 47 and debug.getstacktaint() == "Writer")
    "#,
    )
}

#[test]
fn issecurevariable_accepts_a_global_name() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode(true)
        local function write() LabelForQuery = 7 end
        debug.setobjecttaint(write, "Writer")
        write()
        local clean, owner = issecurevariable("LabelForQuery")
        assert(not clean and owner == "Writer")
    "#,
    )
}
#[test]
fn return_hook_error_reaches_protected_caller() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        local function work()
            debug.sethook(function()
                debug.sethook()
                error("return hook")
            end, "r")
            return 3
        end
        local ok, err = pcall(work)
        assert(not ok and string.find(err, "return hook"))
    "#,
    )
}

#[test]
fn secure_range_callback_traverses_live_and_preserves_caller_and_entry_taint() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode("rw")
        local source = {{v=2}, {v=3}, {v=5}}
        local function taint_second() source[2] = {v=30} end
        debug.setobjecttaint(taint_second, "EntryOwner")
        taint_second()

        local seen_taints = {}
        local total = 0
        local function visit(i, v)
            seen_taints[i] = tostring((debug.getstacktaint()))
            if i == 1 then source[3] = nil end
            collectgarbage()
            total = total + v.v
        end
        secureexecuterange(source, visit)
        assert(issecure())
        assert(total == 32, total)
        assert(seen_taints[1] == "nil" and seen_taints[2] == "EntryOwner" and seen_taints[3] == nil)

        local caller_seen = {}
        local function addon()
            secureexecuterange({10, 20}, function(i)
                caller_seen[i] = tostring((debug.getstacktaint()))
            end)
        end
        debug.setobjecttaint(addon, "Owner")
        addon()
        assert(caller_seen[1] == "Owner" and caller_seen[2] == "Owner")
    "#,
    )
}
fn run_operations(operations: &[u8], program: &str) -> LuaResult<()> {
    let mut lua = Lua::new()?;
    let input: String = operations.iter().map(|op| char::from(b'0' + op)).collect();
    lua.set_global("operations", input)?;
    lua.exec(program)
}

proptest::proptest! {
    #[test]
    fn incremental_gc_preserves_strong_edges_and_clears_weak_ones(
        ops in proptest::collection::vec(0u8..7, 1..50)
    ) {
        run_operations(&ops, r#"
            local box, weak = {}, setmetatable({}, {__mode="v"})
            local function cell()
                local v
                return function(x) v=x end, function() return v end
            end
            local set, get = cell()
            local nbox, ncell, allocated, calls = nil, nil, 0, 0
            local resurrected = {}
            for i=1,#operations do
                local op = operations:byte(i)-48
                if op==0 then box.x={id=i}; nbox=i; weak.box=box.x
                elseif op==1 then set({id=i}); ncell=i; weak.cell=get()
                elseif op==2 then weak.only={id=i}
                elseif op==3 then box.x=nil; nbox=nil
                elseif op==4 then
                    local p=newproxy(true)
                    getmetatable(p).__gc=function(self)
                        calls=calls+1; resurrected[calls]=self
                    end
                    allocated=allocated+1
                elseif op==5 then
                    collectgarbage(); assert(weak.only==nil)
                else collectgarbage("step",0)
                end
                collectgarbage("step",0)
                if nbox then assert(box.x.id==nbox and weak.box==box.x) end
                if ncell then assert(get().id==ncell and weak.cell==get()) end
            end
            collectgarbage(); collectgarbage()
            assert(calls==allocated and #resurrected==allocated and weak.only==nil)
            resurrected={}; collectgarbage(); assert(calls==allocated)
        "#)?;
    }

    #[test]
    fn parked_captures_and_protected_frames_keep_their_owners(
        ops in proptest::collection::vec(0u8..4, 1..32)
    ) {
        run_operations(&ops, r#"
            local setOuter, escaped, outer
            outer = coroutine.create(function()
                local value=0
                setOuter=function(n) value=n end
                for i=1,#operations do
                    local op=operations:byte(i)-48
                    local child=coroutine.create(function()
                        assert(coroutine.status(outer)=="normal")
                        local function body()
                            local token=i
                            escaped=function() return token end
                            if op%2==0 then error("body") end
                        end
                        local ok
                        if op<2 then ok=pcall(body)
                        else ok=xpcall(body,function() return "handled" end) end
                        assert(ok==(op%2==1))
                        setOuter(i)
                        coroutine.yield(i)
                        return escaped()
                    end)
                    local ok,token=coroutine.resume(child)
                    assert(ok and token==i and value==i)
                    assert(coroutine.status(child)=="suspended")
                    collectgarbage("step",0)
                    ok,token=coroutine.resume(child)
                    assert(ok and token==i and coroutine.status(child)=="dead")
                    coroutine.yield(value)
                    assert(value==-i and escaped()==i)
                end
            end)
            for i=1,#operations do
                local ok,value=coroutine.resume(outer)
                assert(ok and value==i)
                setOuter(-i)
            end
            assert(coroutine.resume(outer))
            assert(not coroutine.resume(outer))
        "#)?;
    }

    #[test]
    fn secure_call_chains_restore_origins_on_return_and_error(
        ops in proptest::collection::vec(0u8..8, 1..32)
    ) {
        run_operations(&ops, r#"
            debug.settaintmode(true)
            local target={}
            local function leaf(expect,op,i)
                assert(debug.getstacktaint()==expect)
                if op==0 or op==4 then
                    forceinsecure()
                    expect=expect or ""
                end
                target[i]=1
                local ok,owner=issecurevariable(target,i)
                assert(ok==(expect==nil) and owner==expect)
                if op%2==1 then error("leaf",0) end
            end
            local function parent(op,i)
                local inherited=debug.getstacktaint()
                local isolated=op>=4
                local expected=inherited
                if isolated then expected=nil end
                if op%4>=2 then expected="Leaf" end
                local ok,err
                if isolated then ok,err=pcall(securecallfunction,leaf,expected,op,i)
                else ok,err=pcall(leaf,expected,op,i) end
                assert(ok==(op%2==0) and (ok or err=="leaf"))
                assert(debug.getstacktaint()==inherited)
            end
            for i=1,#operations do
                local op=operations:byte(i)-48
                debug.setobjecttaint(leaf,op%4>=2 and "Leaf" or nil)
                debug.setobjecttaint(parent,i%2==1 and "Parent" or nil)
                parent(op,i)
                assert(issecure())
            end
        "#)?;
    }
}
#[test]
fn list_writes_and_iteration_report_slot_origins() -> LuaResult<()> {
    Lua::new()?.exec(r#"
        debug.settaintmode(true)
        local t={3,2}
        local function write() table.insert(t,1); table.sort(t) end
        debug.setobjecttaint(write,"List")
        write()
        for i=1,3,2 do local _,owner=issecurevariable(t,i); assert(owner=="List") end
        local function unpacked() local x=unpack(t); assert(debug.getstacktaint()=="List") end
        local function iterated() for i,v in ipairs(t) do assert(debug.getstacktaint()=="List") end end
        unpacked(); iterated()
    "#)
}

#[test]
fn numeric_taint_lookup_uses_the_same_keys_as_assignment() -> LuaResult<()> {
    Lua::new()?.exec(
        r#"
        debug.settaintmode(true)
        local t={}
        local function mark() t[0]=2 end
        debug.setobjecttaint(mark,"Zero")
        mark()
        assert(issecurevariable(t,0.00000000000000001))
    "#,
    )
}

#[test]
fn list_mutators_respect_frozen_tables() -> LuaResult<()> {
    let mut lua = Lua::new()?;
    lua.exec("items={2,1}")?;
    let Val::Table(items) = lua.get_global_val("items") else {
        panic!("missing items")
    };
    lua.state_mut().gc.freeze_table(items);
    lua.exec("assert(not pcall(table.insert,items,3)); assert(not pcall(table.sort,items)); assert(items[1]==2 and #items==2)")
}
