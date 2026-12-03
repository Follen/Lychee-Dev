local _, ns = ...

local SCHEMA="Lycheedev mailbox protocol v2"
local ZERO=string.rep("0",32)
local LIMIT,RING=128,16
local function safe(v)return not (issecretvalue and issecretvalue(v))end
local function plain(v)return safe(v) and type(v)=="table" and getmetatable(v)==nil end
local function integer(v,min,max)return type(v)=="number" and v>=min and v<=max and v%1==0 end

ns.SlotProtocol={Count=LIMIT,Schema=SCHEMA,Create=function(adapter)
    local wire=ns.MemoryProtocol
    assert(plain(adapter) and wire.Token(adapter.runtime),"invalid slot adapter")
    local mailbox,owner,fence,active,descriptor
    local cursor,sequence,diagnosticSequence=1,0,0
    local receipts,bodies,bodyOrder={schema=SCHEMA},{schema=SCHEMA},{}
    local errors,events={},{}
    local nextChallenge,inCombat,reloadRequired=nil,false,false
    local api={}
    local function rotate()
        -- Random prefix plus the physical slot cursor keeps challenges unique
        -- within a runtime even if the client's random generator repeats.
        nextChallenge=string.format("%04x%04x%04x%04x%04x%04x%04x%04x",
            math.random(0,65535),math.random(0,65535),math.random(0,65535),math.random(0,65535),
            math.random(0,65535),math.random(0,65535),math.random(0,65535),cursor)
    end
    rotate()
    local function record(ticket,kind,seq,value,limit)
        local text,reason=adapter.encode(value,limit)
        if not text then return nil,reason end
        return wire.Encode(ticket,adapter.runtime,ticket,kind,1,seq,text)
    end
    local function publishDiagnostics()
        if not mailbox then return end
        local errorRecord=record(adapter.runtime,7,diagnosticSequence,errors,8192)
        local eventRecord=record(adapter.runtime,8,diagnosticSequence,events,8192)
        rawset(mailbox,"errors",errorRecord)
        rawset(mailbox,"events",eventRecord)
        rawset(mailbox,"diagnostics",{errors=errorRecord,events=eventRecord})
    end
    function api.Note(stage,reason,index)
        diagnosticSequence=diagnosticSequence+1
        local ring=reason and errors or events
        if #ring==RING then table.remove(ring,1) end
        ring[#ring+1]={sequence=diagnosticSequence,stage=stage,reason=reason or "",slot=index}
        publishDiagnostics()
    end
    local function actor()
        local a=adapter.actor()
        if not plain(a) or not safe(a.guid) or not safe(a.character) or not safe(a.realm)
            or type(a.guid)~="string" or type(a.character)~="string" or type(a.realm)~="string" then return nil end
        return a
    end
    function api.InputIdentity()
        local a=actor();if not a then return nil end
        return {runtime=adapter.runtime,owner=owner or "",fence=fence or 0,nextSlot=cursor,
            nextChallenge=nextChallenge,guid=a.guid,build=adapter.build,character=a.character,realm=a.realm}
    end
    function api.Describe()
        local state=api.InputIdentity();if not state then return nil end
        state.nextChallenge=nil
        state.schema,state.release,state.product,state.slots,state.inventory=SCHEMA,adapter.release,adapter.product,LIMIT,adapter.inventory
        state.running=active~=nil
        state.inCombat=inCombat==true
        state.reloadRequired=reloadRequired==true
        descriptor=record(adapter.runtime,1,sequence,state,4096)
        if mailbox then
            rawset(mailbox,"identity",descriptor)
            rawset(mailbox,"state",descriptor)
        end
        return descriptor
    end
    function api.ObserveCombat(value)
        if value~=inCombat then inCombat=value;api.Describe() end
    end
    function api.AttachMailbox(publication)
        assert(plain(publication) and publication.schema==SCHEMA and publication.runtime==adapter.runtime
            and publication.release==adapter.release,"invalid slot mailbox")
        mailbox=publication
        rawset(mailbox,"receipts",{schema=SCHEMA})
        rawset(mailbox,"bodies",{schema=SCHEMA})
        for ticket,head in pairs(receipts) do rawset(mailbox.receipts,ticket,head) end
        for ticket,body in pairs(bodies) do rawset(mailbox.bodies,ticket,body) end
        api.Describe()
        publishDiagnostics()
    end
    local function publish(ticket,status,extra)
        local value={ticket=ticket,runtime=adapter.runtime,state=status,owner=owner or "",fence=fence or 0}
        for key,item in pairs(extra or {}) do value[key]=item end
        local head=assert(record(ticket,2,sequence,value,4096))
        receipts[ticket]=head
        if mailbox then rawset(mailbox.receipts,ticket,head) end
        return head
    end
    local function removeBody(ticket)
        bodies[ticket]=nil
        if mailbox then rawset(mailbox.bodies,ticket,nil) end
        for i,retained in ipairs(bodyOrder) do
            if retained==ticket then table.remove(bodyOrder,i);break end
        end
    end
    local function finish(op,ok,value,metadata)
        if active~=op then return end
        active=nil
        local clean=not metadata or metadata.resourcesReleased~=false
        if not clean then reloadRequired=true end
        local report={ok=ok,resourcesReleased=clean,logs=metadata and metadata.logs}
        if ok then report.result=value else report.error=value end
        local text=adapter.encode(report,524288)
        if not text then
            ok=false;text=assert(adapter.encode({ok=false,error="report_encoding_failed",resourcesReleased=clean},4096))
        end
        local ticket=op.envelope.ticket
        if #bodyOrder==RING then removeBody(bodyOrder[1]) end
        bodyOrder[#bodyOrder+1]=ticket
        local body=assert(wire.Encode(ticket,adapter.runtime,ticket,3,1,sequence,text))
        bodies[ticket]=body
        if mailbox then rawset(mailbox.bodies,ticket,body) end
        publish(ticket,"reported",{reportBytes=#text,reportChecksum=wire.Checksum(text)})
        api.Note(ok and "reported" or "probe_failed",not ok and "probe_failed" or nil,op.envelope.index)
        op.state,op.payload,op.ok="reported",text,ok
        if adapter.observe then
            pcall(adapter.observe,op)
            op.state=report.resourcesReleased and "released" or "cleanup_failed"
            pcall(adapter.observe,op)
        end
        if adapter.activity then pcall(adapter.activity,"idle",ticket) end
        api.Describe()
    end
    local function reject(reason,index)
        api.Note("rejected",reason,index)
        return nil,reason
    end
    function api.Receive(index,e,route)
        if index~=cursor or cursor>LIMIT then return reject("slot_index_invalid",index) end
        cursor=cursor+1 -- Load-on-demand consumes the physical slot even for inert payloads.
        if not plain(e) then return reject(e==nil and "slot_empty" or "slot_envelope_invalid",index) end
        for _,key in ipairs({"schema","index","runtime","owner","fence","nextChallenge","ticket",
            "ackTicket","action","guid","build","deadlineMillis","budget","code"}) do
            if not safe(e[key]) then return reject("slot_secret_envelope",index) end
        end
        if e.schema~=SCHEMA or e.index~=index or e.runtime~=adapter.runtime
            or not wire.Token(e.owner) or e.owner==ZERO or not wire.Token(e.ticket) or e.ticket==ZERO
            or not wire.Token(e.ackTicket) or not integer(e.fence,1,9007199254740991) then
            return reject("slot_envelope_invalid",index)
        end
        local now=adapter.clock()
        local a=actor()
        if not now or not integer(e.deadlineMillis,1,9007199254740991) or now>=e.deadlineMillis
            or not a or e.guid~=a.guid or e.build~=adapter.build then return reject("slot_target_changed",index) end
        if e.nextChallenge~=nextChallenge or receipts[e.ticket] then return reject("slot_challenge_stale",index) end
        if active then return reject("slot_busy",index) end
        if (e.action=="reload")~=(route=="reload") then return reject("slot_action_mismatch",index) end
        if e.action=="bind" then
            if owner and (owner~=e.owner or fence~=e.fence) then return reject("slot_owner_busy",index) end
        elseif owner~=e.owner or fence~=e.fence then return reject("slot_owner_mismatch",index)
        elseif e.action~="run" and e.action~="reload" then return reject("slot_action_invalid",index) end

        rotate()
        sequence=sequence+1
        if adapter.refresh then adapter.refresh() end
        if e.ackTicket~=ZERO then removeBody(e.ackTicket) end
        if e.action=="reload" then
            api.Note("reload_accepted",nil,index)
            return publish(e.ticket,"reload_accepted"),"reload"
        end
        if index==LIMIT then
            api.Note("rejected","slot_reload_reserved",index)
            return publish(e.ticket,"rejected",{reason="slot_reload_reserved"})
        end
        if reloadRequired then
            api.Note("rejected","runtime_cleanup_reload_required",index)
            return publish(e.ticket,"rejected",{reason="runtime_cleanup_reload_required"})
        end
        if e.action=="bind" then
            owner,fence=e.owner,e.fence
            api.Describe()
            api.Note("bound",nil,index)
            return publish(e.ticket,"bound")
        end
        local ticket=e.ticket
        if type(e.code)~="string" or #e.code<1 or #e.code>262144 or e.code:byte(1)==27
            or not integer(e.budget,1,120) then
            return publish(ticket,"rejected",{reason="slot_code_invalid"})
        end
        local fn,reason=adapter.compile(e.code)
        local op={envelope={ticket=ticket,nonce=ticket,index=index,codeBytes=#e.code,
            codeChecksum=wire.Checksum(e.code)},state="running"}
        active=op
        local inputReleased=false
        local ready=pcall(function()
            if adapter.releaseInput then adapter.releaseInput() end
            inputReleased=true
            publish(ticket,"running")
            api.Describe()
            if adapter.activity then adapter.activity("running",ticket) end
        end)
        if not ready then
            finish(op,false,"probe_setup_failed",{resourcesReleased=inputReleased})
            return receipts[ticket]
        end
        if not fn then finish(op,false,reason);return receipts[ticket] end
        local called,execution=pcall(adapter.execute,fn,e.budget,function(ok,value,metadata)finish(op,ok,value,metadata)end)
        if not called then finish(op,false,"probe_execute_failed")
        elseif active==op then op.execution=execution end
        return receipts[ticket]
    end
    function api.NextSlot()return cursor end
    function api.Close()
        if active and active.execution then active.execution:Cancel() end
    end
    function api.Snapshot()
        return {descriptor=descriptor,owner=owner,fence=fence}
    end
    return api
end}
