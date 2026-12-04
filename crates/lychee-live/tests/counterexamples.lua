assert(_VERSION == "Lua 5.1")
local ns = {}
local function loadAddon(name)
    assert(loadfile(arg[1] .. "/../" .. name .. ".lua"))("Lychee Dev", ns)
end
local function noop() end
local combat = false
InCombatLockdown = function() return combat end
GetTime = function() return 1 end
loadAddon("Core/Locale")
loadAddon("Core/Safety")
loadAddon("Bridge/CaptureWriter")
loadAddon("Bridge/MemoryProtocol")
loadAddon("Bridge/SlotProtocol")
loadAddon("Bridge/ProbeExecution")
ns.Compat = {MonotonicSeconds=GetTime}

do
    local value = setmetatable({}, {__metatable=false})
    local bytes, reason = ns.CaptureWriter.Encode({value})
    assert(not bytes and reason == "report_metatable")
end

do
    local timers, cancels = 0, 0
    C_Timer = {NewTimer=function()
        timers = timers + 1
        return {Cancel=function() cancels=cancels+1; error("cancel failed") end}
    end}
    local callback, report, called
    ns.ProbeExecution.Run(function(api)
        local accepted, reason = api:Async(0/0)
        assert(not accepted and reason == "probe_invalid_async_budget")
        assert(api:Async(1))
        callback = api:Callback(function() called=true end)
    end, 2, function(ok, reason, meta) report={ok, reason, meta} end)
    assert(timers == 1 and callback and not report)
    combat = true
    callback()
    combat = false
    assert(not called and cancels == 1)
    assert(not report[1] and report[2] == "input_combat_lockdown")
    assert(report[3].resourcesReleased == false)

    for _, scalar in ipairs({"é", "界", "😀"}) do
        for remaining=1,#scalar-1 do
            local prefix = string.rep("x", 32768-remaining)
            local logs
            ns.ProbeExecution.Run(function(api)
                assert(api:Log(prefix .. scalar))
                assert(api:Log(string.rep("y", remaining)))
                assert(not api:Log("z"))
            end, 2, function(ok, reason, meta) assert(ok, reason); logs=meta.logs end)
            assert(logs[1] == prefix and #logs[1]+#logs[2] == 32768)
            assert(ns.CaptureWriter.Encode(logs))
        end
    end
end

do
    local runtime, owner, zero = string.rep("a",32), string.rep("b",32), string.rep("0",32)
    local count, setupFailure = 0, true
    local schema = ns.SlotProtocol.Schema
    local box = {runtime=runtime, schema=schema, release="fixture"}
    local engine = ns.SlotProtocol.Create({
        runtime=runtime, build="42", product="fixture", release="fixture", inventory=128,
        clock=GetTime, actor=function() return {guid="g", character="c", realm="r"} end,
        encode=ns.CaptureWriter.Encode, compile=loadstring,
        activity=function(state)
            if setupFailure and state=="running" then error("setup") end
        end,
        execute=function(_, _, done)
            count=count+1
            done(true, setmetatable({}, {}), {resourcesReleased=false})
        end,
    })
    engine.AttachMailbox(box)
    local function receive(i, action)
        local ticket=string.format("%032x",i)
        local receipt=engine.Receive(i,{
            index=i, schema=schema, runtime=runtime, owner=owner, fence=1,
            nextChallenge=engine.InputIdentity().nextChallenge, ticket=ticket, ackTicket=zero,
            action=action, guid="g", build="42", deadlineMillis=2000, budget=1, code="return 42",
        })
        return receipt,box.bodies[ticket]
    end
    assert(receive(1, "bind"))
    local receipt, body = receive(2, "run")
    assert(receipt and body:find("probe_setup_failed",1,true) and count==0)
    assert(box.state:find('"running":false',1,true))
    setupFailure=false
    receipt, body = receive(3, "run")
    assert(receipt and count==1 and body:find("report_encoding_failed",1,true))
    assert(body:find('"resourcesReleased":false',1,true))
    assert(box.state:find('"reloadRequired":true',1,true))
end

do
    local failHide, cancelled = false, false
    CreateFrame=function()
        return setmetatable({Hide=function() if failHide then error("hide") end end},
            {__index=function() return noop end})
    end
    ns.Platform={ObserveInputState=function() return true end}
    C_Timer={NewTimer=function() return {Cancel=function() cancelled=true end} end}
    loadAddon("Bridge/InputProtection")
    local token=assert(ns.InputProtection.Acquire(1))
    failHide=true
    assert(not pcall(ns.InputProtection.Release,token))
    assert(ns.InputProtection.IsActive() and not cancelled)
    failHide=false
    assert(ns.InputProtection.Release(token))
    assert(not ns.InputProtection.IsActive() and cancelled)

    C_Timer.NewTimer=function() return {Cancel=function() error("lease cancel failed") end} end
    local released
    ns.ProbeExecution.Run(function(api)
        assert(api:ProtectInput(1))
        return 42
    end, 2, function(ok, value, meta)
        assert(ok and value==42)
        released=meta.resourcesReleased
    end)
    assert(released==false, "failed lease timer cancellation reported clean")
end

do
    local propagation, handler, focus, prior = false, nil, nil, nil
    local function unrestricted() return false end
    local box={IsForbidden=unrestricted,IsProtected=unrestricted,IsPassword=unrestricted,IsSecureText=unrestricted,
        GetScript=function() return handler end,SetScript=function(_,_,fn) handler=fn end,
        GetPropagateKeyboardInput=function() return propagation end,
        SetPropagateKeyboardInput=function(_,value) propagation=value end}
    GetCurrentKeyBoardFocus=function() return focus end
    ns.Compat.ObserveChatFocus,ns.Compat.StopObservingChatFocus=noop,noop
    ns.Compat.ReceiverChord=function(key) return key end
    ns.ReceiverBindings={Current=function() return {wake="F12",reload="F11"} end}
    loadAddon("Bridge/FocusBindings")
    focus=box
    prior=function() propagation=true end
    handler=prior
    ns.FocusBindings.Start()
    handler(box,"X")
    assert(ns.FocusBindings.Stop() and propagation and handler==prior)
    prior=function() propagation=false; focus=nil end
    handler=prior
    ns.FocusBindings.Start()
    handler(box,"F12")
    assert(not propagation and not ns.FocusBindings.Ready())
    assert(ns.FocusBindings.Stop() and handler==prior and not propagation)
end

loadAddon("Core/Inspector")
do
    local value = string.rep("界",200)
    local tree = ns.Inspector.CreateStoredTree({n=1, value})
    local text = tree.roots[1].value
    assert(tree.truncated and #text<=512 and text:sub(-3)=="..." and ns.CaptureWriter.Encode(text))
    local deep = {}
    for i=1,8 do deep={deep} end
    local values = {n=500}
    for i=1,values.n do values[i]=deep end
    tree = ns.Inspector.CreateStoredTree(values)
    local function count(nodes)
        local total=#nodes
        for _,node in ipairs(nodes) do if node.children then total=total+count(node.children) end end
        return total
    end
    assert(tree.truncated and count(tree.roots)==4000)
end

loadAddon("Core/Serializer")
do
    local marker="\n... <output truncated>"
    local text=ns.Serializer.SerializeValues({n=2,string.rep("x",30000),string.rep("y",30000)})
    assert(#text==44000 and text:sub(-#marker)==marker)
    -- The marker can displace bytes from either the incoming value or the first value.
    for _, firstCount in ipairs({10000,14660}) do
        local scalar="界"
        text=ns.Serializer.SerializeValues({n=2,string.rep(scalar,firstCount),string.rep(scalar,10000)})
        assert(ns.CaptureWriter.Encode(text))
        assert(#text<=44000 and #text>44000-#scalar)
        assert(text:sub(-#scalar-#marker)==scalar..marker)
    end
    local cap=16*1024*1024
    local function read(value, expected, limited)
        local stream=ns.Serializer.CreateStream(value)
        local total,last=0,""
        repeat
            local chunk=stream:ReadChunk(math.huge)
            assert(#chunk<=44000)
            total=total+#chunk
            if #chunk>0 then last=chunk end
        until stream:IsFinished()
        assert(total==expected and stream:WasLimited()==limited)
        return last
    end
    assert(read(string.rep("x",cap-2),cap,false):sub(-1)=='"')
    marker="\n... <output limit reached>"
    -- The scalar fits. Its following comma and closing brace overflow.
    local prefix='{\n  [1] = "'
    local last=read({string.rep("x",cap-#prefix-2)},cap,true)
    assert(last:sub(-#marker)==marker)
end

loadAddon("Core/Execute")
do
    local stringified = false
    SECRET_ERROR = setmetatable({}, {__tostring=function() stringified=true; return "hidden" end})
    issecretvalue = function(value) return rawequal(value,SECRET_ERROR) end
    local ok, message=ns.Execute("error(SECRET_ERROR)")
    assert(not ok and message:find("<secret>",1,true) and not stringified)
    local compiler=loadstring
    loadstring=function() return nil,SECRET_ERROR end
    ok,message=ns.Execute("invalid")
    loadstring=compiler
    assert(not ok and message:find("<secret>",1,true) and not stringified)
    issecretvalue=nil
end

loadAddon("Core/Stores")
do
    time,date=os.time,os.date
    local root={}
    ns.Persistence={Current=function() return root end}
    local exports=ns.Stores.Exports
    local ids={}
    for i=1,200 do ids[i]=assert(exports.Add("run_result","t","x",nil,{protect=true})) end
    for _,protected in ipairs({false,true}) do
        local id,reason=exports.Add("run_result","new","y",nil,{protect=protected})
        assert(not id and reason and #exports.GetOrder()==200)
    end
    exports.MarkSaved(ids[1])
    local id=assert(exports.Add("run_result","new","y"))
    assert(exports.Get(id) and not exports.Get(ids[1]) and #exports.GetOrder()==200)
    root={}
    local protected=assert(exports.Add("run_result","p",string.rep("x",16*1024*1024-1),nil,{protect=true}))
    local saved=assert(exports.Add("run_result","s","x"))
    assert(not exports.Add("run_result","new","xx"))
    assert(exports.Get(protected) and exports.Get(saved))
end

loadAddon("Modules/ObjectInspector")
do
    local root={}
    for i=1,210 do root["match"..i]=true end
    local node=root
    for i=1,7 do node.child={}; node=node.child end
    node.matchTooDeep=true
    local ok,result=ns.ObjectInspector.SearchValue(root,"match",999,999)
    assert(ok and result.truncated and #result.results==200 and result.totalMatches==210)
end

loadAddon("Modules/Events/Catalog")
assert(ns.EventCatalog.GetCount()==0 and not ns.EventCatalog.Find("MISSING"))
loadAddon("Modules/Events/Monitor")
do
    local frames={}
    CreateFrame=function()
        local f={events={},scripts={}}
        function f:RegisterEvent(e) self.events[e]=true end
        function f:UnregisterEvent(e) self.events[e]=nil end
        function f:UnregisterAllEvents() self.events={} end
        function f:IsEventRegistered(e) return self.events[e] end
        function f:SetScript(e,fn) self.scripts[e]=fn end
        frames[#frames+1]=f
        return f
    end
    assert(ns.EventMonitor.Start({"PLAYER_LOGIN"}))
    local driver,safety=frames[1],frames[2]
    local dispatch=driver.scripts.OnEvent
    dispatch(driver,"PLAYER_LOGIN")
    combat=true
    dispatch(driver,"PLAYER_LOGIN")
    assert(ns.EventMonitor.GetCount()==1)
    safety.scripts.OnEvent()
    combat=false
    assert(not ns.EventMonitor.IsRunning() and not next(driver.events) and not next(safety.events))
    assert(not safety.scripts.OnEvent)
    assert(ns.EventMonitor.Start({"PLAYER_LOGIN"}))
    ns.EventMonitor.Stop()
    dispatch(driver,"PLAYER_LOGIN")
    assert(ns.EventMonitor.GetCount()==1 and not next(safety.events))
end

do
    local function probeBuild(version, build, interface)
        local testNs = {}
        local savedGetBuildInfo = _G.GetBuildInfo
        _G.GetBuildInfo = function()
            return version, build, "Dec 04 2026", interface
        end
        local ok, resultOrErr, reason = pcall(function()
            assert(loadfile(arg[1] .. "/../Core/ClientGate.lua"))("Lychee Dev", testNs)
            assert(loadfile(arg[1] .. "/../Core/Platform.lua"))("Lychee Dev", testNs)
            return testNs.Platform.ObserveBuild()
        end)
        _G.GetBuildInfo = savedGetBuildInfo
        assert(ok, resultOrErr)
        return testNs, resultOrErr, reason
    end

    for _, case in ipairs({
        { "12.1.7", "71263", 120107, "retail" },
        { "12.1.5", "70961", 120105, "retail" },
        { "12.1.0", "69000", 120100, "retail" },
        { "12.2.0", "72000", 120200, "retail" },
        { "5.5.5", "71500", 50505, "classic" },
        { "1.15.10", "70800", 11510, "classic-era" },
        { "1.60.2", "71200", 16002, "forever" },
        { "2.5.7", "70900", 20507, "anniversary" },
        { "3.80.3", "70950", 38003, "titan" },
    }) do
        local testNs, identity, reason = probeBuild(case[1], case[2], case[3])
        assert(identity and not reason, case[1] .. " failed: " .. tostring(reason))
        assert(testNs.Client == case[4] and identity.product == case[4], case[1])
        assert(identity.build == case[1] .. "." .. case[2], case[1])
        assert(identity.interface == case[3], case[1])
    end

    for _, bad in ipairs({
        { "12.1.5", "71263", 120107 },
        { "13.0.0", "80000", 130000 },
        { "10.2.7", "55000", 100207 },
        { "12.100.0", "71263", 130000 },
    }) do
        local _, identity, reason = probeBuild(bad[1], bad[2], bad[3])
        assert(not identity and reason == "platform_unsupported_build",
            bad[1] .. "/" .. tostring(bad[3]) .. " should fail closed")
    end
end
