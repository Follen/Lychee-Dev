-- FrameXML conveniences used when the channel has no mounted Blizzard UI.
GameTooltip = CreateFrame("GameTooltip", "GameTooltip", UIParent)
GameTooltip:Hide()

local Vector2D = {}
Vector2D.__index = Vector2D
function Vector2D:GetXY() return self.x, self.y end
function Vector2D:SetXY(x, y) self.x, self.y = x, y end
function CreateVector2D(x, y)
    return setmetatable({ x = x, y = y }, Vector2D)
end

Enum.PowerType = Enum.PowerType or {Mana=0, Rage=1, Focus=2, Energy=3, ComboPoints=4, Runes=5, RunicPower=6}
TableUtil = { Contains = table.contains }
GetSpellInfo = C_Spell and C_Spell.GetSpellName
ColorMixin = {}
function ColorMixin:OnLoad(r, g, b, a)
    self:SetRGBA(r, g, b, a)
end
function ColorMixin:IsRGBEqualTo(other)
    return self.r == other.r and self.g == other.g and self.b == other.b
end
function ColorMixin:IsEqualTo(other)
    return self:IsRGBEqualTo(other) and self.a == other.a
end
function ColorMixin:GetRGB()
    return self.r, self.g, self.b
end
function ColorMixin:GetRGBAsBytes()
    return math.floor((self.r or 0) * 255 + 0.5), math.floor((self.g or 0) * 255 + 0.5), math.floor((self.b or 0) * 255 + 0.5)
end
function ColorMixin:GetRGBA()
    return self.r, self.g, self.b, self.a
end
function ColorMixin:GetRGBAAsBytes()
    local r, g, b = self:GetRGBAsBytes()
    return r, g, b, math.floor((self.a or 1) * 255 + 0.5)
end
function ColorMixin:SetRGBA(r, g, b, a)
    self.r, self.g, self.b, self.a = r or 0, g or 0, b or 0, a or 1
end
function ColorMixin:SetRGB(r, g, b)
    self:SetRGBA(r, g, b, 1)
end
function ColorMixin:GenerateHexColor()
    local r, g, b, a = self:GetRGBAAsBytes()
    return string.format("%02x%02x%02x%02x", a, r, g, b)
end
function ColorMixin:GenerateHexColorNoAlpha()
    local r, g, b = self:GetRGBAsBytes()
    return string.format("%02x%02x%02x", r, g, b)
end
function ColorMixin:GenerateHexColorMarkup()
    return "|c" .. self:GenerateHexColor()
end
function ColorMixin:WrapTextInColorCode(text)
    return self:GenerateHexColorMarkup() .. tostring(text or "") .. "|r"
end
function CreateColor(r, g, b, a)
    local color = CreateFromMixins(ColorMixin)
    color:OnLoad(r, g, b, a)
    return color
end
function CreateColorFromBytes(r, g, b, a)
    return CreateColor((r or 0) / 255, (g or 0) / 255, (b or 0) / 255, (a or 255) / 255)
end
function CreateColorFromHexString(hexColor)
    if type(hexColor) == "string" and #hexColor == 8 then
        local a = tonumber(hexColor:sub(1, 2), 16) or 255
        local r = tonumber(hexColor:sub(3, 4), 16) or 255
        local g = tonumber(hexColor:sub(5, 6), 16) or 255
        local b = tonumber(hexColor:sub(7, 8), 16) or 255
        return CreateColorFromBytes(r, g, b, a)
    end
    return CreateColor(1, 1, 1, 1)
end

MenuUtil = {}
function MenuUtil.CreateContextMenu(owner, populate)
    local menu = CreateFrame("Frame", nil, owner)
    menu._items = {}
    local function entry(label, callback)
        local row = CreateFrame("Button", nil, menu)
        row:SetText(label)
        row:SetScript("OnClick", callback)
        table.insert(menu._items, row)
        return row
    end
    function menu:CreateTitle(label) return entry(label) end
    function menu:CreateButton(label, callback) return entry(label, callback) end
    populate(owner, menu)
    return menu
end
