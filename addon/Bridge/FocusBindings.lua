local _, ns = ...

-- Enabled-only forwarding for the current ordinary EditBox. Keep its own
-- handler and typing behavior; only our two registered actions propagate.
local enabled, attached, original, wrapper, propagation
local callbackOwner = {}
local function restricted(value) return issecretvalue and issecretvalue(value) end
local function focus()
    if type(GetCurrentKeyBoardFocus) ~= "function" then return nil end
    local ok, value = pcall(GetCurrentKeyBoardFocus)
    if not ok or restricted(value) then return nil end
    return value
end
local function eligible(editBox)
    if not editBox or InCombatLockdown() then return false end
    for _, method in ipairs({ "IsForbidden", "IsProtected", "IsPassword", "IsSecureText" }) do
        if type(editBox[method]) ~= "function" then return false end
        local value = editBox[method](editBox)
        if restricted(value) or value ~= false then return false end
    end
    return true
end
local function detach()
    if attached then
        -- Keep ownership until both script and propagation restoration are legal.
        if not eligible(attached) then return false end
        if attached:GetScript("OnKeyDown") == wrapper then
            attached:SetScript("OnKeyDown", original)
            if propagation ~= nil then attached:SetPropagateKeyboardInput(propagation) end
        end
    end
    attached, original, wrapper, propagation = nil, nil, nil, nil
    return true
end
local function ownsHandler(editBox)
    return editBox == attached and eligible(editBox) and editBox:GetScript("OnKeyDown") == wrapper
end
local function refresh()
    if not enabled or InCombatLockdown() then return false end
    local editBox = focus()
    if ownsHandler(editBox) then return true end
    if not detach() or not eligible(editBox) then return false end
    local prior = editBox:GetScript("OnKeyDown")
    if restricted(prior) or restricted(editBox:GetPropagateKeyboardInput()) then return false end
    local function onKeyDown(self, key, ...)
        if enabled and ownsHandler(self) and propagation ~= nil then
            self:SetPropagateKeyboardInput(propagation)
            propagation = nil
        end
        if prior then prior(self, key, ...) end
        -- The original handler may change state, so check again before
        -- forwarding our shortcut.
        if not enabled or self ~= focus() or not ownsHandler(self) or restricted(key) then return end
        local chord = ns.Compat.ReceiverChord(key)
        if not chord then return end
        local profile = ns.ReceiverBindings.Current()
        if profile and (chord == profile.wake or chord == profile.reload) then
            local value = self:GetPropagateKeyboardInput()
            if not restricted(value) and value == false then
                propagation = value
                self:SetPropagateKeyboardInput(true)
            end
        end
    end
    attached, original, wrapper = editBox, prior, onKeyDown
    editBox:SetScript("OnKeyDown", onKeyDown)
    return true
end
ns.FocusBindings = {
    Refresh = refresh,
    Ready = function() return enabled and not InCombatLockdown() and ownsHandler(focus()) end,
    Start = function()
        if enabled then return end
        enabled = true
        ns.Compat.ObserveChatFocus(callbackOwner, function()
            refresh()
            if ns.InputState then ns.InputState.Refresh() end
        end)
        refresh()
    end,
    Stop = function()
        if enabled then
            enabled = false
            ns.Compat.StopObservingChatFocus(callbackOwner)
        end
        return detach()
    end,
}
