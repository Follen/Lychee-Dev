local dispatch = ...
local function pack(...) return {n=select("#",...),...} end
local registered, synthetic, created = {}, {}, {}

local function dispatcher(path, boot, original)
    return function(...)
        local r = pack(dispatch(path, boot, ...))
        if r[1] then return unpack(r, 2, r.n) end
        if original then return original(...) end
    end
end

local function bind(t, key, path)
    local original = t[key]
    local fn = registered[path]
    if not fn then
        assert(original == nil, "cannot replace an unregistered function")
        fn = dispatcher(path, false, original)
        registered[path] = fn
        if not original then synthetic[path] = true end
    end
    t[key] = fn
end

local function wrap(path)
    local ns, key = path:match("^([^.]+)%.(.+)$")
    if not ns then return bind(_G, path, path) end
    if not _G[ns] then
        _G[ns] = {}
        created[ns] = true
    end
    bind(_G[ns], key, path)
end

local function clear(path)
    if synthetic[path] then
        local ns, key = path:match("^([^.]+)%.(.+)$")
        local t = ns and _G[ns] or _G
        key = key or path
        if t[key] == registered[path] then t[key] = nil end
        if created[ns] and next(t) == nil and _G[ns] == t then
            _G[ns], created[ns] = nil, nil
        end
    end
end
return wrap, clear, registered, dispatcher(nil, true, nil)
