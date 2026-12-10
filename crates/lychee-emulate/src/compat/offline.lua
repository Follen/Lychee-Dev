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
function ColorMixin:GenerateHexColor()
    local function byte(v) return math.floor(v * 255 + 0.5) end
    return string.format("%02x%02x%02x%02x", byte(self.a), byte(self.r), byte(self.g), byte(self.b))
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
