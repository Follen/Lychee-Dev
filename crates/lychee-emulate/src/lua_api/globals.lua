-- Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/timer_processing.rs, GPL-3.0-only).
local host=...
local globals = getmetatable(_G) or {}
if host.offline and not globals.__index then
    globals.__index = function(t, key)
        if type(key) == "string" and key:match("^[A-Z][A-Z0-9_]+$") then
            local value = host.globalString(key)
            if value then rawset(t, key, value) end
            return value
        end
    end
    setmetatable(_G, globals)
end
-- FrameXML accepts either a global name or the function itself.
local call_secure = securecall
function securecall(target, ...)
    if type(target) == "string" then target = _G[target] end
    return call_secure(target, ...)
end
local base_xpcall=xpcall
-- WoW forwards extra arguments to the protected function.
function xpcall(fn, handler, ...)
    if select("#",...)==0 then return base_xpcall(fn, handler) end
    local args={n=select("#",...),...}
    return base_xpcall(function() return fn(unpack(args,1,args.n)) end,handler)
end
local pack=function(...) return {n=select("#",...),...} end
for name in ("LocalizedClassList IsWindowsClient IsMacClient GetExpansionLevel GetAccountExpansionLevel GetServerExpansionLevel GetClientDisplayExpansionLevel GetZoneText GetRealZoneText GetSubZoneText GetMinimapZoneText GetScreenWidth GetScreenHeight IsLoggedIn IsEncounterInProgress GetTime GetTimePreciseSec debugprofilestop InCombatLockdown GetLocale GetBuildInfo GetInventoryItemID GetQuestUiMapID BreakUpLargeNumbers UnitExists UnitName UnitGUID UnitHealth UnitHealthMax UnitPower UnitPowerMax UnitLevel UnitClass"):gmatch("%S+") do
    _G[name]=function(...) return host.query(name,...) end
end
ReloadUI=C_UI.Reload
IsPlayerInWorld=IsLoggedIn
GetNormalizedRealmName=GetRealmName
function UnitFullName(unit) local name=UnitName(unit);if name then return name,GetRealmName() end end
function UnitIsUnit(a,b) local guid=UnitGUID(a);return guid~=nil and guid==UnitGUID(b) end
function FillLocalizedClassList(target,female) for token,name in pairs(LocalizedClassList(female)) do target[token]=name end end
local gamepadCursor=false
function SetGamePadCursorControl(enabled) gamepadCursor=not not enabled end
function IsGamePadCursorControlEnabled() return gamepadCursor end
CanAutoSetGamePadCursorControl=C_GamePad.IsEnabled
Clamp=math.clamp
UnitNameUnmodified=UnitName
GetCVarBitfield, SetCVarBitfield = C_CVar.GetCVarBitfield, C_CVar.SetCVarBitfield
GetCVar,SetCVar,GetCVarBool=C_CVar.GetCVar,C_CVar.SetCVar,C_CVar.GetCVarBool
function RegisterStaticConstants(constants)
    assert(type(constants) == "table", "expected static constants table")
    host.registerConstants(constants)
end
LoadAddOn,IsAddOnLoaded=C_AddOns.LoadAddOn,C_AddOns.IsAddOnLoaded
function Mixin(object,...) for i=1,select("#",...) do local mixin=select(i,...);for k,v in pairs(mixin) do object[k]=v end end;return object end
function CreateFromMixins(...) return Mixin({},...) end
function CopyTable(source,shallow)
    local copy={};for k,v in pairs(source) do copy[k]=(not shallow and type(v)=="table") and CopyTable(v) or v end;return copy
end
function scrubsecretvalues(...) local result=pack(...);for i=1,result.n do if issecretvalue(result[i]) then result[i]=nil end end;return unpack(result,1,result.n) end
table.wipe = table.wipe or function(t) for k in pairs(t) do t[k]=nil end; return t end
table.count = table.count or function(t) local n=0; for _ in pairs(t) do n=n+1 end; return n end
table.isempty = table.isempty or function(t) return next(t)==nil end
table.indexof = table.indexof or function(t,v) for i=1,#t do if t[i]==v then return i end end end
table.contains = table.contains or function(t,v) for _,value in pairs(t) do if value==v then return true end end;return false end
table.removevalue = table.removevalue or function(t,v)
    for i=#t,1,-1 do if t[i]==v then table.remove(t,i) end end
end
table.removeunordered = table.removeunordered or function(t,i)
    local old=t[i]; t[i]=t[#t]; t[#t]=nil; return old
end
table.keys = table.keys or function(t) local result={}; for k in pairs(t) do result[#result+1]=k end; return result end
table.values = table.values or function(t) local result={}; for _,v in pairs(t) do result[#result+1]=v end; return result end
wipe = table.wipe
tinsert, tremove = table.insert, table.remove
string.join, string.split, string.splittable, string.trim = strjoin, strsplit, strsplittable, strtrim
format, strmatch, strgsub = string.format, string.match, string.gsub
local defaultErrorHandler = function(message) host.luaError(tostring(message)) end
local errorHandler = defaultErrorHandler
function geterrorhandler() return errorHandler end
function seterrorhandler(fn) assert(type(fn) == "function"); errorHandler=fn end
function CreateSecureDelegate(fn)
    if not issecure() then return end
    assert(type(fn) == "function", "function expected")
    return function(...) return securecallfunction(fn, ...) end
end
local excludedLocations = {}
function AddSourceLocationExclude(file) excludedLocations[file] = true end
local stringify = tostring
function print(...)
    local parts = {}
    for i = 1, select("#", ...) do parts[i] = stringify(select(i, ...)) end
    host.print(table.concat(parts, "\t"))
end
function getprinthandler() return print end
function GetPhysicalScreenSize() return host.query("GetScreenWidth"), host.query("GetScreenHeight") end
UISpecialFrames = UISpecialFrames or {}
SlashCmdList = {}
local function slash(command)
    local alias, arguments = command:match("^%s*(/%S+)%s*(.-)%s*$")
    if not alias then return false end
    local cached = hash_SlashCmdList and hash_SlashCmdList[alias:upper()]
    if cached then
        cached(arguments, DEFAULT_CHAT_FRAME)
        return true
    end
    for key, callback in pairs(SlashCmdList) do
        local i = 1
        while type(_G["SLASH_" .. key .. i]) == "string" do
            if _G["SLASH_" .. key .. i]:lower() == alias:lower() then
                callback(arguments, DEFAULT_CHAT_FRAME)
                return true
            end
            i = i + 1
        end
    end
    return false
end
-- Callback lists use copy-on-write so callbacks can unregister during dispatch.
local callbacks = {}
local function setCallback(event, fn, unit, add)
    assert(type(event) == "string" and event ~= "", "invalid callback event")
    local invoke = host.eventContainerInvoker(fn)
    assert(type(fn) == "function" or invoke, "expected a callback function")
    local nextList = {}
    local present = false
    for _, entry in ipairs(callbacks[event] or {}) do
        local matches = entry.fn == fn and entry.unit == unit
        present = present or matches
        if add or not matches then nextList[#nextList+1] = entry end
    end
    if add and not present then nextList[#nextList+1] = {fn=fn, unit=unit, invoke=invoke} end
    callbacks[event] = nextList
end
if WOW_PROJECT_ID == WOW_PROJECT_MAINLINE or WOW_PROJECT_ID == WOW_PROJECT_CAMELOT or WOW_PROJECT_ID == WOW_PROJECT_WRATH_CLASSIC then
    function RegisterEventCallback(event,fn) setCallback(event,fn,nil,true);return true end
    function UnregisterEventCallback(event,fn) setCallback(event,fn,nil,false) end
    function RegisterUnitEventCallback(event,fn,unit)
        assert(type(unit)=="string" and unit~="", "expected a unit token")
        setCallback(event,fn,unit,true)
    end
    function UnregisterUnitEventCallback(event,fn,unit) setCallback(event,fn,unit,false) end
end
local function dispatchCallbacks(event,...)
    local list = callbacks[event]
    if list then
        local firstErr
        for _,entry in ipairs(list) do
            if entry.unit == nil or entry.unit == (...) then
                local ok = xpcall(function(...)
                    if entry.invoke then entry.invoke(entry.fn, nil, ...) else entry.fn(nil, ...) end
                end, function(msg)
                    if firstErr == nil then firstErr = msg end
                    return geterrorhandler()(msg)
                end, ...)
                if not ok and firstErr == nil then firstErr = "event callback error" end
            end
        end
        if firstErr ~= nil then error(firstErr, 0) end
    end
end
return slash,dispatchCallbacks
