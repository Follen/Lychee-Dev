local dispatch=...
local pack=function(...) return {n=select("#",...),...} end
local function location(path)
    local ns,key=path:match("^([^.]+)%.(.+)$")
    if not ns then return _G,path end
    if not _G[ns] then _G[ns]={} end
    return _G[ns],key
end
local wrappers={}
local created={}
local function wrap(path,boot)
    local ns=path:match("^([^.]+)%.")
    if ns and not _G[ns] then created[ns]=true end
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
    if w and not w.original then
        local ns = path:match("^([^.]+)%.")
        local t = ns and _G[ns] or _G
        local k = path:match("%.([^.]+)$") or path
        if t[k]==w.fn then t[k]=nil end
        if created[ns] and next(t)==nil and _G[ns]==t then _G[ns]=nil; created[ns]=nil end
    end
end
return wrap,clear
