-- Internal WoW 2D UI runtime bootstrap for Lychee Dev Emulate.
-- Executed with `(host)` as argument; `host` is never stored in `_G`.
local host = ...

local framesById = {}
local scriptsById = {}
local hooksById = {}
local fontObjects = {}
local timerEntries = {}
local nextTimerId = 1

local function getId(obj)
    if type(obj) == "table" then
        return rawget(obj, "__lychee_id")
    end
    return nil
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

local function invokeScript(id, handlerName, ...)
    local frame = framesById[id]
    if not frame then return end
    local scripts = scriptsById[id]
    if scripts and scripts[handlerName] then
        local ok, err = pcall(scripts[handlerName], frame, ...)
        if not ok then
            host.record_lua_error(tostring(err))
        end
    end
    local hooks = hooksById[id]
    if hooks and hooks[handlerName] then
        for i = 1, #hooks[handlerName] do
            local ok, err = pcall(hooks[handlerName][i], frame, ...)
            if not ok then
                host.record_lua_error(tostring(err))
            end
        end
    end
end

-- Forward declaration
local wrapFrame

-- Base methods shared by all UI regions and frames
local RegionMethods = {}

function RegionMethods:GetObjectType()
    return host.get_widget_type(getId(self))
end

function RegionMethods:IsObjectType(t)
    local actual = host.get_widget_type(getId(self))
    if actual == t then return true end
    if t == "UIObject" or t == "Region" or t == "ScriptRegion" then return true end
    if t == "Frame" and actual ~= "Texture" and actual ~= "MaskTexture" and actual ~= "FontString" then
        return true
    end
    if t == "Button" and actual == "CheckButton" then return true end
    if t == "Texture" and actual == "MaskTexture" then return true end
    return false
end

function RegionMethods:GetName()
    return host.get_name(getId(self))
end

function RegionMethods:GetParent()
    local pid = host.get_parent(getId(self))
    return pid and framesById[pid] or nil
end

function RegionMethods:SetParent(parent)
    local pid = nil
    if type(parent) == "string" then
        parent = _G[parent]
    end
    if parent ~= nil then
        pid = getId(parent)
    end
    host.set_parent(getId(self), pid)
end

function RegionMethods:IsForbidden()
    return false
end

function RegionMethods:Show()
    local id = getId(self)
    local wasShown = host.is_shown(id)
    host.set_shown(id, true)
    if not wasShown then
        invokeScript(id, "OnShow")
    end
end

function RegionMethods:Hide()
    local id = getId(self)
    local wasShown = host.is_shown(id)
    host.set_shown(id, false)
    if wasShown then
        if host.get_focused_editbox() == id then
            host.set_focused_editbox(nil)
            invokeScript(id, "OnEditFocusLost")
        end
        invokeScript(id, "OnHide")
    end
end

function RegionMethods:SetShown(shown)
    if shown then
        self:Show()
    else
        self:Hide()
    end
end

function RegionMethods:IsShown()
    return host.is_shown(getId(self))
end

function RegionMethods:IsVisible()
    return host.is_visible(getId(self))
end

function RegionMethods:SetAlpha(alpha)
    host.set_alpha(getId(self), tonumber(alpha) or 1)
end

function RegionMethods:GetAlpha()
    return host.get_alpha(getId(self))
end

function RegionMethods:GetEffectiveAlpha()
    return host.get_effective_alpha(getId(self))
end

function RegionMethods:SetScale(scale)
    host.set_scale(getId(self), tonumber(scale) or 1)
end

function RegionMethods:GetScale()
    return host.get_scale(getId(self))
end

function RegionMethods:GetEffectiveScale()
    return host.get_effective_scale(getId(self))
end

function RegionMethods:ClearAllPoints()
    host.clear_all_points(getId(self))
end

function RegionMethods:SetPoint(point, ...)
    local id = getId(self)
    local n = select("#", ...)
    local relTo, relPoint, x, y
    if n == 0 then
        relTo = nil
        relPoint = point
        x, y = 0, 0
    elseif n == 1 then
        local a1 = ...
        if type(a1) == "table" or type(a1) == "string" then
            relTo = a1
            relPoint = point
            x, y = 0, 0
        else
            relTo = nil
            relPoint = point
            x, y = tonumber(a1) or 0, 0
        end
    elseif n == 2 then
        local a1, a2 = ...
        if type(a1) == "number" and type(a2) == "number" then
            relTo = nil
            relPoint = point
            x, y = a1, a2
        elseif type(a2) == "string" then
            relTo = a1
            relPoint = a2
            x, y = 0, 0
        else
            relTo = a1
            relPoint = point
            x, y = tonumber(a2) or 0, 0
        end
    elseif n == 3 then
        local a1, a2, a3 = ...
        relTo = a1
        if type(a2) == "string" then
            relPoint = a2
            x, y = tonumber(a3) or 0, 0
        else
            relPoint = point
            x, y = tonumber(a2) or 0, tonumber(a3) or 0
        end
    else
        relTo, relPoint, x, y = ...
    end

    if type(relTo) == "string" then
        relTo = _G[relTo]
    end
    local relId = relTo and getId(relTo) or nil
    host.set_point(id, tostring(point or "CENTER"), relId, tostring(relPoint or point or "CENTER"), tonumber(x) or 0, tonumber(y) or 0)
end

function RegionMethods:SetAllPoints(target)
    local id = getId(self)
    if type(target) == "string" then
        target = _G[target]
    end
    local relId = target and getId(target) or host.get_parent(id)
    host.clear_all_points(id)
    host.set_point(id, "TOPLEFT", relId, "TOPLEFT", 0, 0)
    host.set_point(id, "BOTTOMRIGHT", relId, "BOTTOMRIGHT", 0, 0)
end

function RegionMethods:GetNumPoints()
    return host.get_num_points(getId(self))
end

function RegionMethods:SetSize(w, h)
    local id = getId(self)
    local ow, oh = host.get_size(id)
    host.set_size(id, tonumber(w) or 0, tonumber(h) or 0)
    local nw, nh = host.get_size(id)
    if nw ~= ow or nh ~= oh then
        invokeScript(id, "OnSizeChanged", nw, nh)
    end
end

function RegionMethods:SetWidth(w)
    local id = getId(self)
    local ow, oh = host.get_size(id)
    host.set_width(id, tonumber(w) or 0)
    local nw, nh = host.get_size(id)
    if nw ~= ow or nh ~= oh then
        invokeScript(id, "OnSizeChanged", nw, nh)
    end
end

function RegionMethods:SetHeight(h)
    local id = getId(self)
    local ow, oh = host.get_size(id)
    host.set_height(id, tonumber(h) or 0)
    local nw, nh = host.get_size(id)
    if nw ~= ow or nh ~= oh then
        invokeScript(id, "OnSizeChanged", nw, nh)
    end
end

function RegionMethods:GetWidth()
    local w = host.get_size(getId(self))
    return w
end

function RegionMethods:GetHeight()
    local _, h = host.get_size(getId(self))
    return h
end

function RegionMethods:GetSize()
    return host.get_size(getId(self))
end

function RegionMethods:GetRect()
    return host.get_rect(getId(self))
end

function RegionMethods:GetLeft()
    local l = host.get_rect(getId(self))
    return l
end

function RegionMethods:GetBottom()
    local _, b = host.get_rect(getId(self))
    return b
end

function RegionMethods:GetRight()
    local l, _, w = host.get_rect(getId(self))
    return l + w
end

function RegionMethods:GetTop()
    local _, b, _, h = host.get_rect(getId(self))
    return b + h
end

function RegionMethods:GetCenter()
    local l, b, w, h = host.get_rect(getId(self))
    return l + w * 0.5, b + h * 0.5
end

function RegionMethods:IsMouseOver()
    return host.get_hovered_frame() == getId(self)
end

function RegionMethods:SetDrawLayer(layer, sublevel)
    host.set_draw_layer(getId(self), tostring(layer or "ARTWORK"), tonumber(sublevel) or 0)
end

function RegionMethods:GetDrawLayer()
    return host.get_draw_layer(getId(self))
end

local onUpdateFrames = {}
local function syncTickActive()
    local active = false
    if next(onUpdateFrames) ~= nil then
        active = true
    else
        for i = 1, #animGroups do
            if animGroups[i]._playing then
                active = true
                break
            end
        end
    end
    host.set_tick_active(active)
end

function RegionMethods:SetScript(handlerName, fn)
    local id = getId(self)
    scriptsById[id] = scriptsById[id] or {}
    scriptsById[id][handlerName] = fn
    if handlerName == "OnUpdate" then
        if type(fn) == "function" then
            onUpdateFrames[id] = true
        else
            onUpdateFrames[id] = nil
        end
        syncTickActive()
    end
end

function RegionMethods:GetScript(handlerName)
    local s = scriptsById[getId(self)]
    return s and s[handlerName] or nil
end

function RegionMethods:HookScript(handlerName, fn)
    if type(fn) ~= "function" then return end
    local id = getId(self)
    hooksById[id] = hooksById[id] or {}
    hooksById[id][handlerName] = hooksById[id][handlerName] or {}
    local list = hooksById[id][handlerName]
    list[#list + 1] = fn
end

function RegionMethods:HasScript(handlerName)
    return type(handlerName) == "string" and #handlerName > 0
end

-- WoW AnimationGroup / Animation runtime (Alpha, Translation, Scale, Rotation, Looping, Smoothing)
local animGroups = {}

local function applySmoothing(mode, t)
    t = clamp(t, 0, 1)
    if mode == "IN" then
        return t * t
    elseif mode == "OUT" then
        return 1 - (1 - t) * (1 - t)
    elseif mode == "IN_OUT" then
        return t < 0.5 and (2 * t * t) or (1 - (-2 * t + 2) * (-2 * t + 2) * 0.5)
    elseif mode == "OUT_IN" then
        if t < 0.5 then
            local u = t * 2
            return 0.5 * (1 - (1 - u) * (1 - u))
        else
            local u = (t - 0.5) * 2
            return 0.5 + 0.5 * (u * u)
        end
    end
    return t
end

local function invokeGroupScript(obj, name, ...)
    local fn = obj._scripts and obj._scripts[name]
    if type(fn) == "function" then
        local ok, err = pcall(fn, obj, ...)
        if not ok then host.record_lua_error(tostring(err)) end
    end
    local hooks = obj._hooks and obj._hooks[name]
    if hooks then
        for i = 1, #hooks do
            local ok, err = pcall(hooks[i], obj, ...)
            if not ok then host.record_lua_error(tostring(err)) end
        end
    end
end

local AnimMethods = {}
function AnimMethods:GetObjectType() return self._type end
function AnimMethods:IsObjectType(t) return t == self._type or t == "Animation" or t == "UIObject" end
function AnimMethods:GetParent() return self._group end
function AnimMethods:SetDuration(d) self._duration = math.max(0, tonumber(d) or 0) end
function AnimMethods:GetDuration() return self._duration end
function AnimMethods:SetStartDelay(d) self._startDelay = math.max(0, tonumber(d) or 0) end
function AnimMethods:GetStartDelay() return self._startDelay end
function AnimMethods:SetEndDelay(d) self._endDelay = math.max(0, tonumber(d) or 0) end
function AnimMethods:GetEndDelay() return self._endDelay end
function AnimMethods:SetOrder(o) self._order = math.max(1, math.floor(tonumber(o) or 1)) end
function AnimMethods:GetOrder() return self._order end
function AnimMethods:SetSmoothing(m) self._smoothing = tostring(m or "NONE"):upper() end
function AnimMethods:GetSmoothing() return self._smoothing end
function AnimMethods:SetFromAlpha(a) self._fromAlpha = tonumber(a) or 1 end
function AnimMethods:GetFromAlpha() return self._fromAlpha end
function AnimMethods:SetToAlpha(a) self._toAlpha = tonumber(a) or 1 end
function AnimMethods:GetToAlpha() return self._toAlpha end
function AnimMethods:SetOffset(dx, dy) self._dx, self._dy = tonumber(dx) or 0, tonumber(dy) or 0 end
function AnimMethods:GetOffset() return self._dx, self._dy end
function AnimMethods:SetScale(sx, sy) self._fromSx, self._fromSy, self._toSx, self._toSy = 1, 1, tonumber(sx) or 1, tonumber(sy) or 1 end
function AnimMethods:SetScaleFrom(sx, sy) self._fromSx, self._fromSy = tonumber(sx) or 1, tonumber(sy) or 1 end
function AnimMethods:SetScaleTo(sx, sy) self._toSx, self._toSy = tonumber(sx) or 1, tonumber(sy) or 1 end
function AnimMethods:GetScaleFrom() return self._fromSx, self._fromSy end
function AnimMethods:GetScaleTo() return self._toSx, self._toSy end
function AnimMethods:SetDegrees(deg) self._radians = (tonumber(deg) or 0) * math.pi / 180.0 end
function AnimMethods:GetDegrees() return self._radians * 180.0 / math.pi end
function AnimMethods:SetRadians(rad) self._radians = tonumber(rad) or 0 end
function AnimMethods:GetRadians() return self._radians end
function AnimMethods:SetOrigin(_, _, _) end
function AnimMethods:SetTarget(target) self._target = target end
function AnimMethods:SetChildKey(key) self._childKey = key end
function AnimMethods:SetTargetKey(key) self._childKey = key end
function AnimMethods:GetTarget()
    if self._target then return self._target end
    local owner = self._group._owner
    if self._childKey and owner and owner[self._childKey] then return owner[self._childKey] end
    return owner
end
function AnimMethods:GetProgress() return self._progress or 0 end
function AnimMethods:GetSmoothProgress() return applySmoothing(self._smoothing, self._progress or 0) end
function AnimMethods:IsPlaying() return self._group:IsPlaying() and self._active == true end
function AnimMethods:IsDone() return self._done == true end
function AnimMethods:SetScript(name, fn) self._scripts[name] = fn end
function AnimMethods:GetScript(name) return self._scripts[name] end
function AnimMethods:HookScript(name, fn)
    self._hooks[name] = self._hooks[name] or {}
    self._hooks[name][#self._hooks[name] + 1] = fn
end

local AnimGroupMethods = {}
function AnimGroupMethods:GetObjectType() return "AnimationGroup" end
function AnimGroupMethods:IsObjectType(t) return t == "AnimationGroup" or t == "UIObject" end
function AnimGroupMethods:GetParent() return self._owner end
function AnimGroupMethods:SetLooping(mode) self._looping = tostring(mode or "NONE"):upper() end
function AnimGroupMethods:GetLooping() return self._looping end
function AnimGroupMethods:GetLoopState() return self._loopState or "NONE" end
function AnimGroupMethods:SetToFinalAlpha(flag) self._toFinalAlpha = flag == true end
function AnimGroupMethods:IsSetToFinalAlpha() return self._toFinalAlpha == true end
function AnimGroupMethods:IsPlaying() return self._playing == true end
function AnimGroupMethods:IsPaused() return self._paused == true end
function AnimGroupMethods:IsDone() return self._done == true end
function AnimGroupMethods:IsPendingFinish() return self._pendingFinish == true end
function AnimGroupMethods:GetProgress() return self._progress or 0 end
function AnimGroupMethods:GetAnimations() return unpack(self._anims) end
function AnimGroupMethods:SetScript(name, fn) self._scripts[name] = fn end
function AnimGroupMethods:GetScript(name) return self._scripts[name] end
function AnimGroupMethods:HookScript(name, fn)
    self._hooks[name] = self._hooks[name] or {}
    self._hooks[name][#self._hooks[name] + 1] = fn
end

function AnimGroupMethods:GetDuration()
    local byOrder = {}
    for i = 1, #self._anims do
        local a = self._anims[i]
        local o = a._order or 1
        local total = (a._startDelay or 0) + (a._duration or 0) + (a._endDelay or 0)
        if not byOrder[o] or total > byOrder[o] then
            byOrder[o] = total
        end
    end
    local sum = 0
    for _, v in pairs(byOrder) do sum = sum + v end
    return sum
end

function AnimGroupMethods:CreateAnimation(animType, name, _)
    local a = setmetatable({
        _type = tostring(animType or "Animation"),
        _group = self,
        _duration = 0,
        _startDelay = 0,
        _endDelay = 0,
        _order = 1,
        _smoothing = "NONE",
        _fromAlpha = 1,
        _toAlpha = 1,
        _dx = 0,
        _dy = 0,
        _fromSx = 1,
        _fromSy = 1,
        _toSx = 1,
        _toSy = 1,
        _radians = 0,
        _progress = 0,
        _active = false,
        _done = false,
        _scripts = {},
        _hooks = {},
    }, { __index = AnimMethods })
    self._anims[#self._anims + 1] = a
    if type(name) == "string" and name ~= "" then
        _G[name] = a
    end
    return a
end

local function resetGroupTransforms(group)
    local touched = {}
    for i = 1, #group._anims do
        local target = group._anims[i]:GetTarget()
        local tid = getId(target)
        if tid and not touched[tid] then
            touched[tid] = true
            host.set_anim_transform(tid, 1, 0, 0, 1, 1, 0)
        end
    end
end

local function applyGroupAtTime(group, elapsed)
    local orders = {}
    local seen = {}
    for i = 1, #group._anims do
        local o = group._anims[i]._order or 1
        if not seen[o] then seen[o] = true; orders[#orders + 1] = o end
    end
    table.sort(orders)

    local accByTarget = {}
    local function ensureTarget(tid)
        if not accByTarget[tid] then
            accByTarget[tid] = { alpha = 1, ox = 0, oy = 0, sx = 1, sy = 1, rot = 0 }
        end
        return accByTarget[tid]
    end

    local cursor = 0
    for oi = 1, #orders do
        local o = orders[oi]
        local phaseDur = 0
        for i = 1, #group._anims do
            local a = group._anims[i]
            if (a._order or 1) == o then
                local tot = a._startDelay + a._duration + a._endDelay
                if tot > phaseDur then phaseDur = tot end
            end
        end
        local phaseTime = elapsed - cursor
        for i = 1, #group._anims do
            local a = group._anims[i]
            if (a._order or 1) == o then
                local localT = phaseTime - a._startDelay
                local rawP
                if a._duration <= 0 then
                    rawP = localT >= 0 and 1 or 0
                else
                    rawP = clamp(localT / a._duration, 0, 1)
                end
                if group._reverse then rawP = 1 - rawP end
                a._progress = rawP
                a._active = phaseTime >= 0 and phaseTime <= phaseDur
                a._done = phaseTime >= (a._startDelay + a._duration + a._endDelay)
                local p = applySmoothing(a._smoothing, rawP)
                local tid = getId(a:GetTarget())
                if tid then
                    local acc = ensureTarget(tid)
                    if a._type == "Alpha" then
                        acc.alpha = acc.alpha * (a._fromAlpha + (a._toAlpha - a._fromAlpha) * p)
                    elseif a._type == "Translation" then
                        acc.ox = acc.ox + a._dx * p
                        acc.oy = acc.oy + a._dy * p
                    elseif a._type == "Scale" then
                        acc.sx = acc.sx * (a._fromSx + (a._toSx - a._fromSx) * p)
                        acc.sy = acc.sy * (a._fromSy + (a._toSy - a._fromSy) * p)
                    elseif a._type == "Rotation" then
                        acc.rot = acc.rot + a._radians * p
                    end
                end
            end
        end
        cursor = cursor + phaseDur
    end

    for tid, acc in pairs(accByTarget) do
        host.set_anim_transform(tid, acc.alpha, acc.ox, acc.oy, acc.sx, acc.sy, acc.rot)
    end
    return cursor
end

function AnimGroupMethods:Play(reverse, offset)
    self._reverse = reverse == true
    self._elapsed = math.max(0, tonumber(offset) or 0)
    self._playing = true
    self._paused = false
    self._done = false
    self._pendingFinish = false
    self._loopState = self._reverse and "REVERSE" or "FORWARD"
    applyGroupAtTime(self, self._elapsed)
    syncTickActive()
    invokeGroupScript(self, "OnPlay")
end

function AnimGroupMethods:Restart(reverse, offset)
    self:Stop()
    self:Play(reverse, offset)
end

function AnimGroupMethods:Pause()
    if self._playing then
        self._playing = false
        self._paused = true
        syncTickActive()
        invokeGroupScript(self, "OnPause")
    end
end

function AnimGroupMethods:Stop()
    local wasActive = self._playing or self._paused
    self._playing = false
    self._paused = false
    self._pendingFinish = false
    resetGroupTransforms(self)
    syncTickActive()
    if wasActive then
        invokeGroupScript(self, "OnStop", true)
    end
end

function AnimGroupMethods:Finish()
    if self._playing then
        self._pendingFinish = true
    end
end

local function stepAnimationGroups(deltaSec)
    for i = 1, #animGroups do
        local g = animGroups[i]
        if g._playing then
            g._elapsed = (g._elapsed or 0) + deltaSec
            local total = applyGroupAtTime(g, g._elapsed)
            g._progress = total > 0 and clamp(g._elapsed / total, 0, 1) or 1
            invokeGroupScript(g, "OnUpdate", deltaSec)
            if total <= 0 or g._elapsed >= total then
                if g._pendingFinish or g._looping == "NONE" then
                    if g._toFinalAlpha then
                        for ai = 1, #g._anims do
                            local a = g._anims[ai]
                            if a._type == "Alpha" then
                                local target = a:GetTarget()
                                if target and target.SetAlpha then
                                    target:SetAlpha(g._reverse and a._fromAlpha or a._toAlpha)
                                end
                            end
                        end
                    end
                    g._playing = false
                    g._done = true
                    g._pendingFinish = false
                    resetGroupTransforms(g)
                    syncTickActive()
                    invokeGroupScript(g, "OnFinished", false)
                elseif g._looping == "REPEAT" then
                    g._elapsed = total > 0 and (g._elapsed % total) or 0
                    applyGroupAtTime(g, g._elapsed)
                    invokeGroupScript(g, "OnLoop", "FORWARD")
                elseif g._looping == "BOUNCE" then
                    g._reverse = not g._reverse
                    g._loopState = g._reverse and "REVERSE" or "FORWARD"
                    g._elapsed = total > 0 and (g._elapsed % total) or 0
                    applyGroupAtTime(g, g._elapsed)
                    invokeGroupScript(g, "OnLoop", g._loopState)
                end
            end
        end
    end
end

function RegionMethods:CreateAnimationGroup(name, _)
    local group = setmetatable({
        _owner = self,
        _anims = {},
        _looping = "NONE",
        _loopState = "NONE",
        _toFinalAlpha = false,
        _playing = false,
        _paused = false,
        _done = false,
        _pendingFinish = false,
        _reverse = false,
        _elapsed = 0,
        _progress = 0,
        _scripts = {},
        _hooks = {},
    }, { __index = AnimGroupMethods })
    animGroups[#animGroups + 1] = group
    if type(name) == "string" and name ~= "" then
        _G[name] = group
    end
    return group
end

-- Texture methods
local TextureMethods = setmetatable({}, { __index = RegionMethods })

function TextureMethods:SetTexture(path)
    host.set_texture(getId(self), path and tostring(path) or nil)
end

function TextureMethods:GetTexture()
    return host.get_texture(getId(self))
end

function TextureMethods:SetColorTexture(r, g, b, a)
    host.set_color_texture(getId(self), tonumber(r) or 0, tonumber(g) or 0, tonumber(b) or 0, a == nil and 1 or tonumber(a) or 0)
end

function TextureMethods:SetVertexColor(r, g, b, a)
    host.set_vertex_color(getId(self), tonumber(r) or 1, tonumber(g) or 1, tonumber(b) or 1, a == nil and 1 or tonumber(a) or 1)
end

function TextureMethods:GetVertexColor()
    return host.get_vertex_color(getId(self))
end

function TextureMethods:SetTexCoord(l, r, t, b)
    host.set_tex_coord(getId(self), tonumber(l) or 0, tonumber(r) or 1, tonumber(t) or 0, tonumber(b) or 1)
end

function TextureMethods:GetTexCoord()
    return host.get_tex_coord(getId(self))
end

function TextureMethods:SetAtlas(name, useAtlasSize)
    host.set_atlas(getId(self), tostring(name or ""), useAtlasSize == true)
end

function TextureMethods:GetAtlas()
    return host.get_atlas(getId(self))
end

function TextureMethods:SetBlendMode(mode)
    host.set_blend_mode(getId(self), tostring(mode or "BLEND"))
end

function TextureMethods:GetBlendMode()
    return host.get_blend_mode(getId(self))
end

function TextureMethods:SetRotation(radians)
    host.set_rotation(getId(self), tonumber(radians) or 0)
end

function TextureMethods:SetHorizTile(flag)
    host.set_tile(getId(self), flag == true, nil)
end

function TextureMethods:SetVertTile(flag)
    host.set_tile(getId(self), nil, flag == true)
end

function TextureMethods:SetDesaturated(flag)
    host.set_desaturated(getId(self), flag == true)
end

function TextureMethods:AddMaskTexture(mask)
    if mask then
        host.add_mask_texture(getId(self), getId(mask))
    end
end

function TextureMethods:RemoveMaskTexture(mask)
    if mask then
        host.remove_mask_texture(getId(self), getId(mask))
    end
end

-- FontString methods
local FontStringMethods = setmetatable({}, { __index = RegionMethods })

function FontStringMethods:SetFont(font, height, flags)
    host.set_font(getId(self), tostring(font or "Fonts\\FRIZQT__.TTF"), tonumber(height) or 14, tostring(flags or ""))
    return true
end

function FontStringMethods:GetFont()
    return host.get_font(getId(self))
end

function FontStringMethods:SetFontObject(fontObj)
    local fo = type(fontObj) == "string" and (fontObjects[fontObj] or _G[fontObj]) or fontObj
    if type(fo) == "table" and fo.font then
        self:SetFont(fo.font, fo.height or 14, fo.flags or "")
    end
end

function FontStringMethods:SetText(text)
    host.set_text(getId(self), text == nil and "" or tostring(text))
end

function FontStringMethods:SetFormattedText(fmt, ...)
    self:SetText(string.format(fmt, ...))
end

function FontStringMethods:GetText()
    return host.get_text(getId(self))
end

function FontStringMethods:SetTextColor(r, g, b, a)
    host.set_text_color(getId(self), tonumber(r) or 1, tonumber(g) or 1, tonumber(b) or 1, a == nil and 1 or tonumber(a) or 1)
end

function FontStringMethods:GetTextColor()
    return host.get_text_color(getId(self))
end

function FontStringMethods:SetShadowOffset(x, y)
    host.set_shadow_offset(getId(self), tonumber(x) or 0, tonumber(y) or 0)
end

function FontStringMethods:SetShadowColor(r, g, b, a)
    host.set_shadow_color(getId(self), tonumber(r) or 0, tonumber(g) or 0, tonumber(b) or 0, a == nil and 1 or tonumber(a) or 1)
end

function FontStringMethods:SetJustifyH(j)
    host.set_justify(getId(self), tostring(j or "CENTER"), nil)
end

function FontStringMethods:SetJustifyV(j)
    host.set_justify(getId(self), nil, tostring(j or "MIDDLE"))
end

function FontStringMethods:SetWordWrap(flag)
    host.set_word_wrap(getId(self), flag ~= false)
end

function FontStringMethods:GetStringWidth()
    local w = host.measure_text(getId(self))
    return w
end

function FontStringMethods:GetStringHeight()
    local _, h = host.measure_text(getId(self))
    return h
end

function FontStringMethods:GetNumLines()
    local _, _, lines = host.measure_text(getId(self))
    return lines
end

-- Frame methods
local FrameMethods = setmetatable({}, { __index = RegionMethods })

function FrameMethods:SetFrameStrata(strata)
    host.set_frame_strata(getId(self), tostring(strata or "MEDIUM"))
end

function FrameMethods:GetFrameStrata()
    return host.get_frame_strata(getId(self))
end

function FrameMethods:SetFrameLevel(level)
    host.set_frame_level(getId(self), math.floor(tonumber(level) or 1))
end

function FrameMethods:GetFrameLevel()
    return host.get_frame_level(getId(self))
end

function FrameMethods:SetClipsChildren(flag)
    host.set_clips_children(getId(self), flag == true)
end

function FrameMethods:DoesClipChildren()
    return host.does_clip_children(getId(self))
end

function FrameMethods:SetClampedToScreen(flag)
    host.set_clamped_to_screen(getId(self), flag == true)
end

function FrameMethods:IsClampedToScreen()
    return host.is_clamped_to_screen(getId(self))
end

function FrameMethods:SetMovable(flag)
    host.set_movable(getId(self), flag == true)
end

function FrameMethods:IsMovable()
    return host.is_movable(getId(self))
end

function FrameMethods:StartMoving()
    host.start_moving(getId(self))
end

function FrameMethods:StopMovingOrSizing()
    host.stop_moving_or_sizing(getId(self))
end

function FrameMethods:RegisterForDrag(...)
    local btns = {}
    for i = 1, select("#", ...) do
        local v = select(i, ...)
        if type(v) == "string" and v ~= "" then
            btns[#btns + 1] = v
        end
    end
    host.register_for_drag(getId(self), table.concat(btns, ","))
end

function FrameMethods:EnableMouse(flag)
    host.enable_mouse(getId(self), flag ~= false)
end

function FrameMethods:IsMouseEnabled()
    return host.is_mouse_enabled(getId(self))
end

function FrameMethods:EnableMouseWheel(flag)
    host.enable_mouse_wheel(getId(self), flag ~= false)
end

function FrameMethods:IsMouseWheelEnabled()
    return host.is_mouse_wheel_enabled(getId(self))
end

function FrameMethods:EnableKeyboard(flag)
    host.enable_keyboard(getId(self), flag ~= false)
end

function FrameMethods:IsKeyboardEnabled()
    return host.is_keyboard_enabled(getId(self))
end

function FrameMethods:SetPropagateKeyboardInput(flag)
    host.set_propagate_keyboard_input(getId(self), flag == true)
end

function FrameMethods:GetPropagateKeyboardInput()
    return host.get_propagate_keyboard_input(getId(self))
end

function FrameMethods:SetHitRectInsets(l, r, t, b)
    host.set_hit_rect_insets(getId(self), tonumber(l) or 0, tonumber(r) or 0, tonumber(t) or 0, tonumber(b) or 0)
end

function FrameMethods:RegisterEvent(event)
    if type(event) ~= "string" or event == "" then
        error("RegisterEvent: invalid event name")
    end
    return host.register_event(getId(self), event)
end

function FrameMethods:UnregisterEvent(event)
    host.unregister_event(getId(self), tostring(event or ""))
end

function FrameMethods:RegisterAllEvents()
    host.register_all_events(getId(self))
end

function FrameMethods:UnregisterAllEvents()
    host.unregister_all_events(getId(self))
end

function FrameMethods:IsEventRegistered(event)
    return host.is_event_registered(getId(self), tostring(event or ""))
end

function FrameMethods:CreateTexture(name, layer, inherits, sublevel)
    local id = host.create_region(getId(self), "Texture", name, tostring(layer or "ARTWORK"), tonumber(sublevel) or 0)
    return wrapFrame(id, "Texture", name)
end

function FrameMethods:CreateMaskTexture(name, layer, inherits, sublevel)
    local id = host.create_region(getId(self), "MaskTexture", name, tostring(layer or "ARTWORK"), tonumber(sublevel) or 0)
    return wrapFrame(id, "MaskTexture", name)
end

function FrameMethods:CreateFontString(name, layer, inherits)
    local id = host.create_region(getId(self), "FontString", name, tostring(layer or "OVERLAY"), 0)
    local fs = wrapFrame(id, "FontString", name)
    if inherits then
        fs:SetFontObject(inherits)
    end
    return fs
end

function FrameMethods:GetChildren()
    local ids = host.get_children(getId(self))
    local out = {}
    for i = 1, #ids do
        out[i] = framesById[ids[i]]
    end
    return unpack(out)
end

function FrameMethods:GetRegions()
    local ids = host.get_regions(getId(self))
    local out = {}
    for i = 1, #ids do
        out[i] = framesById[ids[i]]
    end
    return unpack(out)
end

function FrameMethods:SetBackdrop(info)
    if type(info) == "table" then
        host.set_backdrop_edge_size(getId(self), tonumber(info.edgeSize) or 1)
    else
        host.clear_backdrop(getId(self))
    end
end

function FrameMethods:SetBackdropColor(r, g, b, a)
    host.set_backdrop_color(getId(self), tonumber(r) or 0, tonumber(g) or 0, tonumber(b) or 0, a == nil and 1 or tonumber(a) or 0)
end

function FrameMethods:SetBackdropBorderColor(r, g, b, a)
    host.set_backdrop_border_color(getId(self), tonumber(r) or 0, tonumber(g) or 0, tonumber(b) or 0, a == nil and 1 or tonumber(a) or 0)
end

function FrameMethods:ClearBackdrop()
    host.clear_backdrop(getId(self))
end

function FrameMethods:SetEnabled(flag)
    host.set_enabled(getId(self), flag ~= false)
end

function FrameMethods:IsEnabled()
    return host.is_enabled(getId(self))
end

function FrameMethods:Enable()
    self:SetEnabled(true)
end

function FrameMethods:Disable()
    self:SetEnabled(false)
end

function FrameMethods:RegisterForClicks(...)
    local modes = {}
    for i = 1, select("#", ...) do
        local v = select(i, ...)
        if type(v) == "string" and v ~= "" then
            modes[#modes + 1] = v
        end
    end
    host.register_for_clicks(getId(self), table.concat(modes, ","))
end

-- Button methods
local ButtonMethods = setmetatable({}, { __index = FrameMethods })

function ButtonMethods:Click(button, down)
    if not self:IsEnabled() then return end
    invokeScript(getId(self), "OnClick", button or "LeftButton", down == true)
end

function ButtonMethods:SetText(text)
    if not self._buttonText then
        self._buttonText = self:CreateFontString(nil, "OVERLAY", "GameFontNormal")
        self._buttonText:SetPoint("CENTER")
    end
    self._buttonText:SetText(text)
end

function ButtonMethods:GetText()
    return self._buttonText and self._buttonText:GetText() or ""
end

function ButtonMethods:GetFontString()
    return self._buttonText
end

local function setButtonStateTex(self, kind, tex, layer)
    if tex == nil then
        host.set_button_state_texture(getId(self), kind, nil)
        return nil
    end
    local region
    if type(tex) == "table" and getId(tex) then
        region = tex
    else
        region = self:CreateTexture(nil, layer)
        region:SetAllPoints(self)
        region:SetTexture(tex)
    end
    host.set_button_state_texture(getId(self), kind, getId(region))
    return region
end

function ButtonMethods:SetNormalTexture(tex)
    self._normalTexture = setButtonStateTex(self, "normal", tex, "ARTWORK")
end

function ButtonMethods:GetNormalTexture()
    return self._normalTexture
end

function ButtonMethods:SetHighlightTexture(tex, blendMode)
    local r = setButtonStateTex(self, "highlight", tex, "HIGHLIGHT")
    if r and blendMode and r.SetBlendMode then
        r:SetBlendMode(blendMode)
    end
    self._highlightTexture = r
end

function ButtonMethods:GetHighlightTexture()
    return self._highlightTexture
end

function ButtonMethods:SetPushedTexture(tex)
    self._pushedTexture = setButtonStateTex(self, "pushed", tex, "ARTWORK")
end

function ButtonMethods:GetPushedTexture()
    return self._pushedTexture
end

-- EditBox methods
local EditBoxMethods = setmetatable({}, { __index = FrameMethods })

function EditBoxMethods:SetAutoFocus(flag)
    host.set_auto_focus(getId(self), flag == true)
end

function EditBoxMethods:IsAutoFocus()
    return host.is_auto_focus(getId(self))
end

function EditBoxMethods:SetMultiLine(flag)
    host.set_multi_line(getId(self), flag == true)
end

function EditBoxMethods:IsMultiLine()
    return host.is_multi_line(getId(self))
end

function EditBoxMethods:SetCountInvisibleLetters(_) end

function EditBoxMethods:SetFont(font, height, flags)
    host.set_font(getId(self), tostring(font or "Fonts\\FRIZQT__.TTF"), tonumber(height) or 14, tostring(flags or ""))
    return true
end

function EditBoxMethods:GetFont()
    return host.get_font(getId(self))
end

function EditBoxMethods:SetFontObject(fontObj)
    local fo = type(fontObj) == "string" and (fontObjects[fontObj] or _G[fontObj]) or fontObj
    if type(fo) == "table" and fo.font then
        self:SetFont(fo.font, fo.height or 14, fo.flags or "")
    end
end

function EditBoxMethods:SetTextColor(r, g, b, a)
    host.set_text_color(getId(self), tonumber(r) or 1, tonumber(g) or 1, tonumber(b) or 1, a == nil and 1 or tonumber(a) or 1)
end

function EditBoxMethods:SetTextInsets(l, r, t, b)
    host.set_text_insets(getId(self), tonumber(l) or 0, tonumber(r) or 0, tonumber(t) or 0, tonumber(b) or 0)
end

function EditBoxMethods:SetText(text)
    local id = getId(self)
    host.set_text(id, text == nil and "" or tostring(text))
    invokeScript(id, "OnTextChanged", false)
end

function EditBoxMethods:GetText()
    return host.get_text(getId(self))
end

function EditBoxMethods:Insert(text)
    local id = getId(self)
    host.editbox_insert(id, tostring(text or ""))
    invokeScript(id, "OnTextChanged", true)
end

function EditBoxMethods:SetFocus()
    local id = getId(self)
    if not self:IsEnabled() or not self:IsVisible() then return end
    local prev = host.get_focused_editbox()
    if prev == id then return end
    if prev then
        host.set_focused_editbox(nil)
        invokeScript(prev, "OnEditFocusLost")
    end
    host.set_focused_editbox(id)
    invokeScript(id, "OnEditFocusGained")
end

function EditBoxMethods:ClearFocus()
    local id = getId(self)
    if host.get_focused_editbox() == id then
        host.set_focused_editbox(nil)
        invokeScript(id, "OnEditFocusLost")
    end
end

function EditBoxMethods:HasFocus()
    return host.get_focused_editbox() == getId(self)
end

function EditBoxMethods:SetCursorPosition(pos)
    host.set_cursor_position(getId(self), math.max(0, math.floor(tonumber(pos) or 0)))
end

function EditBoxMethods:GetCursorPosition()
    return host.get_cursor_position(getId(self))
end

function EditBoxMethods:HighlightText(startPos, endPos)
    self._highlightStart = startPos
    self._highlightEnd = endPos
    host.highlight_text(getId(self), startPos or 0, endPos or -1)
end

-- Slider methods
local SliderMethods = setmetatable({}, { __index = FrameMethods })

function SliderMethods:SetOrientation(ori)
    host.set_orientation(getId(self), tostring(ori or "VERTICAL"))
end

function SliderMethods:GetOrientation()
    return host.get_orientation(getId(self))
end

function SliderMethods:SetMinMaxValues(minVal, maxVal)
    host.set_min_max_values(getId(self), tonumber(minVal) or 0, tonumber(maxVal) or 0)
end

function SliderMethods:GetMinMaxValues()
    return host.get_min_max_values(getId(self))
end

function SliderMethods:SetValue(val)
    local id = getId(self)
    local oldVal = host.get_value(id)
    local newVal = host.set_value(id, tonumber(val) or 0)
    if newVal ~= oldVal then
        invokeScript(id, "OnValueChanged", newVal, false)
    end
end

function SliderMethods:GetValue()
    return host.get_value(getId(self))
end

function SliderMethods:SetValueStep(step)
    host.set_value_step(getId(self), tonumber(step) or 0)
end

function SliderMethods:SetObeyStepOnDrag(flag)
    host.set_obey_step_on_drag(getId(self), flag == true)
end

function SliderMethods:SetThumbTexture(tex)
    if type(tex) == "table" then
        host.set_thumb_texture(getId(self), getId(tex))
    elseif type(tex) == "string" then
        local t = self:CreateTexture(nil, "ARTWORK")
        t:SetTexture(tex)
        host.set_thumb_texture(getId(self), getId(t))
    end
end

function SliderMethods:GetThumbTexture()
    local tid = host.get_thumb_texture(getId(self))
    return tid and framesById[tid] or nil
end

-- ScrollFrame methods
local ScrollFrameMethods = setmetatable({}, { __index = FrameMethods })

function ScrollFrameMethods:SetScrollChild(child)
    if not child then return end
    local id = getId(self)
    local cid = getId(child)
    host.set_scroll_child(id, cid)
    self:UpdateScrollChildRect()
end

function ScrollFrameMethods:GetScrollChild()
    local cid = host.get_scroll_child(getId(self))
    return cid and framesById[cid] or nil
end

function ScrollFrameMethods:SetVerticalScroll(offset)
    local id = getId(self)
    local newVal = host.set_vertical_scroll(id, tonumber(offset) or 0)
    invokeScript(id, "OnVerticalScroll", newVal)
end

function ScrollFrameMethods:GetVerticalScroll()
    return host.get_vertical_scroll(getId(self))
end

function ScrollFrameMethods:SetHorizontalScroll(offset)
    local id = getId(self)
    local newVal = host.set_horizontal_scroll(id, tonumber(offset) or 0)
    invokeScript(id, "OnHorizontalScroll", newVal)
end

function ScrollFrameMethods:GetHorizontalScroll()
    return host.get_horizontal_scroll(getId(self))
end

function ScrollFrameMethods:GetVerticalScrollRange()
    return host.get_vertical_scroll_range(getId(self))
end

function ScrollFrameMethods:GetHorizontalScrollRange()
    return host.get_horizontal_scroll_range(getId(self))
end

function ScrollFrameMethods:UpdateScrollChildRect()
    local id = getId(self)
    local hr = host.get_horizontal_scroll_range(id)
    local vr = host.get_vertical_scroll_range(id)
    invokeScript(id, "OnScrollRangeChanged", hr, vr)
end

-- StatusBar methods
local StatusBarMethods = setmetatable({}, { __index = FrameMethods })

function StatusBarMethods:SetMinMaxValues(minVal, maxVal)
    host.set_min_max_values(getId(self), tonumber(minVal) or 0, tonumber(maxVal) or 1)
end

function StatusBarMethods:GetMinMaxValues()
    return host.get_min_max_values(getId(self))
end

function StatusBarMethods:SetValue(val)
    host.set_value(getId(self), tonumber(val) or 0)
end

function StatusBarMethods:GetValue()
    return host.get_value(getId(self))
end

function StatusBarMethods:SetOrientation(ori)
    host.set_orientation(getId(self), tostring(ori or "HORIZONTAL"))
end

function StatusBarMethods:GetOrientation()
    return host.get_orientation(getId(self))
end

function StatusBarMethods:SetStatusBarTexture(tex)
    self._statusBarTexture = tex
    if type(tex) == "table" and tex.GetTexture then
        host.set_statusbar_texture(getId(self), tex:GetTexture())
    elseif type(tex) == "string" then
        host.set_statusbar_texture(getId(self), tex)
    else
        host.set_statusbar_texture(getId(self), nil)
    end
end

function StatusBarMethods:GetStatusBarTexture()
    return self._statusBarTexture
end

function StatusBarMethods:SetStatusBarColor(r, g, b, a)
    self._statusBarColor = { tonumber(r) or 1, tonumber(g) or 1, tonumber(b) or 1, a == nil and 1 or tonumber(a) or 1 }
    host.set_statusbar_color(
        getId(self),
        self._statusBarColor[1],
        self._statusBarColor[2],
        self._statusBarColor[3],
        self._statusBarColor[4]
    )
end

function StatusBarMethods:GetStatusBarColor()
    local c = self._statusBarColor or { 0.25, 0.72, 0.35, 1 }
    return c[1], c[2], c[3], c[4]
end

-- Cooldown methods
local CooldownMethods = setmetatable({}, { __index = FrameMethods })

function CooldownMethods:SetCooldown(start, duration)
    host.set_cooldown(getId(self), tonumber(start) or 0, tonumber(duration) or 0)
end

function CooldownMethods:Clear()
    host.set_cooldown(getId(self), 0, 0)
end

function CooldownMethods:SetReverse(flag)
    host.set_cooldown_reverse(getId(self), flag == true)
end

function CooldownMethods:SetDrawEdge(_) end
function CooldownMethods:SetDrawSwipe(_) end

local METHOD_TABLES = {
    Frame = FrameMethods,
    Button = ButtonMethods,
    CheckButton = ButtonMethods,
    EditBox = EditBoxMethods,
    Slider = SliderMethods,
    ScrollFrame = ScrollFrameMethods,
    StatusBar = StatusBarMethods,
    Cooldown = CooldownMethods,
    Model = FrameMethods,
    PlayerModel = FrameMethods,
    DressUpModel = FrameMethods,
    ModelScene = FrameMethods,
    Texture = TextureMethods,
    MaskTexture = TextureMethods,
    FontString = FontStringMethods,
}

wrapFrame = function(id, widgetType, name)
    local mt = { __index = METHOD_TABLES[widgetType] or FrameMethods }
    local obj = setmetatable({ __lychee_id = id }, mt)
    framesById[id] = obj
    if type(name) == "string" and name ~= "" then
        _G[name] = obj
    end
    return obj
end

-- Create UIParent root
local uiParentId = host.get_uiparent_id()
_G.UIParent = wrapFrame(uiParentId, "Frame", "UIParent")

-- Locale-matched default font matching Blizzard_Fonts_Shared/Shared/GameFonts.xml
local locale = host.get_locale()
local defaultFont = "Fonts\\FRIZQT__.TTF"
if locale == "zhCN" then
    defaultFont = "Fonts\\ARKai_T.ttf"
elseif locale == "zhTW" then
    defaultFont = "Fonts\\blei00d.TTF"
elseif locale == "koKR" then
    defaultFont = "Fonts\\2002.TTF"
end

-- Standard font objects
local function registerFontObject(name, height)
    local fo = { font = defaultFont, height = height, flags = "" }
    fontObjects[name] = fo
    _G[name] = fo
end
registerFontObject("GameFontNormal", 14)
registerFontObject("GameFontNormalLarge", 16)
registerFontObject("GameFontHighlightSmall", 12)
registerFontObject("GameFontDisableSmall", 11)
registerFontObject("ChatFontNormal", 14)

_G.STANDARD_TEXT_FONT = defaultFont
_G.UISpecialFrames = {}
_G.CloseSpecialWindows = function()
    local closed = false
    for i = #_G.UISpecialFrames, 1, -1 do
        local name = _G.UISpecialFrames[i]
        local frame = type(name) == "string" and _G[name] or nil
        if frame and type(frame.IsShown) == "function" and frame:IsShown() then
            if type(frame.Hide) == "function" then
                frame:Hide()
                closed = true
                break
            end
        end
    end
    return closed
end
_G.SlashCmdList = {}
_G.DEFAULT_CHAT_FRAME = {
    AddMessage = function(_, msg)
        host.record_print(tostring(msg or ""))
    end,
}

-- Core WoW globals
function _G.CreateFrame(frameType, name, parent, template)
    if type(parent) == "string" then
        parent = _G[parent]
    end
    local pid = parent and getId(parent) or uiParentId
    local wt = tostring(frameType or "Frame")
    local id = host.create_frame(wt, name, pid)
    local frame = wrapFrame(id, wt, name)
    if type(template) == "string" and template:find("BackdropTemplate", 1, true) then
        frame.backdropInfo = nil
    end
    return frame
end

function _G.print(...)
    local n = select("#", ...)
    local parts = {}
    for i = 1, n do
        parts[i] = tostring(select(i, ...))
    end
    host.record_print(table.concat(parts, "\t"))
end

function _G.GetBuildInfo()
    return host.get_build_info()
end

function _G.GetLocale()
    return host.get_locale()
end

function _G.GetTime()
    return host.get_time()
end

function _G.debugprofilestop()
    return host.get_time() * 1000.0
end

function _G.InCombatLockdown()
    return host.in_combat()
end

function _G.IsLoggedIn()
    return host.is_logged_in()
end

function _G.IsPlayerInWorld()
    return host.is_logged_in()
end

function _G.UnitExists(unit)
    return host.unit_exists(tostring(unit or ""))
end

function _G.UnitName(unit)
    local name, realm = host.unit_full_name(tostring(unit or ""))
    return name, realm
end

function _G.UnitFullName(unit)
    return host.unit_full_name(tostring(unit or ""))
end

function _G.UnitGUID(unit)
    return host.unit_guid(tostring(unit or ""))
end

function _G.UnitClass(unit)
    return host.unit_class(tostring(unit or ""))
end

function _G.UnitLevel(unit)
    return host.unit_level(tostring(unit or ""))
end

function _G.UnitHealth(unit)
    return host.unit_health(tostring(unit or ""))
end

function _G.UnitHealthMax(unit)
    return host.unit_health_max(tostring(unit or ""))
end

function _G.UnitPower(unit, powerType)
    return host.unit_power(tostring(unit or ""), powerType and tonumber(powerType) or nil)
end

function _G.UnitPowerMax(unit, powerType)
    return host.unit_power_max(tostring(unit or ""), powerType and tonumber(powerType) or nil)
end

function _G.UnitPowerType(unit)
    return host.unit_power_type(tostring(unit or ""))
end

function _G.UnitRace(unit)
    if not _G.UnitExists(unit) then return nil, nil, nil end
    return "Human", "Human", 1
end

function _G.UnitSex(unit)
    if not _G.UnitExists(unit) then return nil end
    return 2
end

function _G.UnitIsPlayer(unit)
    local guid = _G.UnitGUID(unit)
    return type(guid) == "string" and guid:sub(1, 7) == "Player-"
end

function _G.UnitIsDead(unit)
    return _G.UnitExists(unit) and _G.UnitHealth(unit) <= 0
end

function _G.UnitIsDeadOrGhost(unit)
    return _G.UnitIsDead(unit)
end

function _G.UnitIsGhost(_)
    return false
end

function _G.UnitIsConnected(unit)
    return _G.UnitExists(unit)
end

function _G.UnitIsEnemy(unitA, unitB)
    return _G.UnitExists(unitA) and _G.UnitExists(unitB) and not _G.UnitIsUnit(unitA, unitB) and unitB == "target"
end

function _G.UnitIsFriend(unitA, unitB)
    return _G.UnitExists(unitA) and _G.UnitExists(unitB) and not _G.UnitIsEnemy(unitA, unitB)
end

function _G.UnitIsUnit(unitA, unitB)
    local gA, gB = _G.UnitGUID(unitA), _G.UnitGUID(unitB)
    return gA ~= nil and gA == gB
end

function _G.UnitReaction(unitA, unitB)
    if not _G.UnitExists(unitA) or not _G.UnitExists(unitB) then return nil end
    return _G.UnitIsEnemy(unitA, unitB) and 2 or 5
end

function _G.UnitAffectingCombat(unit)
    if unit == "player" then return _G.InCombatLockdown() end
    return false
end

function _G.UnitFactionGroup(unit)
    if not _G.UnitExists(unit) then return nil, nil end
    return "Alliance", "Alliance"
end

function _G.UnitInParty(_) return false end
function _G.UnitInRaid(_) return nil end
function _G.UnitIsAFK(_) return false end
function _G.UnitIsDND(_) return false end
function _G.UnitClassification(unit)
    return _G.UnitExists(unit) and "normal" or "trivial"
end
function _G.UnitCreatureType(unit)
    return _G.UnitExists(unit) and "Humanoid" or nil
end

function _G.GetNormalizedRealmName()
    return "EmulatedRealm"
end

function _G.GetCurrentRegion()
    return 5
end

function _G.GetCurrentRegionName()
    return "CN"
end

function _G.GetRealZoneText()
    local z = host.get_zone_info()
    return z or ""
end

function _G.GetZoneText()
    local z = host.get_zone_info()
    return z or ""
end

function _G.GetSubZoneText()
    local _, sz = host.get_zone_info()
    return sz or ""
end

function _G.GetFramerate() return 60.0 end
function _G.GetNetStats() return 0, 0, 12, 14 end
function _G.IsMounted() return false end
function _G.IsFlying() return false end
function _G.IsResting() return true end
function _G.GetMoney() return 0 end
function _G.GetServerTime()
    return 1735689600 + math.floor(host.get_time())
end
function _G.IsInGroup(_) return false end
function _G.IsInRaid(_) return false end
function _G.GetNumGroupMembers(_) return 0 end
function _G.GetNumSubgroupMembers(_) return 0 end
function _G.IsInInstance() return false, "none" end

function _G.GetCurrentKeyBoardFocus()
    local fid = host.get_focused_editbox()
    return fid and framesById[fid] or nil
end

function _G.GetMouseFoci()
    local hid = host.get_hovered_frame()
    if hid and framesById[hid] then
        return { framesById[hid] }
    end
    return {}
end

function _G.GetMouseFocus()
    local hid = host.get_hovered_frame()
    return hid and framesById[hid] or nil
end

function _G.IsMouseButtonDown(button)
    return host.is_mouse_button_down(button and tostring(button) or nil)
end

function _G.GetCursorPosition()
    return host.get_pointer_position()
end

function _G.GetRealmName()
    return "EmulatedRealm"
end

_G.SOUNDKIT = setmetatable({
    IG_MAINMENU_OPTION_CHECKBOX_ON = 856,
    IG_MAINMENU_OPTION_CHECKBOX_OFF = 857,
    IG_MAINMENU_OPEN = 850,
    IG_MAINMENU_CLOSE = 851,
    U_CHAT_SCROLL_BUTTON = 1115,
    GS_TITLE_OPTION_OK = 798,
}, { __index = function(_, _) return 0 end })

-- Real TOOLTIP-strata GameTooltip implementation
local function createGameTooltip()
    local tip = _G.CreateFrame("Frame", "GameTooltip", _G.UIParent)
    tip:SetFrameStrata("TOOLTIP")
    tip:SetFrameLevel(100)
    tip:SetClampedToScreen(true)
    tip:SetBackdrop({ edgeSize = 1 })
    tip:SetBackdropColor(0.06, 0.06, 0.08, 0.96)
    tip:SetBackdropBorderColor(0.35, 0.35, 0.40, 0.9)
    tip:Hide()
    tip._owner = nil
    tip._lines = {}
    tip._linePool = {}

    function tip:SetOwner(owner, anchor, xOff, yOff)
        self._owner = owner
        self._anchor = anchor or "ANCHOR_RIGHT"
        self:ClearLines()
        self:ClearAllPoints()
        local ox = tonumber(xOff) or 0
        local oy = tonumber(yOff) or 0
        if self._anchor == "ANCHOR_CURSOR" then
            local cx, cy = _G.GetCursorPosition()
            local s = _G.UIParent:GetEffectiveScale()
            if s <= 0 then s = 1 end
            self:SetPoint("BOTTOMLEFT", _G.UIParent, "BOTTOMLEFT", cx / s + 12 + ox, cy / s + 12 + oy)
        elseif self._anchor == "ANCHOR_TOP" or self._anchor == "ANCHOR_TOPLEFT" then
            self:SetPoint("BOTTOMLEFT", owner or _G.UIParent, "TOPLEFT", ox, 6 + oy)
        elseif self._anchor == "ANCHOR_BOTTOM" or self._anchor == "ANCHOR_BOTTOMRIGHT" then
            self:SetPoint("TOPLEFT", owner or _G.UIParent, "BOTTOMLEFT", ox, -6 + oy)
        elseif self._anchor == "ANCHOR_LEFT" then
            self:SetPoint("TOPRIGHT", owner or _G.UIParent, "TOPLEFT", -6 + ox, oy)
        else
            self:SetPoint("TOPLEFT", owner or _G.UIParent, "TOPRIGHT", 6 + ox, oy)
        end
    end

    function tip:IsOwned(frame)
        return self._owner == frame and self:IsShown()
    end

    function tip:GetOwner()
        return self._owner
    end

    function tip:ClearLines()
        self._lines = {}
        for i = 1, #self._linePool do
            self._linePool[i].left:Hide()
            self._linePool[i].right:Hide()
        end
    end

    function tip:SetText(text, r, g, b, a, wrap)
        self:ClearLines()
        self:AddLine(text, r or 1, g or 0.82, b or 0, wrap)
        self:Show()
    end

    function tip:AddLine(text, r, g, b, wrap)
        if text == nil then return end
        self._lines[#self._lines + 1] = {
            left = tostring(text),
            lr = r or 1, lg = g or 1, lb = b or 1,
            wrap = wrap == true,
        }
    end

    function tip:AddDoubleLine(leftText, rightText, lr, lg, lb, rr, rg, rb)
        self._lines[#self._lines + 1] = {
            left = tostring(leftText or ""),
            right = tostring(rightText or ""),
            lr = lr or 1, lg = lg or 1, lb = lb or 1,
            rr = rr or 1, rg = rg or 1, rb = rb or 1,
        }
    end

    local origShow = tip.Show
    function tip:Show()
        local y = -10
        local maxW = 60
        for i = 1, #self._lines do
            local entry = self._lines[i]
            local slot = self._linePool[i]
            if not slot then
                local lf = self:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
                lf:SetJustifyH("LEFT")
                local rf = self:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
                rf:SetJustifyH("RIGHT")
                slot = { left = lf, right = rf }
                self._linePool[i] = slot
            end
            local fsSize = (i == 1) and 14 or 12
            slot.left:SetFont(defaultFont, fsSize, "")
            slot.left:SetTextColor(entry.lr, entry.lg, entry.lb, 1)
            slot.left:SetText(entry.left)
            slot.left:ClearAllPoints()
            slot.left:SetPoint("TOPLEFT", self, "TOPLEFT", 10, y)
            slot.left:Show()
            local lw = slot.left:GetStringWidth()
            local rw = 0
            if entry.right and entry.right ~= "" then
                slot.right:SetFont(defaultFont, fsSize, "")
                slot.right:SetTextColor(entry.rr, entry.rg, entry.rb, 1)
                slot.right:SetText(entry.right)
                slot.right:ClearAllPoints()
                slot.right:SetPoint("TOPRIGHT", self, "TOPRIGHT", -10, y)
                slot.right:Show()
                rw = slot.right:GetStringWidth() + 18
            else
                slot.right:Hide()
            end
            if lw + rw > maxW then maxW = lw + rw end
            y = y - (fsSize + 6)
        end
        self:SetSize(math.min(460, maxW + 20), math.max(28, -y + 6))
        origShow(self)
    end

    return tip
end
_G.GameTooltip = createGameTooltip()

-- Real DIALOG-strata MenuUtil.CreateContextMenu implementation
local activeContextMenu
_G.MenuUtil = {}
function _G.MenuUtil.CreateContextMenu(owner, generator)
    if activeContextMenu then
        activeContextMenu:Hide()
    end
    local menu = activeContextMenu
    if not menu then
        menu = _G.CreateFrame("Frame", "LycheeEmulateContextMenu", _G.UIParent)
        menu:SetFrameStrata("DIALOG")
        menu:SetFrameLevel(200)
        menu:SetClampedToScreen(true)
        menu:EnableMouse(true)
        menu:SetBackdrop({ edgeSize = 1 })
        menu:SetBackdropColor(0.08, 0.08, 0.10, 0.98)
        menu:SetBackdropBorderColor(0.32, 0.32, 0.38, 0.95)
        menu._items = {}
        table.insert(_G.UISpecialFrames, "LycheeEmulateContextMenu")
        activeContextMenu = menu
    end
    for i = 1, #menu._items do
        menu._items[i]:Hide()
    end
    local entries = {}
    local desc = {}
    function desc:CreateTitle(text)
        entries[#entries + 1] = { kind = "title", text = tostring(text or "") }
    end
    function desc:CreateDivider()
        entries[#entries + 1] = { kind = "divider" }
    end
    function desc:CreateButton(text, onClick, data)
        entries[#entries + 1] = { kind = "button", text = tostring(text or ""), onClick = onClick, data = data }
    end
    function desc:CreateCheckbox(text, isSelected, setSelected, data)
        entries[#entries + 1] = { kind = "checkbox", text = tostring(text or ""), isSelected = isSelected, setSelected = setSelected, data = data }
    end
    function desc:CreateRadio(text, isSelected, setSelected, data)
        entries[#entries + 1] = { kind = "checkbox", text = tostring(text or ""), isSelected = isSelected, setSelected = setSelected, data = data }
    end
    if type(generator) == "function" then
        local ok, err = pcall(generator, owner, desc)
        if not ok then host.record_lua_error(tostring(err)) end
    end
    local y = -6
    local maxW = 140
    for i = 1, #entries do
        local e = entries[i]
        local row = menu._items[i]
        if not row then
            row = _G.CreateFrame("Button", nil, menu)
            local bg = row:CreateTexture(nil, "BACKGROUND")
            bg:SetAllPoints(row)
            bg:SetColorTexture(0, 0, 0, 0)
            row._bg = bg
            local lbl = row:CreateFontString(nil, "OVERLAY", "GameFontHighlightSmall")
            lbl:SetPoint("LEFT", 10, 0)
            lbl:SetJustifyH("LEFT")
            row._lbl = lbl
            row:SetScript("OnEnter", function(self)
                if self._clickable then self._bg:SetColorTexture(0.18, 0.17, 0.20, 1) end
            end)
            row:SetScript("OnLeave", function(self)
                self._bg:SetColorTexture(0, 0, 0, 0)
            end)
            menu._items[i] = row
        end
        row:ClearAllPoints()
        row:SetPoint("TOPLEFT", menu, "TOPLEFT", 4, y)
        row:SetPoint("TOPRIGHT", menu, "TOPRIGHT", -4, y)
        if e.kind == "divider" then
            row._clickable = false
            row:SetHeight(7)
            row._bg:SetColorTexture(0.25, 0.25, 0.30, 0.7)
            row._lbl:SetText("")
            row:SetScript("OnClick", nil)
            y = y - 7
        elseif e.kind == "title" then
            row._clickable = false
            row:SetHeight(22)
            row._bg:SetColorTexture(0, 0, 0, 0)
            row._lbl:SetFont(defaultFont, 12, "")
            row._lbl:SetTextColor(0.60, 0.60, 0.64, 1)
            row._lbl:SetText(e.text)
            row:SetScript("OnClick", nil)
            maxW = math.max(maxW, row._lbl:GetStringWidth() + 28)
            y = y - 22
        else
            row._clickable = true
            row:SetHeight(24)
            row._bg:SetColorTexture(0, 0, 0, 0)
            row._lbl:SetFont(defaultFont, 13, "")
            row._lbl:SetTextColor(0.94, 0.93, 0.91, 1)
            local prefix = ""
            if e.kind == "checkbox" and type(e.isSelected) == "function" then
                prefix = e.isSelected(e.data) and "[x] " or "[ ] "
            end
            row._lbl:SetText(prefix .. e.text)
            row:SetScript("OnClick", function()
                menu:Hide()
                if e.kind == "checkbox" and type(e.setSelected) == "function" then
                    e.setSelected(e.data)
                elseif type(e.onClick) == "function" then
                    e.onClick(e.data)
                end
            end)
            maxW = math.max(maxW, row._lbl:GetStringWidth() + 28)
            y = y - 24
        end
        row:Show()
    end
    menu:SetSize(maxW, math.max(24, -y + 6))
    menu:ClearAllPoints()
    local cx, cy = _G.GetCursorPosition()
    local s = _G.UIParent:GetEffectiveScale()
    if s <= 0 then s = 1 end
    menu:SetPoint("TOPLEFT", _G.UIParent, "BOTTOMLEFT", cx / s, cy / s)
    menu:Show()
    return menu
end

function _G.IsShiftKeyDown() return host.modifier_down("shift") end
function _G.IsControlKeyDown() return host.modifier_down("ctrl") end
function _G.IsAltKeyDown() return host.modifier_down("alt") end

function _G.GetScreenWidth()
    local w = host.get_screen_size()
    return w
end

function _G.GetScreenHeight()
    local _, h = host.get_screen_size()
    return h
end

function _G.GetPhysicalScreenSize()
    return host.get_physical_screen_size()
end

function _G.GetCVar(name)
    return host.get_cvar(tostring(name or ""))
end

function _G.SetCVar(name, value)
    host.set_cvar(tostring(name or ""), value == nil and "" or tostring(value))
    return true
end

function _G.GetCVarBool(name)
    local v = _G.GetCVar(name)
    return v == "1" or v == "true"
end

_G.C_CVar = {
    GetCVar = _G.GetCVar,
    SetCVar = _G.SetCVar,
    GetCVarBool = _G.GetCVarBool,
}

-- Key bindings storage so ReceiverBindings works cleanly
local bindingsByKey = {}
local bindingsByAction = {}

function _G.GetCurrentBindingSet()
    return 1
end

function _G.GetBindingKey(action)
    local keys = bindingsByAction[action]
    if not keys or #keys == 0 then return nil end
    return unpack(keys)
end

function _G.GetBindingAction(key, _checkOverride)
    return bindingsByKey[key] or ""
end

function _G.SetBinding(key, action)
    local old = bindingsByKey[key]
    if old and bindingsByAction[old] then
        for i = #bindingsByAction[old], 1, -1 do
            if bindingsByAction[old][i] == key then
                table.remove(bindingsByAction[old], i)
            end
        end
    end
    if action and action ~= "" then
        bindingsByKey[key] = action
        bindingsByAction[action] = bindingsByAction[action] or {}
        table.insert(bindingsByAction[action], key)
    else
        bindingsByKey[key] = nil
    end
    return true
end

function _G.SaveBindings(_) return true end
function _G.PlaySound(_) end

-- Utility library functions used by WoW addons
function _G.wipe(t)
    if type(t) ~= "table" then return t end
    for k in pairs(t) do
        t[k] = nil
    end
    return t
end

_G.tinsert = table.insert
_G.tremove = table.remove
_G.format = string.format
_G.strlen = string.len
_G.strsub = string.sub
_G.strupper = string.upper
_G.strlower = string.lower
_G.strfind = string.find
_G.strmatch = string.match

function _G.strtrim(s, chars)
    if type(s) ~= "string" then return "" end
    local pat = chars and ("[" .. chars .. "]") or "%s"
    return (s:gsub("^" .. pat .. "+", ""):gsub(pat .. "+$", ""))
end

function _G.strsplit(delim, str, pieces)
    if type(str) ~= "string" then return "" end
    if delim == "" then return str end
    local out = {}
    local start = 1
    while true do
        if pieces and #out + 1 >= pieces then
            out[#out + 1] = str:sub(start)
            break
        end
        local s, e = str:find(delim, start, true)
        if not s then
            out[#out + 1] = str:sub(start)
            break
        end
        out[#out + 1] = str:sub(start, s - 1)
        start = e + 1
    end
    return unpack(out)
end

function _G.strjoin(delim, ...)
    local parts = {}
    local n = select("#", ...)
    for i = 1, n do
        parts[i] = tostring(select(i, ...))
    end
    return table.concat(parts, delim)
end

function _G.strsplittable(delim, str, pieces)
    if type(str) ~= "string" then return {} end
    if delim == "" then return { str } end
    local out = {}
    local start = 1
    while true do
        if pieces and #out + 1 >= pieces then
            out[#out + 1] = str:sub(start)
            break
        end
        local s, e = str:find(delim, start, true)
        if not s then
            out[#out + 1] = str:sub(start)
            break
        end
        out[#out + 1] = str:sub(start, s - 1)
        start = e + 1
    end
    return out
end

function _G.strconcat(...)
    return _G.strjoin("", ...)
end

function _G.tostringall(...)
    local n = select("#", ...)
    local out = {}
    for i = 1, n do
        out[i] = tostring(select(i, ...))
    end
    return unpack(out, 1, n)
end

function _G.CopyTable(settings, shallow)
    if type(settings) ~= "table" then return settings end
    local copy = {}
    for k, v in pairs(settings) do
        if type(v) == "table" and not shallow then
            copy[k] = _G.CopyTable(v, false)
        else
            copy[k] = v
        end
    end
    return copy
end

function _G.tContains(tbl, item)
    if type(tbl) ~= "table" then return false end
    for _, v in pairs(tbl) do
        if v == item then return true end
    end
    return false
end

function _G.tIndexOf(tbl, item)
    if type(tbl) ~= "table" then return nil end
    for i = 1, #tbl do
        if tbl[i] == item then return i end
    end
    return nil
end

function _G.tDeleteItem(tbl, item)
    if type(tbl) ~= "table" then return end
    local i = 1
    while tbl[i] ~= nil do
        if tbl[i] == item then
            table.remove(tbl, i)
        else
            i = i + 1
        end
    end
end

function _G.tInvert(tbl)
    local out = {}
    if type(tbl) ~= "table" then return out end
    for k, v in pairs(tbl) do
        out[v] = k
    end
    return out
end

function _G.tFilter(tbl, pred, isIndexTable)
    local out = {}
    if type(tbl) ~= "table" or type(pred) ~= "function" then return out end
    if isIndexTable then
        for i = 1, #tbl do
            if pred(tbl[i]) then out[#out + 1] = tbl[i] end
        end
    else
        for k, v in pairs(tbl) do
            if pred(v) then out[k] = v end
        end
    end
    return out
end

_G.TableUtil = {
    CopyTable = _G.CopyTable,
    Contains = _G.tContains,
    IndexOf = _G.tIndexOf,
    FindIf = function(tbl, pred)
        for i = 1, #tbl do
            if pred(tbl[i]) then return i, tbl[i] end
        end
        return nil, nil
    end,
    Transform = function(tbl, fn)
        local out = {}
        for k, v in pairs(tbl) do out[k] = fn(v) end
        return out
    end,
    IsEmpty = function(tbl)
        return type(tbl) ~= "table" or next(tbl) == nil
    end,
    GetKeys = function(tbl)
        local out = {}
        for k in pairs(tbl) do out[#out + 1] = k end
        return out
    end,
    GetValues = function(tbl)
        local out = {}
        for _, v in pairs(tbl) do out[#out + 1] = v end
        return out
    end,
}

-- Pure-Lua 32-bit `bit` library matching WoW's built-in bitlib
local function toU32(x)
    local n = math.floor(tonumber(x) or 0) % 4294967296
    if n < 0 then n = n + 4294967296 end
    return n
end

local function bitOp(a, b, mode)
    local x, y = toU32(a), toU32(b)
    local res, p = 0, 1
    for _ = 1, 32 do
        local bx = x % 2
        local by = y % 2
        local bitVal = 0
        if mode == 1 then
            bitVal = (bx == 1 and by == 1) and 1 or 0
        elseif mode == 2 then
            bitVal = (bx == 1 or by == 1) and 1 or 0
        else
            bitVal = (bx ~= by) and 1 or 0
        end
        if bitVal == 1 then res = res + p end
        x = (x - bx) / 2
        y = (y - by) / 2
        p = p * 2
    end
    return res
end

_G.bit = {
    band = function(a, ...)
        local r = toU32(a)
        for i = 1, select("#", ...) do r = bitOp(r, select(i, ...), 1) end
        return r
    end,
    bor = function(a, ...)
        local r = toU32(a)
        for i = 1, select("#", ...) do r = bitOp(r, select(i, ...), 2) end
        return r
    end,
    bxor = function(a, ...)
        local r = toU32(a)
        for i = 1, select("#", ...) do r = bitOp(r, select(i, ...), 3) end
        return r
    end,
    bnot = function(a)
        return 4294967295 - toU32(a)
    end,
    lshift = function(a, n)
        local shift = (math.floor(tonumber(n) or 0)) % 32
        return toU32(toU32(a) * (2 ^ shift))
    end,
    rshift = function(a, n)
        local shift = (math.floor(tonumber(n) or 0)) % 32
        return math.floor(toU32(a) / (2 ^ shift))
    end,
    arshift = function(a, n)
        local shift = (math.floor(tonumber(n) or 0)) % 32
        local u = toU32(a)
        local shifted = math.floor(u / (2 ^ shift))
        if u >= 2147483648 and shift > 0 then
            shifted = shifted + (4294967296 - (2 ^ (32 - shift)))
        end
        return shifted
    end,
}

function _G.Mixin(object, ...)
    for i = 1, select("#", ...) do
        local mixin = select(i, ...)
        if type(mixin) == "table" then
            for k, v in pairs(mixin) do
                object[k] = v
            end
        end
    end
    return object
end

function _G.CreateFromMixins(...)
    return _G.Mixin({}, ...)
end

_G.ColorMixin = {
    OnLoad = function(self, r, g, b, a)
        self.r = r or 1
        self.g = g or 1
        self.b = b or 1
        self.a = a or 1
    end,
    GetRGB = function(self) return self.r, self.g, self.b end,
    GetRGBA = function(self) return self.r, self.g, self.b, self.a or 1 end,
    GetRGBAsBytes = function(self)
        return math.floor((self.r or 0) * 255 + 0.5),
            math.floor((self.g or 0) * 255 + 0.5),
            math.floor((self.b or 0) * 255 + 0.5)
    end,
    GetRGBAAsBytes = function(self)
        return math.floor((self.r or 0) * 255 + 0.5),
            math.floor((self.g or 0) * 255 + 0.5),
            math.floor((self.b or 0) * 255 + 0.5),
            math.floor((self.a or 1) * 255 + 0.5)
    end,
    SetRGB = function(self, r, g, b) self.r, self.g, self.b = r, g, b end,
    SetRGBA = function(self, r, g, b, a) self.r, self.g, self.b, self.a = r, g, b, a end,
    GenerateHexColor = function(self)
        local r, g, b, a = self:GetRGBAAsBytes()
        return string.format("%02x%02x%02x%02x", a, r, g, b)
    end,
    GenerateHexColorNoAlpha = function(self)
        local r, g, b = self:GetRGBAsBytes()
        return string.format("%02x%02x%02x", r, g, b)
    end,
    GenerateHexColorMarkup = function(self)
        return "|c" .. self:GenerateHexColor()
    end,
    WrapTextInColorCode = function(self, text)
        return "|c" .. self:GenerateHexColor() .. tostring(text or "") .. "|r"
    end,
    IsEqualTo = function(self, other)
        return type(other) == "table" and self.r == other.r and self.g == other.g and self.b == other.b and (self.a or 1) == (other.a or 1)
    end,
}

function _G.CreateColor(r, g, b, a)
    local c = _G.CreateFromMixins(_G.ColorMixin)
    c:OnLoad(r, g, b, a)
    return c
end

function _G.CreateColorFromBytes(r, g, b, a)
    return _G.CreateColor((r or 0) / 255, (g or 0) / 255, (b or 0) / 255, (a or 255) / 255)
end

function _G.CreateColorFromHexString(hex)
    local s = tostring(hex or "")
    if #s == 8 then
        local a = tonumber(s:sub(1, 2), 16) or 255
        local r = tonumber(s:sub(3, 4), 16) or 255
        local g = tonumber(s:sub(5, 6), 16) or 255
        local b = tonumber(s:sub(7, 8), 16) or 255
        return _G.CreateColorFromBytes(r, g, b, a)
    elseif #s == 6 then
        local r = tonumber(s:sub(1, 2), 16) or 255
        local g = tonumber(s:sub(3, 4), 16) or 255
        local b = tonumber(s:sub(5, 6), 16) or 255
        return _G.CreateColorFromBytes(r, g, b, 255)
    end
    return _G.CreateColor(1, 1, 1, 1)
end

function _G.securecall(fn, ...)
    if type(fn) == "string" then fn = _G[fn] end
    if type(fn) ~= "function" then return nil end
    local ok, a, b, c, d = pcall(fn, ...)
    if ok then return a, b, c, d end
    host.record_lua_error(tostring(a))
    return nil
end

_G.securecallfunction = _G.securecall

function _G.hooksecurefunc(arg1, arg2, arg3)
    local tbl, name, hookFn
    if type(arg1) == "table" then
        tbl, name, hookFn = arg1, arg2, arg3
    else
        tbl, name, hookFn = _G, arg1, arg2
    end
    local orig = tbl[name]
    if type(orig) ~= "function" or type(hookFn) ~= "function" then return end
    tbl[name] = function(...)
        local r1, r2, r3, r4 = orig(...)
        hookFn(...)
        return r1, r2, r3, r4
    end
end

function _G.issecure() return true end
function _G.issecurevariable() return true end

if not _G.issecretvalue then
    function _G.issecretvalue(_) return false end
end
if not _G.canaccessvalue then
    function _G.canaccessvalue(_) return true end
end
function _G.scrubsecretvalues(...) return ... end

-- C_Timer backed by deterministic virtual microsecond clock
_G.C_Timer = {}

function _G.C_Timer.After(seconds, callback)
    if type(callback) ~= "function" then return end
    local delayUs = math.max(0, math.floor((tonumber(seconds) or 0) * 1000000.0 + 0.5))
    local id = nextTimerId
    nextTimerId = nextTimerId + 1
    timerEntries[id] = { cb = callback, cancelled = false, intervalUs = nil, remaining = 1 }
    host.schedule_timer(id, delayUs)
end

function _G.C_Timer.NewTimer(seconds, callback)
    local delayUs = math.max(0, math.floor((tonumber(seconds) or 0) * 1000000.0 + 0.5))
    local id = nextTimerId
    nextTimerId = nextTimerId + 1
    local entry = { cb = callback, cancelled = false, intervalUs = nil, remaining = 1 }
    timerEntries[id] = entry
    local handle = {
        Cancel = function() entry.cancelled = true end,
        IsCancelled = function() return entry.cancelled end,
    }
    entry.handle = handle
    host.schedule_timer(id, delayUs)
    return handle
end

function _G.C_Timer.NewTicker(seconds, callback, iterations)
    local delayUs = math.max(1000, math.floor((tonumber(seconds) or 0.016) * 1000000.0 + 0.5))
    local id = nextTimerId
    nextTimerId = nextTimerId + 1
    local entry = {
        cb = callback,
        cancelled = false,
        intervalUs = delayUs,
        remaining = iterations and tonumber(iterations) or nil,
    }
    timerEntries[id] = entry
    local handle = {
        Cancel = function() entry.cancelled = true end,
        IsCancelled = function() return entry.cancelled end,
    }
    entry.handle = handle
    host.schedule_timer(id, delayUs)
    return handle
end

-- Core Blizzard Enum & Constants defaults (augmented by `.lycsrc` snapshot overlay when cached)
_G.Enum = {
    PowerType = {
        Mana = 0, Rage = 1, Focus = 2, Energy = 3, ComboPoints = 4, Runes = 5,
        RunicPower = 6, SoulShards = 7, LunarPower = 8, HolyPower = 9, Alternate = 10,
        Maelstrom = 11, Chi = 12, Insanity = 13, ArcaneCharges = 16, Fury = 17,
        Pain = 18, Essence = 19,
    },
    ItemQuality = {
        Poor = 0, Common = 1, Standard = 1, Uncommon = 2, Good = 2,
        Rare = 3, Epic = 4, Legendary = 5, Artifact = 6, Heirloom = 7, WoWToken = 8,
    },
    InventoryType = {
        IndexNonEquipType = 0, IndexHeadType = 1, IndexNeckType = 2, IndexShoulderType = 3,
        IndexBodyType = 4, IndexChestType = 5, IndexWaistType = 6, IndexLegsType = 7,
        IndexFeetType = 8, IndexWristType = 9, IndexHandType = 10, IndexFingerType = 11,
        IndexTrinketType = 12, IndexWeaponType = 13, IndexShieldType = 14, IndexRangedType = 15,
        IndexCloakType = 16, Index2HweaponType = 17, IndexBagType = 18, IndexTabardType = 19,
        IndexRobeType = 20, IndexWeaponmainhandType = 21, IndexWeaponoffhandType = 22,
        IndexHoldableType = 23, IndexAmmoType = 24, IndexThrownType = 25,
    },
    BagIndex = {
        Backpack = 0, Bag_1 = 1, Bag_2 = 2, Bag_3 = 3, Bag_4 = 4, ReagentBag = 5,
    },
    UIMapType = {
        Cosmic = 0, World = 1, Continent = 2, Zone = 3, Dungeon = 4, Micro = 5, Orphan = 6,
    },
    AddOnEnableState = {
        None = 0, Some = 1, All = 2,
    },
    SpellBookSpellBank = {
        Player = 0, Pet = 1,
    },
    SendAddonMessageResult = {
        Success = 0, InvalidPrefix = 1, InvalidMessage = 2, AddonMessageThrottle = 3,
        InvalidChatType = 4, NotInGroup = 5, TargetRequired = 6, InvalidChannel = 7,
        ChannelThrottle = 8, GeneralError = 9, AddOnMessageLockdown = 10, TargetOffline = 11,
    },
}
_G.Constants = {}

-- C_AddOns (full set + legacy global aliases)
local addonEnabledState = {}
_G.C_AddOns = {
    GetNumAddOns = function()
        return host.get_num_addons()
    end,
    GetAddOnInfo = function(indexOrName)
        return host.get_addon_info(indexOrName)
    end,
    DoesAddOnExist = function(addonName)
        return host.does_addon_exist(tostring(addonName or ""))
    end,
    GetAddOnMetadata = function(addonName, field)
        return host.get_addon_metadata(tostring(addonName or ""), tostring(field or ""))
    end,
    IsAddOnLoaded = function(addonName)
        local loaded = host.is_addon_loaded(tostring(addonName or ""))
        return loaded, loaded
    end,
    IsAddOnLoadOnDemand = function(addonName)
        local lod = host.get_addon_metadata(tostring(addonName or ""), "LoadOnDemand")
        return lod == "1"
    end,
    LoadAddOn = function(addonName)
        if host.is_addon_loaded(tostring(addonName or "")) then return true, nil end
        return false, "MISSING"
    end,
    GetAddOnEnableState = function(addonName, _character)
        local key = tostring(addonName or "")
        if addonEnabledState[key] ~= nil then return addonEnabledState[key] end
        return host.does_addon_exist(key) and 2 or 0
    end,
    EnableAddOn = function(addonName, _character)
        addonEnabledState[tostring(addonName or "")] = 2
    end,
    DisableAddOn = function(addonName, _character)
        addonEnabledState[tostring(addonName or "")] = 0
    end,
    SaveAddOns = function() end,
}
_G.GetNumAddOns = _G.C_AddOns.GetNumAddOns
_G.GetAddOnInfo = _G.C_AddOns.GetAddOnInfo
_G.GetAddOnMetadata = _G.C_AddOns.GetAddOnMetadata
_G.IsAddOnLoaded = _G.C_AddOns.IsAddOnLoaded
_G.LoadAddOn = _G.C_AddOns.LoadAddOn

_G.C_UI = {
    Reload = function() return true end,
}

_G.C_Texture = {
    GetAtlasInfo = function(name)
        return host.get_atlas_info(tostring(name or ""))
    end,
}

_G.C_UIColor = {
    GetColors = function()
        local raw = host.get_all_global_colors()
        for i = 1, #raw do
            local c = raw[i].color
            if type(c) == "table" then
                raw[i].color = _G.CreateColor(c.r, c.g, c.b, c.a)
            end
        end
        return raw
    end,
}

_G.C_EncodingUtil = {
    SerializeJSON = function(value, _options)
        return host.json_encode(value)
    end,
    DeserializeJSON = function(text)
        return host.json_decode(tostring(text or ""))
    end,
    EncodeBase64 = function(text, _variant)
        return host.base64_encode(tostring(text or ""))
    end,
    DecodeBase64 = function(text, _variant)
        return host.base64_decode(tostring(text or ""))
    end,
}

_G.C_StringUtil = {
    EscapeQuotedCodes = function(text)
        return (tostring(text or ""):gsub("|", "||"))
    end,
    StripHyperlinks = function(text)
        local s = tostring(text or "")
        s = s:gsub("|H[^|]*|h([^|]*)|h", "%1")
        s = s:gsub("|c%x%x%x%x%x%x%x%x", "")
        s = s:gsub("|r", "")
        return s
    end,
    TruncateWhenZero = function(num)
        local n = tonumber(num) or 0
        return n == 0 and "" or tostring(n)
    end,
    WrapString = function(text, prefix, suffix)
        return tostring(prefix or "") .. tostring(text or "") .. tostring(suffix or "")
    end,
}

_G.C_DateAndTime = {
    GetCurrentCalendarTime = function()
        local sec = math.floor(host.get_time())
        local minute = math.floor(sec / 60) % 60
        local hour = math.floor(sec / 3600) % 24
        return {
            year = 2026,
            month = 1,
            monthDay = 1,
            weekday = 5,
            hour = hour,
            minute = minute,
        }
    end,
    GetServerTimeLocal = function()
        return _G.GetServerTime()
    end,
    GetSecondsUntilDailyReset = function()
        return 86400 - (math.floor(host.get_time()) % 86400)
    end,
    GetSecondsUntilWeeklyReset = function()
        return 604800 - (math.floor(host.get_time()) % 604800)
    end,
    AdjustTimeByMinutes = function(cal, minutes)
        local out = _G.CopyTable(cal)
        local total = (out.hour or 0) * 60 + (out.minute or 0) + (tonumber(minutes) or 0)
        out.hour = math.floor(total / 60) % 24
        out.minute = total % 60
        return out
    end,
    AdjustTimeByDays = function(cal, days)
        local out = _G.CopyTable(cal)
        out.monthDay = (out.monthDay or 1) + (tonumber(days) or 0)
        return out
    end,
    CompareCalendarTime = function(lhs, rhs)
        local keys = { "year", "month", "monthDay", "hour", "minute" }
        for i = 1, #keys do
            local k = keys[i]
            local a, b = (lhs and lhs[k] or 0), (rhs and rhs[k] or 0)
            if a < b then return 1 elseif a > b then return -1 end
        end
        return 0
    end,
}

_G.C_Spell = {
    GetSpellName = function(spellId)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0))
    end,
    GetSpellInfo = function(spellId)
        local id = math.floor(tonumber(spellId) or 0)
        local name = host.get_spell_name(id)
        if not name then return nil end
        return {
            name = name,
            spellID = id,
            iconID = 134400,
            originalIconID = 134400,
            castTime = 0,
            minRange = 0,
            maxRange = 40,
        }
    end,
    GetSpellTexture = function(spellId)
        local id = math.floor(tonumber(spellId) or 0)
        if not host.get_spell_name(id) then return nil, nil end
        return 134400, 134400
    end,
    GetSpellDescription = function(spellId)
        local id = math.floor(tonumber(spellId) or 0)
        return host.get_spell_name(id) and "" or nil
    end,
    DoesSpellExist = function(spellId)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0)) ~= nil
    end,
    IsSpellUsable = function(spellId)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0)) ~= nil, false
    end,
    GetSpellCooldown = function(_)
        return { startTime = 0, duration = 0, isEnabled = true, modRate = 1 }
    end,
    GetSpellCharges = function(_)
        return nil
    end,
}

_G.C_SpellBook = {
    IsSpellInSpellBook = function(spellId, _bank, _includeOverrides)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0)) ~= nil
    end,
    IsSpellKnown = function(spellId)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0)) ~= nil
    end,
    GetSpellBookItemName = function(slot, _bank)
        return host.get_spell_name(math.floor(tonumber(slot) or 0)), ""
    end,
}

function _G.GetSpellInfo(spellId)
    local info = _G.C_Spell.GetSpellInfo(spellId)
    if not info then return nil end
    return info.name, nil, info.iconID, info.castTime, info.minRange, info.maxRange, info.spellID, info.originalIconID
end
_G.GetSpellTexture = _G.C_Spell.GetSpellTexture
_G.IsSpellKnown = _G.C_SpellBook.IsSpellKnown

_G.C_Item = {
    GetItemNameByID = function(_) return nil end,
    GetItemIconByID = function(_) return nil end,
    GetItemInfo = function(_) return nil end,
    GetItemInfoInstant = function(_) return nil end,
    GetItemCount = function(_, _includeBank, _includeUses, _includeReagentBank) return 0 end,
    DoesItemExistByID = function(_) return false end,
}
_G.GetItemInfo = _G.C_Item.GetItemInfo
_G.GetItemInfoInstant = _G.C_Item.GetItemInfoInstant
_G.GetItemCount = _G.C_Item.GetItemCount

_G.C_Container = {
    GetContainerNumSlots = function(bagId)
        return bagId == 0 and 16 or 0
    end,
    GetContainerNumFreeSlots = function(bagId)
        return (bagId == 0 and 16 or 0), 0
    end,
    GetContainerItemInfo = function(_, _) return nil end,
    GetContainerItemID = function(_, _) return nil end,
}

_G.C_Map = {
    GetBestMapForUnit = function(unit)
        return _G.UnitExists(unit) and 2339 or nil
    end,
    GetMapInfo = function(mapId)
        local id = math.floor(tonumber(mapId) or 0)
        if id <= 0 then return nil end
        return {
            mapID = id,
            name = _G.GetZoneText(),
            mapType = _G.Enum.UIMapType.Zone,
            parentMapID = 2274,
            flags = 0,
        }
    end,
    GetPlayerMapPosition = function(_, unit)
        if not _G.UnitExists(unit) then return nil end
        return {
            x = 0.5,
            y = 0.5,
            GetXY = function(self) return self.x, self.y end,
        }
    end,
}

local registeredAddonPrefixes = {}
_G.C_ChatInfo = {
    RegisterAddonMessagePrefix = function(prefix)
        local p = tostring(prefix or "")
        if p == "" or #p > 16 then return false end
        registeredAddonPrefixes[p] = true
        return true
    end,
    IsAddonMessagePrefixRegistered = function(prefix)
        return registeredAddonPrefixes[tostring(prefix or "")] == true
    end,
    GetRegisteredAddonMessagePrefixes = function()
        local out = {}
        for p in pairs(registeredAddonPrefixes) do out[#out + 1] = p end
        table.sort(out)
        return out
    end,
    SendAddonMessage = function(prefix, _message, _chatType, _target)
        return registeredAddonPrefixes[tostring(prefix or "")] == true
    end,
}

_G.C_SpecializationInfo = {
    GetSpecialization = function() return 1 end,
    GetSpecializationInfo = function(specIndex)
        local idx = math.floor(tonumber(specIndex) or 1)
        if idx ~= 1 then return nil end
        return 62, "Arcane", "", 135932, "DAMAGER", 1, "INT"
    end,
}
_G.GetSpecialization = _G.C_SpecializationInfo.GetSpecialization
_G.GetSpecializationInfo = _G.C_SpecializationInfo.GetSpecializationInfo

_G.C_PartyInfo = {
    IsPartyFull = function() return false end,
    GetActiveCategories = function() return {} end,
}

_G.C_System = {
    GetFrameStack = function()
        return _G.GetMouseFoci()
    end,
}

_G.C_Console = {
    GetAllCommands = function() return {} end,
}

_G.C_UnitAuras = {
    GetAuraDataByIndex = function(unit, index, _filter)
        return host.get_aura_by_index(tostring(unit or ""), math.floor(tonumber(index) or 0))
    end,
    GetAuraDataByAuraInstanceID = function(unit, auraId)
        return host.get_aura_by_id(tostring(unit or ""), math.floor(tonumber(auraId) or 0))
    end,
}

-- Private API stub registry & Blizzard API catalog tracking (never exposed on `_G`)
local stubEntries = {}
local catalogKnownMethods = {}
local catalogTrackerCache = {}

local function splitApiPath(path)
    local parts = {}
    for seg in tostring(path):gmatch("[^%.]+") do
        parts[#parts + 1] = seg
    end
    return parts
end

local function handleStubResult(origFn, args, matched, ...)
    if matched then
        return ...
    end
    if type(origFn) == "function" then
        return origFn(unpack(args, 1, args.n))
    end
    return nil
end

local function installApiStub(apiName)
    local parts = splitApiPath(apiName)
    if #parts == 0 then return end
    if stubEntries[apiName] then return end

    local parent = _G
    local createdParents = {}
    for i = 1, #parts - 1 do
        local key = parts[i]
        local nextTbl = rawget(parent, key)
        if type(nextTbl) ~= "table" then
            nextTbl = {}
            rawset(parent, key, nextTbl)
            createdParents[#createdParents + 1] = { tbl = parent, key = key }
        end
        parent = nextTbl
    end

    local leafKey = parts[#parts]
    local existed = rawget(parent, leafKey) ~= nil
    local origFn = rawget(parent, leafKey)
    stubEntries[apiName] = {
        parent = parent,
        leafKey = leafKey,
        existed = existed,
        origFn = origFn,
        createdParents = createdParents,
    }
    rawset(parent, leafKey, function(...)
        local args = { n = select("#", ...), ... }
        return handleStubResult(origFn, args, host.call_api_stub(apiName, ...))
    end)
end

local function clearOneApiStub(apiName)
    local entry = stubEntries[apiName]
    if not entry then return end
    if entry.existed then
        rawset(entry.parent, entry.leafKey, entry.origFn)
    else
        rawset(entry.parent, entry.leafKey, nil)
    end
    for i = #entry.createdParents, 1, -1 do
        local cp = entry.createdParents[i]
        local sub = rawget(cp.tbl, cp.key)
        if type(sub) == "table" and next(sub) == nil then
            rawset(cp.tbl, cp.key, nil)
        end
    end
    stubEntries[apiName] = nil
end

local function clearApiStub(apiName)
    if apiName == nil then
        local keys = {}
        for k in pairs(stubEntries) do keys[#keys + 1] = k end
        for i = 1, #keys do clearOneApiStub(keys[i]) end
    else
        clearOneApiStub(tostring(apiName))
    end
end

local function attachCatalogTracker(nsName, nsTbl)
    if getmetatable(nsTbl) ~= nil then return end
    setmetatable(nsTbl, {
        __index = function(_, key)
            local known = catalogKnownMethods[nsName]
            if known and known[key] then
                local full = nsName .. "." .. tostring(key)
                local fn = catalogTrackerCache[full]
                if not fn then
                    fn = function()
                        host.record_unsupported_api(full)
                        return nil
                    end
                    catalogTrackerCache[full] = fn
                end
                return fn
            end
            return nil
        end,
    })
end

local function installApiCatalog(enumsTbl, constsTbl, namespacesTbl)
    if type(enumsTbl) == "table" then
        for enumName, fields in pairs(enumsTbl) do
            local target = rawget(_G.Enum, enumName)
            if type(target) ~= "table" then
                target = {}
                rawset(_G.Enum, enumName, target)
            end
            if type(fields) == "table" then
                for k, v in pairs(fields) do
                    if rawget(target, k) == nil then
                        rawset(target, k, v)
                    end
                end
            end
        end
    end
    if type(constsTbl) == "table" then
        for constName, fields in pairs(constsTbl) do
            local target = rawget(_G.Constants, constName)
            if type(target) ~= "table" then
                target = {}
                rawset(_G.Constants, constName, target)
            end
            if type(fields) == "table" then
                for k, v in pairs(fields) do
                    if rawget(target, k) == nil then
                        rawset(target, k, v)
                    end
                end
            end
        end
    end
    if type(namespacesTbl) == "table" then
        for nsName, methods in pairs(namespacesTbl) do
            local nsTbl = rawget(_G, nsName)
            if type(nsTbl) ~= "table" then
                nsTbl = {}
                rawset(_G, nsName, nsTbl)
            end
            local known = catalogKnownMethods[nsName] or {}
            if type(methods) == "table" then
                for i = 1, #methods do
                    known[methods[i]] = true
                end
            end
            catalogKnownMethods[nsName] = known
            attachCatalogTracker(nsName, nsTbl)
        end
    end
end

-- Careful GlobalStrings lookup fallback on `_G` for uppercase WoW GlobalString tags
local globalStringMisses = {}
if getmetatable(_G) == nil then
    setmetatable(_G, {
        __index = function(_, key)
            if type(key) ~= "string" then return nil end
            if globalStringMisses[key] then return nil end
            if key == "A_Admin" or key:sub(1, 6) == "SLASH_" or key:sub(1, 8) == "BINDING_" then
                return nil
            end
            if not key:match("^[A-Z][A-Z0-9_]+$") then
                return nil
            end
            local val = host.get_global_string(key)
            if val ~= nil then
                return val
            end
            globalStringMisses[key] = true
            return nil
        end,
    })
end

-- EventRegistry
local registryCallbacks = {}
_G.EventRegistry = {
    RegisterCallback = function(_, event, cb, owner)
        registryCallbacks[event] = registryCallbacks[event] or {}
        registryCallbacks[event][owner or cb] = cb
    end,
    UnregisterCallback = function(_, event, owner)
        if registryCallbacks[event] then
            registryCallbacks[event][owner] = nil
        end
    end,
    TriggerEvent = function(_, event, ...)
        local map = registryCallbacks[event]
        if not map then return end
        for owner, cb in pairs(map) do
            pcall(cb, owner, ...)
        end
    end,
}

-- Internal dispatcher returned ONLY to Rust host (never stored in _G)
return {
    dispatch_event = function(frameIds, eventName, ...)
        for i = 1, #frameIds do
            invokeScript(frameIds[i], "OnEvent", eventName, ...)
        end
    end,
    invoke_script = function(id, handlerName, ...)
        invokeScript(id, handlerName, ...)
    end,
    fire_timer = function(timerId)
        local entry = timerEntries[timerId]
        if not entry or entry.cancelled then
            timerEntries[timerId] = nil
            return
        end
        local ok, err = pcall(entry.cb, entry.handle)
        if not ok then
            host.record_lua_error(tostring(err))
        end
        if entry.intervalUs and not entry.cancelled then
            if entry.remaining then
                entry.remaining = entry.remaining - 1
                if entry.remaining <= 0 then
                    timerEntries[timerId] = nil
                    return
                end
            end
            host.schedule_timer(timerId, entry.intervalUs)
        else
            timerEntries[timerId] = nil
        end
    end,
    fire_on_update = function(deltaSec)
        stepAnimationGroups(deltaSec)
        if next(onUpdateFrames) == nil then
            return
        end
        -- Snapshot active OnUpdate IDs in ascending order for 100% deterministic OnUpdate order
        local ids = {}
        for id in pairs(onUpdateFrames) do
            ids[#ids + 1] = id
        end
        table.sort(ids)
        for i = 1, #ids do
            local id = ids[i]
            local s = scriptsById[id]
            if s and s.OnUpdate and host.is_visible(id) then
                invokeScript(id, "OnUpdate", deltaSec)
            end
        end
    end,
    run_slash = function(cmd, args)
        local target = string.lower(tostring(cmd or ""))
        for k, fn in pairs(_G.SlashCmdList) do
            if type(fn) == "function" then
                for idx = 1, 8 do
                    local slash = _G["SLASH_" .. tostring(k) .. tostring(idx)]
                    if type(slash) == "string" and string.lower(slash) == target then
                        local ok, err = pcall(fn, tostring(args or ""))
                        if not ok then
                            host.record_lua_error(tostring(err))
                        end
                        return true
                    end
                end
            end
        end
        return false
    end,
    wrap_existing = function(id, widgetType, name)
        return wrapFrame(id, widgetType, name)
    end,
    close_special_windows = function()
        return _G.CloseSpecialWindows()
    end,
    install_api_stub = function(apiName)
        installApiStub(apiName)
    end,
    clear_api_stub = function(apiName)
        clearApiStub(apiName)
    end,
    install_api_catalog = function(enumsTbl, constsTbl, namespacesTbl)
        installApiCatalog(enumsTbl, constsTbl, namespacesTbl)
    end,
}
