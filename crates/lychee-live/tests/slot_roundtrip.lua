assert(_VERSION=="Lua 5.1")
local ns={}
for _,file in ipairs({"CaptureWriter","MemoryProtocol","SlotProtocol"}) do
    assert(loadfile(arg[1] .. "/" .. file .. ".lua"))("Lychee Dev",ns)
end

-- Use a deterministic fixture challenge with the real production rotation.
math.random=function()return 0 end
local runtime,owner=string.format("%032x",1),string.format("%032x",2)
local zero=string.rep("0",32)
local schema=ns.SlotProtocol.Schema
local mailbox={schema=schema,runtime=runtime,release="fixture"}
local engine=ns.SlotProtocol.Create({
    runtime=runtime,release="fixture",build="42",product="fixture",inventory=128,
    clock=function()return 1500 end,
    actor=function()return {guid="Player-1",character="offline",realm="fixture"} end,
    encode=ns.CaptureWriter.Encode,compile=loadstring,
    execute=function(fn,_,done)done(true,fn())end,
})
engine.AttachMailbox(mailbox)
assert(engine.Receive(1,{schema=schema,index=1,action="bind",runtime=runtime,owner=owner,fence=1,
    guid="Player-1",build="42",nextChallenge=engine.InputIdentity().nextChallenge,
    ticket=string.format("%032x",7),ackTicket=zero,deadlineMillis=2500}))
assert(loadfile(arg[2]))()
local envelope=assert(LycheeDevSlotEnvelope)
assert(engine.Receive(2,envelope))
for path,data in pairs({[arg[3]]=mailbox.receipts[envelope.ticket],[arg[4]]=mailbox.bodies[envelope.ticket]}) do
    local file=assert(io.open(path,"wb"))
    assert(file:write(data))
    assert(file:close())
end
