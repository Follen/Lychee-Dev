local dispatch=...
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
        local r=pack(dispatch(path,boot,...))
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
return wrap,clear
