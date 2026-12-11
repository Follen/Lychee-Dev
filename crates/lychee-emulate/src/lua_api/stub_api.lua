local dispatch = ...
local function pack(...) return {n=select("#",...),...} end
local registered, synthetic, created = {}, {}, {}

local function bind(t, key, path, boot)
    local fn = registered[path]
    if not fn then
        local original = t[key]
        assert(boot or original == nil, "cannot replace an unregistered function")
        fn = function(...)
            local r = pack(dispatch(path, boot, ...))
            if r[1] then return unpack(r, 2, r.n) end
            if original then return original(...) end
        end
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
return wrap, clear, bind
