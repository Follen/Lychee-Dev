-- Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/timer_processing.rs, GPL-3.0-only).
local host=...
local pack=function(...) return {n=select("#",...),...} end
local function location(path)
    local ns,key=path:match("^([^.]+)%.(.+)$")
    if not ns then return _G,path end
    if not _G[ns] then _G[ns]={} end
    return _G[ns],key
end
local wrappers={}
local function wrap(path,boot)
    local t,k=location(path)
    if wrappers[path] then t[k]=wrappers[path].fn;return end
    local original=t[k]
    assert(boot or original==nil,"cannot replace an unregistered function")
    local function dispatcher(...)
        local r=pack(host.stub(path,...))
        if r[1] then return unpack(r,2,r.n) end
        if original then return original(...) end
    end
    wrappers[path]={fn=dispatcher,original=original}
    t[k]=dispatcher
end
local function clear(path)
    local w=wrappers[path]
    if w and not w.original then local t,k=location(path);if t[k]==w.fn then t[k]=nil end end
end
local function install(path)
    local t,k=location(path)
    t[k]=function(...) return host.query(path,...) end
    if path:find("^C_") then wrap(path,true) end
end
for path in ("GetTime debugprofilestop GetLocale GetBuildInfo InCombatLockdown UnitExists UnitName UnitGUID UnitClass UnitHealth UnitHealthMax UnitPower UnitPowerMax UnitLevel C_UnitAuras.GetAuraDataByIndex C_UnitAuras.GetAuraDataByAuraInstanceID C_Spell.GetSpellName C_Texture.GetAtlasInfo C_Texture.GetAtlasExists C_UIColor.GetColors C_UI.GetUIParent C_UI.GetWorldFrame C_UI.Reload BreakUpLargeNumbers C_CVar.GetCVar C_CVar.GetCVarBool C_CVar.GetCVarDefault C_CVar.RegisterCVar C_CVar.SetCVar C_AddOns.LoadAddOn C_AddOns.IsAddOnLoaded C_AddOns.GetAddOnMetadata C_AddOns.GetNumAddOns C_AddOns.GetAddOnInfo C_AddOns.GetAddOnDependencies C_AddOns.GetAddOnOptionalDependencies C_AddOns.IsAddOnLoadable C_AddOns.IsAddOnLoadOnDemand C_AddOns.GetAddOnEnableState C_XMLUtil.GetTemplateInfo"):gmatch("%S+") do install(path) end
-- Install dispatchers before any addon can cache a native function.
for _,ns in ipairs({"C_EncodingUtil","C_StringUtil","C_DateAndTime","C_ChatInfo"}) do
    for key,fn in pairs(_G[ns]) do if type(fn)=="function" then wrap(ns.."."..key,true) end end
end
ReloadUI=C_UI.Reload
GetCVar,SetCVar,GetCVarBool=C_CVar.GetCVar,C_CVar.SetCVar,C_CVar.GetCVarBool
LoadAddOn,IsAddOnLoaded=C_AddOns.LoadAddOn,C_AddOns.IsAddOnLoaded
function Mixin(object,...) for i=1,select("#",...) do local mixin=select(i,...);for k,v in pairs(mixin) do object[k]=v end end;return object end
function CreateFromMixins(...) return Mixin({},...) end
function CopyTable(source,shallow)
    local copy={};for k,v in pairs(source) do copy[k]=(not shallow and type(v)=="table") and CopyTable(v) or v end;return copy
end
function scrubsecretvalues(...) local result=pack(...);for i=1,result.n do if issecretvalue(result[i]) then result[i]=nil end end;return unpack(result,1,result.n) end
local now=GetTime
local pending={}
C_Timer={}
local function timer(delay,fn,count,after)
    assert(type(fn)=="function" and type(delay)=="number" and delay>=0 and delay<math.huge,"invalid timer")
    local t={due=now()+delay,delay=delay,fn=fn,count=count,after=after}
    function t:Cancel() self.cancelled=true end
    function t:IsCancelled() return not not self.cancelled end
    table.insert(pending,t);return t
end
function C_Timer.After(delay,fn) timer(delay,fn,1,true) end
function C_Timer.NewTimer(delay,fn) return timer(delay,fn,1,false) end
function C_Timer.NewTicker(delay,fn,count) return timer(delay,fn,count,false) end
local function tick()
    local active=pending;pending={}
    local failure
    for _,t in ipairs(active) do
        if not t.cancelled then
            if t.due<=now() then
                if t.count then t.count=t.count-1 end
                local ok,err
                if t.after then ok,err=pcall(t.fn) else ok,err=pcall(t.fn,t) end
                if not ok and not failure then failure=err end
                if not t.cancelled and (not t.count or t.count>0) then t.due=t.due+t.delay;table.insert(pending,t) end
            else table.insert(pending,t) end
        end
    end
    if failure then error(failure) end
end
UISpecialFrames = UISpecialFrames or {}
return wrap,clear,tick
