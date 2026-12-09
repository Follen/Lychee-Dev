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

function RegionMethods:SetScript(handlerName, fn)
    local id = getId(self)
    scriptsById[id] = scriptsById[id] or {}
    scriptsById[id][handlerName] = fn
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

function FrameMethods:StartMoving() end
function FrameMethods:StopMovingOrSizing() end
function FrameMethods:RegisterForDrag(...) end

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

function FrameMethods:RegisterForClicks(...) end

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

function ButtonMethods:SetNormalTexture(tex)
    self._normalTexture = tex
end

function ButtonMethods:SetHighlightTexture(tex)
    self._highlightTexture = tex
end

function ButtonMethods:SetPushedTexture(tex)
    self._pushedTexture = tex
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

function StatusBarMethods:SetStatusBarTexture(tex)
    self._statusBarTexture = tex
end

function StatusBarMethods:SetStatusBarColor(r, g, b, a)
    self._statusBarColor = { r, g, b, a or 1 }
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

-- Standard font objects
local function registerFontObject(name, height)
    local fo = { font = "Fonts\\FRIZQT__.TTF", height = height, flags = "" }
    fontObjects[name] = fo
    _G[name] = fo
end
registerFontObject("GameFontNormal", 14)
registerFontObject("GameFontNormalLarge", 16)
registerFontObject("GameFontHighlightSmall", 12)
registerFontObject("GameFontDisableSmall", 11)
registerFontObject("ChatFontNormal", 14)

_G.STANDARD_TEXT_FONT = "Fonts\\FRIZQT__.TTF"
_G.UISpecialFrames = {}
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

function _G.CreateColor(r, g, b, a)
    return {
        r = r or 1,
        g = g or 1,
        b = b or 1,
        a = a or 1,
        GetRGB = function(self) return self.r, self.g, self.b end,
        GetRGBA = function(self) return self.r, self.g, self.b, self.a end,
    }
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

-- C_AddOns
_G.C_AddOns = {
    GetAddOnMetadata = function(addonName, field)
        return host.get_addon_metadata(tostring(addonName or ""), tostring(field or ""))
    end,
    IsAddOnLoaded = function(addonName)
        return host.is_addon_loaded(tostring(addonName or "")), true
    end,
    LoadAddOn = function(_) return false, "MISSING" end,
    GetAddOnEnableState = function(_, _) return 2 end,
    EnableAddOn = function(_, _) end,
    SaveAddOns = function() end,
}

_G.C_UI = {
    Reload = function() return true end,
}

_G.C_Texture = {
    GetAtlasInfo = function(name)
        return host.get_atlas_info(tostring(name or ""))
    end,
}

_G.C_Spell = {
    GetSpellName = function(spellId)
        return host.get_spell_name(math.floor(tonumber(spellId) or 0))
    end,
    GetSpellInfo = function(spellId)
        local name = host.get_spell_name(math.floor(tonumber(spellId) or 0))
        if not name then return nil end
        return { name = name, spellID = math.floor(tonumber(spellId) or 0), iconID = 134400 }
    end,
}

_G.C_UnitAuras = {
    GetAuraDataByIndex = function(unit, index, _filter)
        return host.get_aura_by_index(tostring(unit or ""), math.floor(tonumber(index) or 0))
    end,
    GetAuraDataByAuraInstanceID = function(unit, auraId)
        return host.get_aura_by_id(tostring(unit or ""), math.floor(tonumber(auraId) or 0))
    end,
}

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
        -- Snapshot keys in ascending id order for 100% deterministic OnUpdate order
        local ids = host.visible_frame_ids()
        for i = 1, #ids do
            local id = ids[i]
            local s = scriptsById[id]
            if s and s.OnUpdate then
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
}
