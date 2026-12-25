-- Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/mod.rs, GPL-3.0-only).
local host = ...
local secureCall, isSecure = securecallfunction, issecure
local type, rawget, select, unpack, setmetatable, pairs = type, rawget, select, unpack, setmetatable, pairs
local privateObject
local privateObjects=setmetatable({}, {__mode="k"})
local publicObjects=setmetatable({}, {__mode="k"})
local function relatedObject(receiver, object)
    if object and publicObjects[receiver] then return privateObject(object) end
    return object
end
local function copy(source)
    local out = {}
    for k,v in pairs(source) do out[k]=v end
    return out
end
local copyPlainEntries = host.copyMethods
host.copyMethods = nil
local function copyMethods(source) return copyPlainEntries(source) or copy(source) end
local Region = {}
local function property(methods, name, key, getter, setter)
    methods[getter or ("Get"..name)] = function(self) return host.property(self,key or name) end
    if setter ~= false then
        methods[setter or ("Set"..name)] = function(self,v) host.property(self,key or name,v) end
    end
end
for _,name in ipairs({"Width","Height","Alpha","Scale","IgnoreParentScale","IgnoreParentAlpha"}) do property(Region,name) end
for _,name in ipairs({"Name","ObjectType","EffectiveScale","EffectiveAlpha","NumPoints"}) do property(Region,name,name,nil,false) end
function Region:GetSize() return self:GetWidth(),self:GetHeight() end
function Region:SetSize(w,h) self:SetWidth(w);self:SetHeight(h) end
function Region:IsMouseOver(t,b,l,r) return host.mouseOver(self,t,b,l,r) end
function Region:IsMouseMotionFocus() return host.property(self,"MouseOver") end
if host.hasForbiddenAspects then
    Region.AddSecretAspect = host.addSecretAspect
    Region.HasSecretAspect = host.hasSecretAspect
    Region.HasAnySecretAspect = function(self) return host.hasSecretAspect(self) end
    Region.AddForbiddenAspects = host.addForbiddenAspects
    Region.GetForbiddenAspects = host.getForbiddenAspects
    Region.GetInheritableForbiddenAspects = host.getInheritableForbiddenAspects
end
property(Region,"Forbidden","Forbidden","IsForbidden",false)
function Region:GetParent() return relatedObject(self,host.parent(self)) end
function Region:SetParent(p) host.guard(self);if type(p)=="string" then p=_G[p] end;host.parent(self,p) end
Region.GetRect=host.rect
function Region:GetScaledRect() return host.rect(self,true) end
function Region:GetLeft() local x=self:GetRect();return x end
function Region:GetBottom() local _,y=self:GetRect();return y end
function Region:GetTop() local _,y,_,h=self:GetRect();return y+h end
function Region:GetRight() local x,_,w=self:GetRect();return x+w end
function Region:GetCenter() local x,y,w,h=self:GetRect();return x+w/2,y+h/2 end
function Region:SetPoint(point,relative,other,x,y)
    host.guard(self)
    if type(relative)=="number" then x,y,relative,other=relative,other,nil,nil
    elseif type(other)=="number" then x,y,other=other,x,nil end
    host.anchor(self,point,relative,other or point,x or 0,y or 0)
end
Region.GetPoint=host.point
function Region:ClearAllPoints() host.guard(self);host.anchor(self,nil) end
function Region:SetAllPoints(p) self:ClearAllPoints();self:SetPoint("TOPLEFT",p,"TOPLEFT");self:SetPoint("BOTTOMRIGHT",p,"BOTTOMRIGHT") end
function Region:IsShown() local shown=host.visible(self);return shown end
function Region:IsVisible() local _,visible=host.visible(self);return visible end
function Region:Show() host.visible(self,true) end
function Region:Hide() host.visible(self,false) end
function Region:SetShown(show) host.visible(self,show,true) end

-- Key by native identity so a shallow copy of a frame sees its original scripts.
local data={}
local function fields(f)
    local k=rawget(f,0)
    if not data[k] then data[k]={scripts={},hooks={}} end
    return data[k]
end
local function callScript(f,name,fn,isolated,...)
    if fn and (name~="OnSizeChanged" or host.layoutScriptAllowed(f,fn)) then
        if isolated then secureCall(fn,f,...) else fn(f,...) end
    end
end
local function runScript(f,name,main,hooks,...)
    local entrySecure=isSecure()
    local d=fields(f)
    local before=d.precall and d.precall[name]
    local after=d.postcall and d.postcall[name]
    callScript(f,name,before,entrySecure,...)
    if main and name=="OnAttributeChanged" and d.protectedAttributeOwner==f and d.scripts[name]==main then
        secureCall(main,f,...)
    else
        callScript(f,name,main,entrySecure,...)
    end
    if hooks then
        for i=1,#hooks do callScript(f,name,hooks[i],entrySecure,...) end
    end
    callScript(f,name,after,entrySecure,...)
end
local function makeDispatchWrapper(name,main,hooks)
    return function(self,...) runScript(self,name,main,hooks,...) end
end
local function handler(f,name,main,hooks)
    local d=fields(f)
    if not hooks and not (d.precall and d.precall[name]) and not (d.postcall and d.postcall[name]) then
        if not main or name~="OnSizeChanged" then return main end
    end
    return secureCall(makeDispatchWrapper,name,main,hooks)
end
local function bind(f,name,main,hooks)
    host.bind(f,name,handler(f,name,main,hooks))
end
function Region:SetScript(name,fn)
    host.checkScriptBinding(self)
    assert(fn==nil or type(fn)=="function","expected script function")
    local d=fields(self)
    bind(self,name,fn,d.hooks[name])
    d.scripts[name]=fn
    if name=="OnAttributeChanged" then
        d.protectedAttributeOwner = isSecure() and self or nil
    end
end
function Region:GetScript(name)
    host.checkScriptBinding(self)
    return fields(self).scripts[name]
end
function Region:HookScript(name,fn)
    host.checkScriptBinding(self)
    assert(type(fn)=="function","expected hook")
    local d=fields(self)
    local hooks=copy(d.hooks[name] or {})
    hooks[#hooks+1]=fn
    bind(self,name,d.scripts[name],hooks)
    d.hooks[name]=hooks
end
function Region:ClearScripts()
    host.checkScriptBinding(self)
    local d=fields(self)
    local names={}
    for name in pairs(d.scripts) do names[name]=true end
    for name in pairs(d.hooks) do names[name]=true end
    d.scripts={}
    d.hooks={}
    d.callbacks=nil
    for name in pairs(names) do host.bind(self,name,nil) end
end
property(Region,"Protected","Protected","IsProtected",false)
local function dispatch(f,name,...)
    local d=fields(f)
    runScript(f,name,d.scripts[name],d.hooks[name],...)
end
function Region:CreateAnimationGroup(name,template) return host.create("AnimationGroup",name,self,template) end
function Region:GetAnimationGroups() return host.animation(self,"GetAnimationGroups") end
host.native("Region",Region)
local Frame=copyMethods(Region)
for _,name in ipairs({"FrameLevel","FrameStrata","Movable","Resizable","ClampedToScreen","UserPlaced","Toplevel"}) do property(Frame,name) end
for key,names in pairs({Keyboard={"IsKeyboardEnabled","EnableKeyboard"}}) do
    property(Frame,key,key,names[1],names[2])
end
property(Frame,"PropagateKeyboardInput")
function Frame:SetForbidden() host.property(self,"Forbidden",true) end
function Frame:RegisterEvent(name) return host.events(self,"register",name) end
function Frame:UnregisterEvent(name) host.events(self,"remove",name) end
function Frame:RegisterEventCallback(name,fn)
    if type(fn)~="function" then return false end
    local permitted=host.events(self,"callback",name)
    local d=fields(self);d.callbacks=d.callbacks or {}
    if not d.callbacks[name] then
        self:HookScript("OnEvent",function(owner,event,...) if event==name then d.callbacks[name](owner,...) end end)
    end
    d.callbacks[name]=fn
    return permitted
end
function Frame:RegisterUnitEventCallback(name,fn,...)
    if type(fn)~="function" then return false end
    local permitted=host.events(self,"unit",name,...)
    local d=fields(self);d.callbacks=d.callbacks or {}
    if not d.callbacks[name] then
        self:HookScript("OnEvent",function(owner,event,...) if event==name then d.callbacks[name](owner,...) end end)
    end
    d.callbacks[name]=fn
    return permitted
end
function Frame:RegisterAllEvents() host.events(self,"all") end
function Frame:UnregisterAllEvents() host.events(self,"none") end
function Frame:RegisterUnitEvent(name,...) return host.events(self,"unit",name,...) end
function Frame:IsEventRegistered(name) return host.events(self,"query",name) end
function Frame:GetChildren() return host.children(self,false) end
function Frame:GetNumChildren() return select("#",self:GetChildren()) end
function Frame:GetRegions() return host.children(self,true) end
function Frame:GetNumRegions() return select("#",self:GetRegions()) end
local compileSnippet, setEnvironment, protectedCall = loadstring, setfenv, pcall
local snippetGlobals = {
    assert=assert, error=error, type=type, tostring=tostring, tonumber=tonumber,
    pairs=pairs, ipairs=ipairs, next=next, select=select, unpack=unpack,
    strsub=string.sub, math=copy(math), string=copy(string), table=copy(table),
}
local function runSnippet(f,body,parameters,...)
    local factory=compileSnippet("return function("..parameters..") "..body.."\nend","=frame attribute")
    if not factory then return false,"snippet-compile-failed" end
    local d=fields(f)
    if not d.snippetEnv then
        local env=copy(snippetGlobals)
        env.math,env.string,env.table=copy(env.math),copy(env.string),copy(env.table)
        d.snippetEnv=env
    end
    setEnvironment(factory,d.snippetEnv)
    return protectedCall(factory(),f,...)
end
function Frame:SetAttributeNoHandler(key,value)
    if type(key)=="string" then host.attribute(self,"set",key,value) end
end
function Frame:SetAttribute(key,value)
    if type(key)~="string" then return end
    host.attribute(self,"set",key,value)
    dispatch(self,"OnAttributeChanged",key,value)
end
function Frame:GetAttribute(prefix,name,suffix)
    if name==nil then return host.attribute(self,"get",prefix) end
    prefix,suffix=prefix or "",suffix or ""
    local keys={prefix..name..suffix,"*"..name..suffix,prefix..name.."*","*"..name.."*",name}
    for _,key in ipairs(keys) do
        local attr=host.attribute(self,"get",key)
        if attr~=nil then return attr end
    end
end
function Frame:ClearAttribute(key)
    self:SetAttribute(key,nil)
end
function Frame:ClearAttributes()
    host.guard(self)
    host.attribute(self,"clear")
end
function Frame:ExecuteAttribute(key,...)
    host.guard(self)
    local attr=self:GetAttribute(key)
    if type(attr)=="function" then return protectedCall(attr,...) end
    if type(attr)~="string" then return false,"attribute-missing" end
    if not self:IsProtected() then return false,"unsupported-unprotected-snippet" end
    return runSnippet(self,attr,"self,...",...)
end
function Frame:ChildUpdate(scriptId,message)
    host.guard(self)
    for _,child in ipairs({self:GetChildren()}) do
        if child:IsProtected() then
            local snippet=scriptId and child:GetAttribute("_childupdate-"..scriptId)
            snippet=snippet or child:GetAttribute("_childupdate")
            if type(snippet)=="string" then
                local ok,err=runSnippet(child,snippet,"self,scriptid,message",scriptId,message)
                if not ok then error(err) end
            end
        end
    end
end
function Frame:SetBackdrop(v) host.guard(self);fields(self).backdrop=v;host.backdrop(self,"set",v) end
function Frame:GetBackdrop() return fields(self).backdrop end
function Frame:SetBackdropColor(r,g,b,a) host.guard(self);fields(self).BackdropColor={r,g,b,a};host.backdrop(self,"color",r,g,b,a) end
function Frame:GetBackdropColor() local v=fields(self).BackdropColor;if v then return unpack(v) end end
function Frame:SetBackdropBorderColor(r,g,b,a) host.guard(self);fields(self).BackdropBorderColor={r,g,b,a};host.backdrop(self,"border",r,g,b,a) end
function Frame:GetBackdropBorderColor() local v=fields(self).BackdropBorderColor;if v then return unpack(v) end end
local function stored(methods,name,default)
    methods["Set"..name]=function(self,...) host.guard(self);fields(self)[name]={...} end
    methods["Get"..name]=function(self)
        local v=fields(self)[name] or default
        if v then return unpack(v) end
    end
end
for _,n in ipairs({"ClampRectInsets","ID","ResizeBounds"}) do stored(Frame,n) end
stored(Frame,"HyperlinksEnabled",{false})
host.native("Frame",Frame)
local Texture=copyMethods(Region)
for _,name in ipairs({"Texture","Atlas","Rotation","DrawLayer"}) do property(Texture,name) end
function Texture:SetTexture(path,hWrap,vWrap,filterMode) host.property(self,"Texture",path,hWrap,vWrap,filterMode) end
for _,name in ipairs({"TexCoord","VertexColor","BlendMode","HorizTile","VertTile","Desaturated","ColorTexture"}) do stored(Texture,name) end
function Texture:AddMaskTexture(m) local d=fields(self);d.masks=d.masks or {};table.insert(d.masks,m) end
function Texture:RemoveMaskTexture(m) local t=fields(self).masks or {};for i,v in ipairs(t) do if v==m then table.remove(t,i);return end end end
function Texture:GetNumMaskTextures() return #(fields(self).masks or {}) end
function Texture:GetMaskTexture(i) return (fields(self).masks or {})[i] end
host.native("Texture",Texture)
function Texture:SetAtlas(name,useSize) host.property(self,"Atlas",name,useSize) end
local Line=copyMethods(Texture)
local function font_methods(methods)
    property(methods,"Text",nil,nil,false)
    function methods:SetText(value)
        if type(value)=="number" then value=tostring(value) end
        host.property(self,"Text",value)
    end
    property(methods,"WordWrap");property(methods,"StringWidth",nil,nil,false);property(methods,"StringHeight",nil,nil,false)
    methods.GetTextWidth,methods.GetTextHeight=methods.GetStringWidth,methods.GetStringHeight
    function methods:SetFont(file,size,flags) host.property(self,"Font",file);host.property(self,"FontSize",size);host.property(self,"FontFlags",flags or "");fields(self).fontFlags=flags;return true end
    function methods:GetFont() return host.property(self,"Font"),host.property(self,"FontSize"),fields(self).fontFlags end
    function methods:SetFormattedText(fmt,...) self:SetText(string.format(fmt,...)) end
    for _,name in ipairs({"FontObject","Spacing","TextScale"}) do stored(methods,name) end
    for _,name in ipairs({"JustifyH","JustifyV","TextColor","ShadowColor","ShadowOffset"}) do
        methods["Set"..name]=function(self,...) host.property(self,name,...) end
        methods["Get"..name]=function(self) return host.property(self,name) end
    end
end
local FontString=copyMethods(Region);font_methods(FontString)
property(FontString,"Spacing")
function FontString:ClearText() self:SetText("") end
for _,name in ipairs({"LineHeight","UnboundedStringWidth","NumLines"}) do property(FontString,name,nil,nil,false) end
property(FontString,"Truncated",nil,"IsTruncated",false)
function FontString:SetTextToFit(value) self:SetText(value);host.property(self,"FitText",true) end
FontString.SetDrawLayer,FontString.GetDrawLayer=Texture.SetDrawLayer,Texture.GetDrawLayer
local Button=copyMethods(Frame);font_methods(Button)
for _,name in ipairs({"NormalTexture","PushedTexture","HighlightTexture","DisabledTexture","CheckedTexture","DisabledCheckedTexture","ButtonState","FontString"}) do stored(Button,name) end
function Button:SetEnabled(on) host.property(self,"Enabled",not not on) end
function Button:IsEnabled() return host.property(self,"Enabled") end
function Button:SetButtonState(state) host.property(self,"ButtonState",state) end
function Button:GetButtonState() return host.property(self,"ButtonState") end
function Button:Enable() self:SetEnabled(true) end
function Button:Disable() self:SetEnabled(false) end
function Button:Click(button,down) if self:IsEnabled() then dispatch(self,"PreClick",button or "LeftButton",down);dispatch(self,"OnClick",button or "LeftButton",down);dispatch(self,"PostClick",button or "LeftButton",down) end end
host.native("Button",Button)
function Button:GetFontString() return host.attach(self,"Text") or fields(self).FontString end
function Button:SetFontString(region) host.attach(self,"Text",region);fields(self).FontString=region end
local setButtonText=Button.SetText
function Button:SetText(value)
    setButtonText(self,value)
    local label=self:GetFontString()
    if label then label:SetText(value) end
end
local CheckButton=copyMethods(Button)
function CheckButton:SetChecked(v) fields(self).checked=not not v end
function CheckButton:GetChecked() return not not fields(self).checked end
local EditBox=copyMethods(Frame);font_methods(EditBox)
property(EditBox,"Spacing")
EditBox.SetEnabled, EditBox.IsEnabled = Button.SetEnabled, Button.IsEnabled
EditBox.Enable, EditBox.Disable = Button.Enable, Button.Disable
function EditBox:SetNumber(value) self:SetText(tostring(value)) end
function EditBox:GetNumber() return tonumber(self:GetText()) or 0 end
for _,n in ipairs({"CursorPosition","MaxLetters","MaxBytes","MultiLine","AutoFocus","Numeric","Password"}) do property(EditBox,n) end
function EditBox:SetFocus() host.focus(self,true) end
function EditBox:ClearFocus() host.focus(self,false) end
property(EditBox,"Focus","Focus","HasFocus",false)
function EditBox:Insert(text) local pos=self:GetCursorPosition();local old=self:GetText() or "";self:SetText(old:sub(1,pos)..text..old:sub(pos+1));self:SetCursorPosition(pos+#text);dispatch(self,"OnTextChanged",false) end
local Slider=copyMethods(Frame)
Slider.SetEnabled, Slider.IsEnabled = Button.SetEnabled, Button.IsEnabled
Slider.Enable, Slider.Disable = Button.Enable, Button.Disable
local function slider_methods(methods,prefix)
    function methods:SetMinMaxValues(a,b) host.property(self,prefix.."Min",a);host.property(self,prefix.."Max",b) end
    function methods:GetMinMaxValues() return host.property(self,prefix.."Min"),host.property(self,prefix.."Max") end
    function methods:SetValue(value) local a,b=self:GetMinMaxValues();value=math.max(a,math.min(b,value));local old=self:GetValue();host.property(self,prefix.."Value",value);if old~=value then dispatch(self,"OnValueChanged",value) end end
    property(methods,"Value",prefix.."Value","GetValue",false)
end
slider_methods(Slider,"");property(Slider,"ValueStep");property(Slider,"Orientation");stored(Slider,"ThumbTexture")
local StatusBar=copyMethods(Frame);slider_methods(StatusBar,"Bar");stored(StatusBar,"StatusBarTexture");stored(StatusBar,"StatusBarColor");property(StatusBar,"ReverseFill")
local ScrollFrame=copyMethods(Frame)
for _,n in ipairs({"VerticalScroll","HorizontalScroll"}) do property(ScrollFrame,n) end
function ScrollFrame:SetScrollChild(f) host.guard(self);host.attach(self,"ScrollChild",f);fields(self).scrollChild=f end
function ScrollFrame:GetScrollChild() return fields(self).scrollChild end
function ScrollFrame:GetVerticalScrollRange()
    local child=self:GetScrollChild()
    return child and math.max(0,child:GetHeight()-self:GetHeight()) or 0
end
function ScrollFrame:GetHorizontalScrollRange()
    local child=self:GetScrollChild()
    return child and math.max(0,child:GetWidth()-self:GetWidth()) or 0
end
function ScrollFrame:UpdateScrollChildRect()
    dispatch(self,"OnScrollRangeChanged",self:GetHorizontalScrollRange(),self:GetVerticalScrollRange())
end
local Cooldown=copyMethods(Frame)
for _,n in ipairs({"DrawSwipe","DrawEdge","DrawBling","Reverse","HideCountdownNumbers"}) do property(Cooldown,n) end
function Cooldown:SetCooldown(start,duration) host.property(self,"CooldownStart",start);host.property(self,"CooldownDuration",duration) end
function Cooldown:GetCooldownTimes() return host.property(self,"CooldownStart")*1000,host.property(self,"CooldownDuration")*1000 end
function Cooldown:GetCooldownTimeRemaining() return host.property(self,"CooldownRemaining") end
function Cooldown:Clear() self:SetCooldown(0,0) end
local Minimap=copyMethods(Frame)
for _,n in ipairs({"MaskTexture","PlayerTexture","BlipTexture","IconTexture"}) do property(Minimap,n) end
stored(Minimap,"Zoom",{0})
local Tooltip=copyMethods(Frame)
function Tooltip:SetOwner(f,anchor)
    host.guard(self);assert(f and f~=self,"invalid tooltip owner")
    if self:GetOwner()~=f then self:Hide() end
    self:ClearLines();host.attach(self,"TooltipOwner",f);self:SetAnchorType(anchor or "ANCHOR_NONE")
end
for name in ("ClearLines AddLine AddDoubleLine NumLines GetLeftLine GetRightLine AddFontStrings AppendText SetMinimumWidth GetMinimumWidth SetPadding GetPadding ClearPadding SetCustomLineSpacing GetCustomLineSpacing SetAllowShowWithNoLines SetCustomWordWrapMinWidth SetShrinkToFitWrapped SetAnchorType GetAnchorType SetSpellByID GetSpell SetUnit GetUnit SetItemByID SetBagItem SetInventoryItem SetCompareItem SetToyByItemID SetHeirloomByItemID SetTradeSkillItem GetItem"):gmatch("%S+") do
    Tooltip[name]=function(self,...) return host.tooltip(self,name,...) end
end
Tooltip.GetNumLines=Tooltip.NumLines
function Tooltip:SetText(text,...) self:ClearLines();self:AddLine(text,...) end
local MessageFrame=copyMethods(Frame);font_methods(MessageFrame)
function MessageFrame:AddMessage(text,...) local d=fields(self);d.messages=d.messages or {};table.insert(d.messages,{text,...}) end
function MessageFrame:GetNumMessages() return #(fields(self).messages or {}) end
function MessageFrame:GetMessageInfo(i) local m=(fields(self).messages or {})[i];if m then return unpack(m) end end
function MessageFrame:Clear() fields(self).messages={} end
local HTML=copyMethods(Frame);font_methods(HTML)
for k in ("GetTextData GetContentHeight GetHyperlinksEnabled SetHyperlinksEnabled GetHyperlinkFormat SetHyperlinkFormat GetFont SetFont GetTextColor SetTextColor"):gmatch("%S+") do
    HTML[k]=function(self,...) return host.html(self,k,...) end
end
local Font=copyMethods(FontString)
local types={Model=copyMethods(Frame),ColorSelect=copyMethods(Frame),MovieFrame=copyMethods(Frame),Checkout=copyMethods(Frame),QuestPOIFrame=copyMethods(Frame),UnitPositionFrame=copyMethods(Frame),Frame=Frame,Button=Button,CheckButton=CheckButton,FontString=FontString,Texture=Texture,Line=Line,MaskTexture=Texture,EditBox=EditBox,Slider=Slider,StatusBar=StatusBar,ScrollFrame=ScrollFrame,Cooldown=Cooldown,Minimap=Minimap,GameTooltip=Tooltip,MessageFrame=MessageFrame,ScrollingMessageFrame=MessageFrame,SimpleHTML=HTML,Font=Font,FontFamily=Font}
for kind,methods in pairs(types) do host.native(kind,methods) end
types.ModelScene=copyMethods(types.Model);types.ModelSceneActor=copyMethods(types.Model);types.PlayerModel=copyMethods(types.Model);host.native("PlayerModel",types.PlayerModel);types.DressUpModel=types.PlayerModel;types.TabardModel=types.PlayerModel;types.CinematicModel=types.PlayerModel;host.native("MapFrame",types.QuestPOIFrame);types.ScenarioPOIFrame=copyMethods(types.QuestPOIFrame)
local group=copyMethods(Region)
function group:CreateAnimation(kind,name,template) return host.create(kind or "Animation",name,self,template) end
local anim=copyMethods(Region)
host.native("Animation",anim)
local function anim_methods(tbl,names)
    for name in names:gmatch("%S+") do tbl[name]=function(self,...) return host.animation(self,name,...) end end
end
anim_methods(group,"SetLooping GetLooping SetToFinalAlpha GetToFinalAlpha Play Stop Pause Finish IsPlaying IsPaused IsDone GetDuration GetProgress GetElapsed GetAnimations SetSpeedMultiplier GetSpeedMultiplier")
anim_methods(anim,"SetDuration GetDuration SetStartDelay GetStartDelay SetEndDelay GetEndDelay SetFromAlpha GetFromAlpha SetToAlpha GetToAlpha SetFromPercent GetFromPercent SetToPercent GetToPercent SetOrder GetOrder GetElapsed GetProgress SetTarget GetTarget SetTargetKey GetTargetKey SetChildKey GetChildKey GetParent GetRegionParent SetSmoothing GetSmoothing")
function group:Restart() self:Stop(); self:Play() end
types.AnimationGroup=group
for name in ("Animation Alpha Translation Scale Rotation LineTranslation LineScale Path FlipBook VertexColor TextureCoordTranslation RadialProgress"):gmatch("%S+") do types[name]=anim end
local function texture_slot(methods,key,fill)
    methods["Set"..key]=function(self,texture)
        host.guard(self)
        if texture==nil then host.attach(self,key,nil);return end
        if type(texture)~="table" then
            local child=self["Get"..key](self) or self:CreateTexture()
            if key=="StatusBarTexture" then
                host.property(child,"StatusBarTextureAsset",texture)
            else
                child:SetTexture(texture)
            end
            if fill~=false and key~="ThumbTexture" and child:GetNumPoints()==0 then child:SetAllPoints(self) end
            texture=child
        end
        assert(texture:IsObjectType("Texture"),"expected texture")
        host.attach(self,key,texture)
    end
end
for _,key in ipairs({"NormalTexture","DisabledTexture","HighlightTexture","PushedTexture","CheckedTexture","DisabledCheckedTexture"}) do
    for _,btn in ipairs({Button,CheckButton}) do texture_slot(btn,key) end
end
for _,slot in ipairs({"Normal","Pushed","Highlight","Disabled","Checked","DisabledChecked"}) do
    local key=slot.."Texture"
    local function set_atlas(self,name,useAtlasSize)
        host.guard(self)
        if name==nil then self["Set"..key](self,nil);return end
        local texture=self["Get"..key](self) or self:CreateTexture()
        self["Set"..key](self,texture)
        texture:SetAtlas(name,useAtlasSize)
        if texture:GetNumPoints()==0 then texture:SetAllPoints(self) end
    end
    Button["Set"..slot.."Atlas"]=set_atlas
    CheckButton["Set"..slot.."Atlas"]=set_atlas
end
for key in ("ColorAlphaTexture ColorAlphaThumbTexture ColorValueTexture ColorValueThumbTexture ColorWheelTexture ColorWheelThumbTexture"):gmatch("%S+") do
    types.ColorSelect["Get"..key]=function(self) return host.attach(self,key) end
    texture_slot(types.ColorSelect,key,false)
end
function types.ColorSelect:ClearColorWheelTexture() self:SetColorWheelTexture(nil) end
texture_slot(StatusBar,"StatusBarTexture");texture_slot(Slider,"ThumbTexture")
types.ControlPoint=copyMethods(Region);host.native("ControlPoint",types.ControlPoint)
types.Path=copyMethods(anim)
function types.Path:CreateControlPoint(name) return host.create("ControlPoint",name,self) end
local metas={}
for name,methods in pairs(types) do metas[name]={__index=methods} end
function GetFrameMetatable(kind) return metas[kind or "Frame"] end
for _,kind in ipairs({"Button","Texture","FontString"}) do
    local meta = metas[kind]
    _G["Get"..kind.."Metatable"] = function() return meta end
end
function CreateFrame(kind,name,parent,template,id)
    assert(kind~="WorldFrame","cannot create WorldFrame")
    local f=host.create(kind,name,parent,template)
    if id then f:SetID(id) end
    return relatedObject(parent,f)
end
function CreateForbiddenFrame(kind,name,parent,template,id)
    assert(kind~="WorldFrame" and name~="WorldFrame" and name~="UIParent","reserved root frame")
    local frame=host.create(kind,name,parent,template,true)
    if frame and id then frame:SetID(id) end
    return frame
end
local function installTypeMethods(methods)
    function methods:IsObjectType(t)
        local own=self:GetObjectType()
        return t==own or t=="Region" or (t=="Frame" and self.RegisterEvent~=nil) or (t=="Button" and own=="CheckButton")
    end
    if methods.RegisterEvent then
        for _,kind in ipairs({"Texture","FontString","MaskTexture","Line"}) do
            methods["Create"..kind]=function(self,n,layer,template,sublevel)
                local f=host.create(kind,n,self,template)
                if f.SetDrawLayer and layer then f:SetDrawLayer(layer,sublevel) end
                return f
            end
        end
    end
end
-- XML with useForbiddenObjectTable keeps independent fields behind the same native identity.
-- Only declarations from Blizzard XML can bind a method across these two tables.
local privateTypes={}
local installed={}
for name, methods in pairs(types) do
    if not installed[methods] then
        installTypeMethods(methods)
        installed[methods]=true
    end
    privateTypes[name]=copyMethods(methods)
end
privateObject=function(object)
    if publicObjects[object] then return object end
    if privateObjects[object] then return privateObjects[object] end
    local methods=privateTypes[host.property(object,"ObjectType")] or privateTypes.Frame
    local private=setmetatable({[0]=rawget(object,0)}, {__index=methods, __metatable=false})
    privateObjects[object]=private
    publicObjects[private]=object
    return private
end
function GetForbiddenObjectTable(object)
    if not isSecure() then error("forbidden object table requires secure execution",2) end
    return privateObject(object)
end
-- Marshal native frames only across the delegate declared by Blizzard XML.
-- A Lua table with copied native fields stays an ordinary argument.
local function inboundArguments(...)
    local count=select("#",...)
    local args={...}
    for i=1,count do
        if host.isPublicObject(args[i]) then args[i]=privateObject(args[i]) end
    end
    return unpack(args,1,count)
end
local function publicResults(...)
    local count=select("#",...)
    local result={...}
    for i=1,count do
        local value=result[i]
        if type(value)=="table" and publicObjects[value] then result[i]=publicObjects[value] end
    end
    return unpack(result,1,count)
end
local function xml(op,self,a,b,c)
    if op=="escape" then
        local closed=false
        for _,name in ipairs(UISpecialFrames or {}) do
            local f=_G[name]
            if f and f:IsShown() then f:Hide();closed=true end
        end
        if not closed and type(CloseWindows)=="function" then
            if secureCall(CloseWindows) then closed=true end
        end
        if not closed and type(ToggleGameMenu)=="function" then
            secureCall(ToggleGameMenu)
            closed=true
        end
        return closed
    elseif op=="binding" then
        if self=="ENTER" or self=="/" or self=="OPENCHATSLASH" then
            local prefix=self=="OPENCHATSLASH" and "/" or ""
            if type(ChatFrame_OpenChat)=="function" then
                secureCall(ChatFrame_OpenChat,prefix)
                return true
            elseif type(ChatFrameUtil)=="table" and type(ChatFrameUtil.OpenChat)=="function" then
                secureCall(ChatFrameUtil.OpenChat,prefix)
                return true
            end
            return false
        end
        local toggle=_G[self]
        if type(toggle)=="function" then
            if self=="ToggleCharacter" then
                secureCall(toggle,"PaperDollFrame")
            else
                secureCall(toggle)
            end
            return true
        end
        return false
    elseif op=="intrinsicScript" then
        local d=fields(self)
        d[c]=d[c] or {}
        d[c][a]=b
        bind(self,a,d.scripts[a],d.hooks[a])
    elseif op=="declaredRegion" then
        fields(self)[a]={b}
    elseif op=="declaredLockedScript" then
        local d=fields(self)
        local old=d.scripts[a]
        if old and c=="prepend" then d.scripts[a]=function(...) old(...); b(...) end
        elseif old and c=="append" then d.scripts[a]=function(...) b(...); old(...) end
        else d.scripts[a]=b end
        return handler(self,a,d.scripts[a],d.hooks[a])
    elseif op=="declaredAttributeScript" then
        Region.SetScript(self,a,b)
        fields(self).protectedAttributeOwner=self
    elseif op=="script" then
        local old=self:GetScript(a)
        -- inherit specifies the position of the inherited handler.
        if old and c=="prepend" then self:SetScript(a,function(...) old(...);b(...) end)
        elseif old and c=="append" then self:SetScript(a,function(...) b(...);old(...) end)
        else self:SetScript(a,b) end
    elseif op=="array" then self[a]=self[a] or {};table.insert(self[a],b)
    elseif op=="partitionMixin" then
        local private=b%2==1
        local inbound=math.floor(b/2)%2==1
        local target=private and privateObject(self) or self
        for key,value in pairs(a) do
            if type(value)=="function" and (inbound or b>=4) then
                local fn=value
                local receiver=inbound and privateObject(self) or target
                if inbound and b>=4 then
                    target[key]=function(_,...) return publicResults(secureCall(fn,receiver,inboundArguments(...))) end
                else
                    target[key]=function(_,...) return publicResults(fn(receiver,...)) end
                end
            else
                target[key]=value
            end
        end
    elseif op=="privateKey" then privateObject(self)[a]=b
    elseif op=="privateMethod" then
        local receiver=privateObject(self)
        local fn=receiver[a]
        if type(fn)=="function" then return function(_,...) return fn(receiver,...) end end
        return self[a]
    elseif op=="method" then return self[a]
    elseif op=="mixin" then for k,v in pairs(a) do self[k]=v end
    elseif op=="call" then return self[a](self,b,c) end
end
return metas,xml
