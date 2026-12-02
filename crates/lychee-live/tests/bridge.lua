local ns = {}
local bridge = assert(arg[1])
for _, file in ipairs({"CaptureWriter", "MemoryProtocol", "SlotProtocol"}) do
    assert(loadfile(bridge .. "/" .. file .. ".lua"))("Lychee Dev", ns)
end
local runtime, owner, zero = string.rep("a",32), string.rep("b",32), string.rep("0",32)
local schema = "Lycheedev mailbox protocol v2"
local executions, engine = 0, nil
local function token(n) return string.format("%032x", n) end
engine = ns.SlotProtocol.Create({
    runtime=runtime,release="fixture",build="42",product="fixture",inventory=128,
    actor=function() return {guid="fixture",character="offline",realm="fixture"} end,
    clock=function() return 1000 end, encode=ns.CaptureWriter.Encode, compile=loadstring,
    execute=function(fn, _, done)
        executions=executions+1
        assert(engine.InputIdentity().nextChallenge ~= _G.issued)
        done(true, fn())
    end,
})
local mailbox = {schema=schema,release="fixture",runtime=runtime}
engine.AttachMailbox(mailbox)
local function envelope(index, action, ack)
    _G.issued = engine.InputIdentity().nextChallenge
    return {schema=schema,index=index,runtime=runtime,owner=owner,fence=1,
        nextChallenge=_G.issued,ticket=token(index),ackTicket=ack or zero,action=action,
        guid="fixture",build="42",deadlineMillis=2000,budget=10,code="return 42"}
end
assert(ns.SlotProtocol.Count==128)
assert(engine.Receive(1,envelope(1,"bind")))
local first=envelope(2,"run")
assert(engine.Receive(2,first))
assert(mailbox.bodies[first.ticket] and mailbox.receipts[first.ticket])
local stale=envelope(3,"run")
stale.nextChallenge=first.nextChallenge
engine.Receive(3,stale)
assert(executions==1 and not mailbox.bodies[stale.ticket])
assert(engine.Receive(4,envelope(4,"run",first.ticket)))
assert(not mailbox.bodies[first.ticket])
for i=5,25 do assert(engine.Receive(i,envelope(i,"run"))) end
assert(not mailbox.bodies[token(4)] and mailbox.bodies[token(25)])
assert(mailbox.errors and mailbox.events and mailbox.state and mailbox.diagnostics)

assert(_VERSION=="Lua 5.1")
local wrongRoute=envelope(26,"reload")
assert(not engine.Receive(26,wrongRoute,"wake"))
local reload=envelope(27,"reload")
local head,route=engine.Receive(27,reload,"reload")
assert(head and route=="reload" and not mailbox.bodies[reload.ticket])

local forbidden,protected,combat,focusChanged=true,false,false,false
local ui={
    IsForbidden=function()return forbidden end, IsProtected=function()return protected end,
    IsPassword=function()return false end, IsSecureText=function()return false end,
    GetScript=function()return nil end, GetPropagateKeyboardInput=function()return false end,
    SetScript=function()focusChanged=true end, SetPropagateKeyboardInput=function()focusChanged=true end,
}
_G.GetCurrentKeyBoardFocus=function()return ui end
_G.InCombatLockdown=function()return combat end
ns.Compat={ObserveChatFocus=function()end}
assert(loadfile(bridge.."/FocusBindings.lua"))("Lychee Dev",ns)
ns.FocusBindings.Start()
assert(not ns.FocusBindings.Refresh() and not focusChanged)
forbidden,protected=false,true
assert(not ns.FocusBindings.Refresh() and not focusChanged)
protected,combat=false,true
assert(not ns.FocusBindings.Refresh() and not focusChanged)

local handler, propagationWrites = nil, 0
combat=false
ui.GetScript=function()return handler end
ui.SetScript=function(_self,_event,fn)handler=fn end
ui.SetPropagateKeyboardInput=function()propagationWrites=propagationWrites+1 end
ns.Compat.ReceiverChord=function()return "ALT-CTRL-F12" end
ns.ReceiverBindings={Current=function()return {wake="ALT-CTRL-F12"} end}
assert(ns.FocusBindings.Refresh() and ns.FocusBindings.Ready())
handler(ui,"F12")
assert(propagationWrites>0)
propagationWrites=0
protected=true
local readyBeforeRefresh=ns.FocusBindings.Ready()
handler(ui,"F12")
local readyAfterRefresh=ns.FocusBindings.Refresh()
assert(not readyBeforeRefresh and not readyAfterRefresh and propagationWrites==0,
    "protected EditBox must immediately revoke readiness and receive no propagation writes")

-- Exercise the real runtime router with an offline load-on-demand adapter.
local loaded, pending, provider = {}, nil, nil
local blocked, acquired, reloads = true, false, 0
local saved={options={bridgeEnabled=true}}
ns.Release="fixture"
ns.Persistence={Current=function()return saved end,Bridge=function()return saved end}
ns.Platform={
    ObserveBuild=function()return {build="42",product="fixture"} end,
    ObserveActor=function()return {guid="fixture",character="offline",realm="fixture"} end,
    ObserveInputState=function()return not blocked end,
}
ns.Compat={
    MonotonicSeconds=function()return 1 end,
    GetAddOnMetadata=function(name,key)
        if key=="X-Lychee-Slot" then return tostring(tonumber(name:match("%d+$"))) end
        if key=="Version" then return ns.Release end
        if key=="X-Lychee-Transport" then return schema end
    end,
    EnsureInputSlotEnabled=function()return false end,
    LoadInputSlot=function(name)
        local index=tonumber(name:match("%d+$"))
        loaded[#loaded+1]=index
        ns.SlotRuntime.Receive(index,pending)
        pending=nil
        return true
    end,
}
ns.AutomationHistory={Begin=function()end,Observe=function()end}
ns.ProbeExecution={Run=function(fn,_,done)done(true,fn())end}
ns.InputState={Start=function(source)provider=source end,Refresh=function()end}
ns.InputProtection={
    Acquire=function()assert(not acquired);acquired=true;return true end,
    Release=function()assert(acquired);acquired=false end,
    Cancel=function()acquired=false end,
    IsActive=function()return acquired end,
}
assert(loadfile(bridge.."/SlotRuntime.lua"))("Lychee Dev",ns)
saved.options.bridgeEnabled=false
ns.Persistence.Bridge=function() error("disabled bridge accessed saved state") end
assert(ns.SlotRuntime.Start() and not saved.memoryEpoch and not provider)
saved.options.bridgeEnabled=true
ns.Persistence.Bridge=function() return saved end
assert(ns.SlotRuntime.Start())
assert(not ns.SlotRuntime.Wake() and #loaded==0 and not acquired)
blocked=false
assert(ns.SlotRuntime.Wake() and #loaded==1 and loaded[1]==1 and not acquired)
local function runtimeEnvelope(action)
    local input=provider()
    return {schema=schema,index=input.nextSlot,runtime=input.runtime,owner=owner,fence=1,
        nextChallenge=input.nextChallenge,ticket=token(input.nextSlot),ackTicket=zero,action=action,
        guid=input.guid,build=input.build,deadlineMillis=2000,budget=10,code="return 42"}
end
pending=runtimeEnvelope("bind")
assert(ns.SlotRuntime.Wake() and #loaded==2 and not acquired)
local function reload()reloads=reloads+1;return true end
pending=runtimeEnvelope("run")
assert(not ns.SlotRuntime.Reload(reload) and #loaded==3 and reloads==0 and not acquired)
pending=runtimeEnvelope("reload")
assert(ns.SlotRuntime.Reload(reload) and #loaded==4 and reloads==1 and not acquired)

local function loadAddon(file)
    assert(loadfile(bridge.."/../"..file..".lua"))("Lychee Dev",ns)
end
ns.Startup={ready=true}
ns.Persistence.BridgeEnabled=function() return true end
loadAddon("Core/Controls")
assert(ns.Controls.Handle("status").transport==schema)
loadAddon("Core/Locale")
assert(ns.L.AUTO_REPORT_HISTORY_LIMIT:find("state/live",1,true))
loadAddon("Core/Locale_enUS")
assert(ns.L.AUTO_REPORT_HISTORY_LIMIT:find("state/live",1,true))
loadAddon("Core/Serializer")
local bad=newproxy(true)
getmetatable(bad).__tostring=function() error("bad tostring") end
local values={[bad]=bad, other=21}
for _,serialize in ipairs({ns.Serializer.Serialize,ns.Serializer.SerializeForExport}) do
    assert(serialize(bad)=="<userdata>")
    local text=serialize(values)
    assert(text:find("<userdata>",1,true) and text:find("21",1,true))
end
local event,handler
_G.CreateFrame=function()
    return {RegisterEvent=function(_,e) event=e end,
        UnregisterEvent=function(_,e) assert(event==e);event=nil end,
        SetScript=function(_,_,callback) handler=callback end}
end
_G.GetTime=function() return 1 end
_G.hooksecurefunc=function() end
ns.ObjectInspector={ResolveFunctionTarget=function() return true,{},"f" end}
loadAddon("Core/Safety")
loadAddon("Modules/FunctionTrace")
assert(ns.FunctionTrace.Start("f") and event=="PLAYER_REGEN_DISABLED")
ns.FunctionTrace.Stop()
assert(not event and not handler)
assert(ns.FunctionTrace.Start("f") and event and handler)
handler()
assert(not event and not handler and not ns.FunctionTrace.IsRunning())

loadAddon("Modules/AutomationHistory")
loadAddon("Bridge/ProbeExecution")
loadAddon("Bridge/SlotRuntime")
assert(ns.SlotRuntime.Start())
pending=runtimeEnvelope("bind")
assert(ns.SlotRuntime.Wake())
pending=runtimeEnvelope("run")
pending.code="local api=...; api:OnCleanup(function() error('cleanup') end); return 73"
assert(ns.SlotRuntime.Wake())
local history=ns.AutomationHistory.List()
local last=history[#history]
assert(last.status=="cleanup_failed" and not last.pending and last.probeStatus=="completed")
assert(last.reportBody:find('"resourcesReleased":false',1,true) and last.reportBody:find("73",1,true))
