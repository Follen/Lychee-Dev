local _, ns = ...

local engine,receiving,inputLease,expectedSlot,mailbox,runtimeToken,actorGuid
local slotReloadRequired,slotEnableSavePending=false,false
local route,reloadAccepted
local LIMIT=ns.SlotProtocol.Count
local zero=string.rep("0",32)
-- Latest private callback outcome only. This is diagnostic data, never a
-- receipt, receive capability, owner decision or retry authorization.
local attemptSequence,attemptActive,attemptReceived,lastAttempt=0,false,false,nil
local attemptReasons={slot_input_not_ready=true,input_protection_not_ready=true,input_protection_busy=true,
    input_protection_unavailable=true,input_protection_timer_unavailable=true,slot_exhausted=true,
    slot_loader_no_dispatch=true,slot_inventory_incomplete=true,slot_load_failed=true,slot_addon_disabled=true,slot_wake_failed=true}
local function noteAttempt(stage,reason,slot)
    if not attemptActive or not runtimeToken or not engine then return end
    if reason and not attemptReasons[reason] then
        reason=type(reason)=="string" and reason:match("^slot_inventory_incomplete:") and "slot_inventory_incomplete" or "slot_wake_rejected"
    end
    if stage=="load_failed" or stage=="no_dispatch" or stage=="exception" or stage=="rejected" then engine.Note(stage,reason,slot or engine.NextSlot()) end
    lastAttempt={schema=ns.SlotProtocol.Schema,runtime=runtimeToken,attemptSeq=attemptSequence,
        slot=slot or engine.NextSlot(),stage=stage,reason=reason or "",received=attemptReceived}
end
local function attemptSnapshot()
    if not lastAttempt then return nil end
    return {schema=lastAttempt.schema,runtime=lastAttempt.runtime,attemptSeq=lastAttempt.attemptSeq,
        slot=lastAttempt.slot,stage=lastAttempt.stage,reason=lastAttempt.reason,received=lastAttempt.received}
end
local function releaseInput()
    receiving=false
    if inputLease then ns.InputProtection.Release(inputLease);inputLease=nil end
end
local function protectInput()
    if receiving then return true end
    local reason
    inputLease,reason=ns.InputProtection.Acquire(2,releaseInput,true)
    if not inputLease then return nil,reason end
    receiving=true
    return true
end
local function activity(state,ticket)
    if not ns.ActivityView then return end
    if state=="idle" then ns.ActivityView.Finish(ticket)
    elseif state=="collecting" and ns.ActivityView.Collecting then ns.ActivityView.Collecting(ticket)
    else ns.ActivityView.Begin(ticket) end
end
local function publishMailbox(runtime)
    if not mailbox then
        mailbox={schema=ns.SlotProtocol.Schema,release=ns.Release,runtime=runtime,receipts={},bodies={}}
        engine.AttachMailbox(mailbox)
    end
    ns.Mailbox=mailbox
    return mailbox
end
local function managedSlot(name,index)
    return ns.Compat.GetAddOnMetadata(name,"X-Lychee-Slot")==tostring(index)
        and ns.Compat.GetAddOnMetadata(name,"Version")==ns.Release
        and ns.Compat.GetAddOnMetadata(name,"X-Lychee-Transport")==ns.SlotProtocol.Schema
end
local function saveEnabledSlots()
    if not slotEnableSavePending then return true end
    local saved,failure=ns.Compat.SaveInputSlots()
    if not saved then return nil,failure end
    slotReloadRequired,slotEnableSavePending=true,false
    return true
end
local function start()
    local current=ns.Persistence.Current()
    if not current or current.options.bridgeEnabled==false then return true end
    if engine then
        local publication=publishMailbox(runtimeToken)
        if ns.InputState then ns.InputState.Start(engine.InputIdentity,publication) end
        return true
    end
    -- A new engine owns a new publication table. Never keep an older engine's
    -- public mailbox visible while rebuilding or when startup fails.
    ns.Mailbox=nil
    local state,reason=ns.Persistence.Bridge();if not state then return nil,reason end
    local build;build,reason=ns.Platform.ObserveBuild();if not build then return nil,reason end
    local actor;actor,reason=ns.Platform.ObserveActor();if not actor then return nil,reason end
    actorGuid=actor.guid
    local epoch=state.memoryEpoch or 0
    if (issecretvalue and issecretvalue(epoch)) or type(epoch)~="number" or epoch<0 or epoch%1~=0 or epoch>=4294967295 then return nil,"slot_epoch_invalid" end
    local clock=ns.Compat.MonotonicSeconds();if not clock or clock>=4294967295 then return nil,"slot_clock_unavailable" end
    -- A reload-persisted generation plus runtime clock and random suffix. The
    -- CLI additionally binds the OS process creation identity and fresh nonce.
    -- This token is an accidental-replay discriminator, not a secret/password.
    state.memoryEpoch=epoch+1
    local runtime=string.format("%08x%08x%04x%04x%04x%04x",epoch+1,math.floor(clock),math.random(0,65535),math.random(0,65535),math.random(0,65535),math.random(0,65535))
    runtimeToken=runtime
    local available,enableFailure=0,nil
    for i=1,LIMIT do
        local name=string.format("Lychee Dev Slot %02d",i)
        if managedSlot(name,i) then
            available=available+1
            local changed,failure=ns.Compat.EnsureInputSlotEnabled(name,actor.guid)
            if changed then slotEnableSavePending=true elseif changed==nil then enableFailure=enableFailure or failure end
        end
    end
    -- Keep a failed batch pending. The INPUT sampler retries it and blocks
    -- readiness until saving succeeds.
    saveEnabledSlots()
    if enableFailure then return nil,enableFailure end
    ns.AutomationHistory.Begin(runtime,{character=actor.character,realm=actor.realm,guid=actor.guid,build=build.build,product=build.product})
    engine=ns.SlotProtocol.Create({runtime=runtime,build=build.build,product=build.product,release=ns.Release,inventory=available,
        clock=function()local t=ns.Compat.MonotonicSeconds();return t and math.floor(t*1000) end,
        refresh=function()if ns.InputState then ns.InputState.Refresh() end end,
        actor=function()
            local current=ns.Platform.ObserveActor()
            if current and current.guid==actor.guid then return current end
        end,encode=ns.CaptureWriter.Encode,
        compile=function(code)return loadstring(code,"=LycheeMemoryProbe")end,
        execute=ns.ProbeExecution.Run,releaseInput=releaseInput,activity=activity,observe=ns.AutomationHistory.Observe})
    engine.Describe()
    local current=ns.Persistence.Current()
    if current and current.options.bridgeEnabled~=false then
        local publication=publishMailbox(runtime)
        if ns.InputState then ns.InputState.Start(engine.InputIdentity,publication) end
    end
    return true
end
local function ensureSlotEnabled(index)
    if not actorGuid or type(index)~="number" or index<1 or index>LIMIT then return true end
    local name=string.format("Lychee Dev Slot %02d",index)
    if not managedSlot(name,index) then return nil,"slot_inventory_incomplete" end
    local changed,failure=ns.Compat.EnsureInputSlotEnabled(name,actorGuid)
    if changed==nil then return nil,failure end
    if changed then slotEnableSavePending=true end
    local saved,saveFailure=saveEnabledSlots()
    if not saved then return nil,saveFailure end
    return not slotReloadRequired,slotReloadRequired and "slot_reload_required" or nil
end
local function inventory()
    for i=1,LIMIT do
        local name=string.format("Lychee Dev Slot %02d",i)
        if not managedSlot(name,i) then return nil,"slot_inventory_incomplete:"..i end
    end
    return true
end
local function wake()
    local state=ns.Persistence.Current()
    if not state or state.options.bridgeEnabled==false then return nil,"slot_disabled" end
    attemptActive=attemptSequence<9007199254740991
    if attemptActive then attemptSequence=attemptSequence+1;attemptReceived=false;lastAttempt=nil end
    local ok,reason=start();if not ok then return nil,reason end
    noteAttempt("entered")
    if ns.Platform.ObserveInputState(ns.FocusBindings and ns.FocusBindings.Ready())~=true then return nil,"slot_input_not_ready" end
    ok,reason=inventory();if not ok then return nil,reason end
    if slotEnableSavePending then return nil,"slot_enable_save_failed" end
    state.options.bridgeEnabled=true -- Explicit wake opts in; explicit off stays off.
    ok,reason=protectInput();if not ok then releaseInput();return nil,reason end
    local index=engine.NextSlot()
    if index>LIMIT then return nil,"slot_exhausted" end
    expectedSlot=index
    noteAttempt("loading",nil,index)
    local loaded,failure=ns.Compat.LoadInputSlot(string.format("Lychee Dev Slot %02d",index))
    expectedSlot=nil
    if not loaded then
        if failure=="slot_addon_disabled" then ensureSlotEnabled(index) end
        noteAttempt("load_failed",failure=="slot_addon_disabled" and failure or "slot_load_failed",index)
        return nil,failure
    end
    if not attemptReceived then noteAttempt("no_dispatch","slot_loader_no_dispatch",index);return nil,"slot_loader_no_dispatch" end
    releaseInput()
    engine.Describe()
    return true
end
local function guardedWake(action)
    attemptActive=false
    route,reloadAccepted=action,false
    local ok,result,reason=pcall(wake)
    if attemptActive then
        if not ok then noteAttempt("exception","slot_wake_failed",lastAttempt and lastAttempt.slot)
        elseif not result and (not lastAttempt or lastAttempt.stage=="entered" or lastAttempt.stage=="loading") then
            noteAttempt("rejected",reason,lastAttempt and lastAttempt.slot)
        end
    end
    attemptActive=false
    expectedSlot,route=nil,nil
    releaseInput()
    if ns.InputState then ns.InputState.Refresh() end
    if not ok then return nil,"slot_wake_failed" end
    return result,reason,reloadAccepted
end
local function close()
    releaseInput()
    if engine then engine.Close() end
    ns.InputProtection.Cancel()
    if ns.InputState then ns.InputState.Refresh() end
end
ns.SlotRuntime={
    Start=start,Wake=guardedWake,Close=close,
    Reload=function(reload)
        if not engine or not ns.Mailbox then return reload() end
        local ok,reason,accepted=guardedWake("reload")
        if not ok or not accepted then return nil,reason or "slot_reload_not_authorized" end
        return reload()
    end,
    IsActive=function()return ns.InputProtection.IsActive()end,
    InputDiagnostic=attemptSnapshot,
    SlotReloadRequired=function()return slotReloadRequired end,
    CheckNextSlot=function()
        if not engine then return true end
        return ensureSlotEnabled(engine.NextSlot())
    end,
    Receive=function(index,envelope)
        if not engine or index~=expectedSlot then return nil,"slot_not_requested" end
        attemptReceived=true
        noteAttempt("received",nil,index)
        local record,result=engine.Receive(index,envelope,route)
        reloadAccepted=record~=nil and result=="reload"
        return record,result
    end,
    ObserveCombat=function(inCombat)if engine then engine.ObserveCombat(inCombat) end end,
    Snapshot=function()return engine and engine.Snapshot()end,
}
