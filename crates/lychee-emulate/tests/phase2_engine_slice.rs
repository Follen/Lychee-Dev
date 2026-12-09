use lychee_emulate::{lua_api::SimState, *};
use lychee_lua_vm::LuaResult;
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

#[derive(Default)]
struct Files(BTreeMap<String, Arc<[u8]>>);
impl Files {
    fn add(&mut self, addon: &str, path: &str, bytes: impl AsRef<[u8]>) {
        self.0.insert(
            format!("Interface/AddOns/{addon}/{path}"),
            Arc::from(bytes.as_ref()),
        );
    }
}
impl SourceLayer for Files {
    fn list_addon_dirs(&self, origin: SourceOrigin) -> Vec<String> {
        self.0
            .keys()
            .filter(|p| {
                p.split('/').nth(2).is_some_and(|n| {
                    n.starts_with("Blizzard_") == (origin == SourceOrigin::Blizzard)
                })
            })
            .map(|p| p.split('/').nth(2).unwrap().to_owned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    fn list_addon_tocs(&self, _: SourceOrigin, name: &str) -> Vec<String> {
        self.0
            .keys()
            .filter(|p| p.ends_with(".toc") && p.split('/').nth(2) == Some(name))
            .cloned()
            .collect()
    }
    fn read_file(&self, _: SourceOrigin, path: &str) -> Option<Arc<[u8]>> {
        self.0.get(path).cloned()
    }
    fn resolve_case_insensitive(&self, _: SourceOrigin, path: &str) -> Option<String> {
        self.0
            .keys()
            .find(|p| p.eq_ignore_ascii_case(path))
            .cloned()
    }
    fn layer_digest(&self) -> String {
        "memory".into()
    }
}
fn env(files: Files) -> LuaResult<WowLuaEnv> {
    let profile = RuntimeProfile::from_channel_alias(
        "retail",
        "12.0.5",
        123,
        120005,
        "enUS",
        AlignmentLevel::InterfaceOnly,
    )
    .unwrap();
    WowLuaEnv::new(SimState::new(
        profile,
        Arc::new(files),
        Arc::new(NullDataProvider),
        Rc::new(FallbackTextMeasurer),
        Arc::new(FallbackIntlProvider),
    )?)
}
#[test]
fn native_frame_identity_and_copyable_metatable() -> LuaResult<()> {
    env(Files::default())?.exec(
        r#"
        local f=CreateFrame("Frame","Test",UIParent);assert(type(f)=="table")
        assert(type(rawget(f,0))=="userdata")
        for k in pairs(f) do assert(k~="__lychee_id") end
        local methods=CopyTable(GetFrameMetatable().__index,true)
        assert(methods.GetName(f)=="Test" and methods.GetParent(f)==UIParent)
        local copy=setmetatable(CopyTable(f,true),{__index=methods});copy:SetSize(17,24)
        assert(f:GetWidth()==17 and f:GetHeight()==24)
        assert(A_Admin==nil and secretwrap==nil and secretunwrap==nil)
    "#,
    )
}
#[test]
fn inherited_xml_lifecycle_is_per_generation() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Demo", "Demo.toc", "Templates.xml");
    files.add("Demo","Templates.xml",r#"<Ui><Frame name="ParentTemplate" virtual="true"><Size x="33"/><KeyValues><KeyValue key="tag" type="number" value="4"/></KeyValues><Layers><Layer level="ARTWORK"><Texture name="$parentIcon" parentKey="Icon"/></Layer></Layers><Scripts><OnLoad>self.order="P"</OnLoad></Scripts></Frame>
    <Frame name="ChildTemplate" inherits="ParentTemplate" virtual="true"><Size y="22"/><Frames><Button parentArray="Buttons"/></Frames><Scripts><OnLoad inherit="append">self.order=self.order.."C"</OnLoad><OnShow>self.order=self.order.."S"</OnShow></Scripts></Frame></Ui>"#);
    let mut first = env(files)?;
    let mut second = env(Files::default())?;
    first.boot()?;
    first.exec(
        r#"assert(ParentTemplate==nil and ChildTemplate==nil)
        local f=CreateFrame("Frame","Instance",UIParent,"ChildTemplate")
        assert(f.tag==4 and f.order=="PCS");assert(f:GetWidth()==33 and f:GetHeight()==22)
        assert(f.Icon==InstanceIcon and f.Buttons[1]:GetParent()==f)"#,
    )?;
    assert!(
        second
            .state
            .borrow()
            .templates
            .get_template("ChildTemplate")
            .is_none()
    );
    second.exec("assert(Instance==nil); CreateFrame('Frame','LocalOnly',UIParent)")?;
    assert_eq!(
        first.state.borrow().widgets.get_id_by_name("Instance"),
        second.state.borrow().widgets.get_id_by_name("LocalOnly")
    );
    Ok(())
}
#[test]
fn cached_api_sees_rules_and_clear() -> LuaResult<()> {
    let mut env = env(Files::default())?;
    env.exec("local cached=C_Spell.GetSpellName; function call(id) return cached(id) end; assert(call(42)==nil)")?;
    env.apply_stub(AdminAction::StubApi {
        api: "C_Spell.GetSpellName".into(),
        returns: vec!["end".into()],
        sequence: vec![vec!["first".into()], vec!["next".into()]],
        match_args: Some(vec![42.into()]),
        provenance: DataProvenance::SyntheticSeed,
    })?;
    env.exec("assert(call(7)==nil);assert(call(42)=='first');assert(call(42)=='next');assert(call(42)=='end')")?;
    env.apply_stub(AdminAction::ClearApiStub { api: None })?;
    env.exec("assert(call(42)==nil and type(_G.A_Admin)=='nil')")
}
#[test]
fn reentrant_load_on_demand_fires_once() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Host", "Host.toc", "main.lua");
    files.add("Host","main.lua",r#"local name,private=...;assert(name=="Host");private.x=1
        order={};local f=CreateFrame("Frame");f:RegisterEvent("ADDON_LOADED")
        f:SetScript("OnEvent",function(_,event,name) table.insert(order,name) end)
        assert(not C_AddOns.IsAddOnLoaded("Other"))
        assert(C_AddOns.LoadAddOn("Other"));assert(order[1]=="Other");assert(C_AddOns.LoadAddOn("Other"))"#);
    files.add("Other", "Other.toc", "## LoadOnDemand: 1\npart.xml");
    files.add(
        "Other",
        "part.xml",
        r#"<Ui><Script file="first.lua"/><Script file="second.lua"/></Ui>"#,
    );
    files.add(
        "Other",
        "first.lua",
        "local name,p=...;assert(name=='Other' and p.x==nil);local loading,loaded=C_AddOns.IsAddOnLoaded(name);assert(loading and not loaded and C_AddOns.LoadAddOn(name));p.x='kept'",
    );
    files.add("Other", "second.lua", "local _,p=...;assert(p.x=='kept')");
    let mut env = env(files)?;
    env.boot()?;
    env.exec("assert(#order==2 and order[2]=='Host')")
}
fn verify_minimap(env: &mut WowLuaEnv) -> LuaResult<()> {
    env.exec("assert(Minimap==nil)")?;
    env.load_addon("Blizzard_Minimap")?;
    env.exec(
        r#"local m=Minimap;assert(m==MinimapCluster.MinimapContainer.Minimap)
        assert(m:GetObjectType()=="Minimap" and m:GetWidth()==198)
        m:HookScript("OnEnter",function(f) assert(f==m);entered=true end)"#,
    )?;
    let id = {
        let s = env.state.borrow();
        let id = s.widgets.get_id_by_name("Minimap").unwrap();
        let rect = lychee_emulate::layout_v2::compute_frame_rect(
            &s.widgets,
            id,
            s.viewport.width,
            s.viewport.height,
        );
        assert_eq!((rect.width, rect.height), (198., 198.));
        id
    };
    env.fire_script(id, "OnEnter", &[])?;
    env.exec("assert(entered==true)")
}
#[test]
fn minimap_xml_and_cached_addon_hook() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Minimap",
        "Blizzard_Minimap.toc",
        "Minimap.lua\nMainline/Minimap.xml",
    );
    files.add("Blizzard_Minimap","Minimap.lua","MinimapMixin={OnLoad=function(f) f.loaded=true end,OnEnter=function(f) f.entered=true end}");
    files.add("Blizzard_Minimap","Mainline/Minimap.xml",r#"<Ui><Frame name="MinimapCluster" parent="UIParent"><Size x="256" y="256"/><Anchors><Anchor point="TOPRIGHT"/></Anchors><Frames><Frame parentKey="MinimapContainer"><Frames><Minimap name="Minimap" parentKey="Minimap" mixin="MinimapMixin"><Size x="198" y="198"/><Anchors><Anchor point="CENTER"/></Anchors><Scripts><OnLoad method="OnLoad"/><OnEnter method="OnEnter"/></Scripts></Minimap></Frames></Frame></Frames></Frame></Ui>"#);
    let mut env = env(files)?;
    verify_minimap(&mut env)?;
    env.exec("assert(Minimap.loaded and Minimap.entered)")
}
#[test]
fn pinned_blizzard_minimap_xml() -> LuaResult<()> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return Ok(());
    };
    let path = std::path::PathBuf::from(local)
        .join("LycheeDev/cache/snapshots/440c243e015489ff216f2f57a92530ee10643c2d.lycsrc");
    if !path.try_exists().unwrap() {
        return Ok(());
    }
    let snapshot = lychee_source::index::SnapshotFile::open(&path).unwrap();
    let xml = snapshot
        .lookup_case_insensitive("Interface/AddOns/Blizzard_Minimap/Mainline/Minimap.xml")
        .unwrap()
        .1;
    // Load the real handlers referenced by this XML along with their direct Lua dependencies.
    let mut support = String::from(
        "GameTooltip=CreateFrame('GameTooltip','GameTooltip',UIParent)\nMinimapMixin={}\n",
    );
    for function in [
        "MinimapMixin:OnLoad",
        "MinimapMixin:OnEnter",
        "Minimap_OnUpdate",
        "GameTooltip_ClearAllStatusBars",
        "GameTooltip_ClearStatusBars",
        "GameTooltip_ClearStatusBarWatch",
    ] {
        let needle = format!("function {function}(");
        let body = snapshot
            .iter_files()
            .filter(|(p, _)| {
                p.ends_with(".lua") && (p.contains("Minimap") || p.contains("Tooltip"))
            })
            .filter_map(|(_, b)| std::str::from_utf8(b).ok())
            .find_map(|s| {
                let start = s.find(&needle)?;
                let s = &s[start..];
                let end = s.find("\nend")?;
                Some(&s[..end + 4])
            })
            .unwrap_or_else(|| panic!("missing Blizzard function {function}"));
        support.push_str(body);
        support.push('\n');
    }
    let mut files = Files::default();
    files.add(
        "Blizzard_Minimap",
        "Blizzard_Minimap.toc",
        "Dependencies.lua\nMainline/Minimap.xml",
    );
    files.add("Blizzard_Minimap", "Dependencies.lua", support);
    files.add("Blizzard_Minimap", "Mainline/Minimap.xml", xml);
    let mut env = env(files)?;
    verify_minimap(&mut env)?;
    env.exec(
        r#"assert(Minimap:IsEventRegistered("MINIMAP_UPDATE_ZOOM"))
        assert(Minimap:GetScript("OnUpdate")==Minimap_OnUpdate)
        assert(Minimap.ZoomIn:IsShown() and Minimap.ZoomOut:IsShown())"#,
    )
}

#[test]
fn clock_drives_animation_timers_onupdate_and_input() -> LuaResult<()> {
    let mut env = env(Files::default())?;
    env.exec(
        r#"
        local f=CreateFrame("Frame","Animated",UIParent)
        g=f:CreateAnimationGroup()
        local a=g:CreateAnimation("Alpha");a:SetDuration(1);a:SetFromAlpha(0);a:SetToAlpha(1)
        g:SetToFinalAlpha(true);g:SetScript("OnFinished",function() finished=GetTime() end)
        f:SetScript("OnUpdate",function(_,delta) updated=(updated or 0)+delta end)
        C_Timer.After(0.5,function() timer=debugprofilestop() end)
        g:Play()
        e=CreateFrame("EditBox");e:SetFocus();e:SetText("你");e:SetCursorPosition(1)
        e:SetScript("OnTextChanged",function(_,user) changed=user end)
    "#,
    )?;
    assert!(env.dispatch_input(&HostInputEvent::CharInput { text: "好".into() })?);
    env.advance_us(500_000)?;
    env.exec("assert(Animated:GetAlpha()==0.5 and g:IsPlaying());assert(timer==500 and updated==0.5);assert(e:GetText()=='你好' and changed)")?;
    env.advance_us(500_000)?;
    env.exec("assert(finished==1 and g:IsDone() and Animated:GetAlpha()==1 and updated==1)")
}

#[test]
fn addon_saved_variables_cvars_and_secure_environment() -> LuaResult<()> {
    let mut files = Files::default();
    files.add(
        "Blizzard_Trusted",
        "Blizzard_Trusted.toc",
        "## LoadFirst: 1\n## UseSecureEnvironment: 1\ninit.lua",
    );
    files.add("Blizzard_Trusted","init.lua","assert(not IsInGlobalEnvironment());PrivateValue=9;local g=GetGlobalEnvironment();g.trusted=GetCurrentEnvironment()~=g;assert(A_Admin==nil and secretwrap==nil)");
    files.add(
        "Sample",
        "Sample.toc",
        "## SavedVariables: SampleStore\n## SavedVariablesPerCharacter: CharacterStore\ninit.lua",
    );
    files.add("Sample","init.lua","assert(IsInGlobalEnvironment() and PrivateValue==nil and trusted); local f=CreateFrame('Frame');f:RegisterEvent('ADDON_LOADED');f:SetScript('OnEvent',function() assert(SampleStore.n==7 and CharacterStore=='你好' and Accidental==nil) end)");
    let mut env = env(files)?;
    env.state.borrow_mut().saved_variables.import(
        "Sample",
        false,
        "SampleStore = { n = 7 }\nAccidental=5".into(),
    );
    env.state
        .borrow_mut()
        .saved_variables
        .import("Sample", true, "CharacterStore='你好'".into());
    env.boot()?;
    env.exec("C_CVar.SetCVar('uiScale','0.75');assert(C_CVar.GetCVar('UISCALE')=='0.75'); SampleStore.n=8")?;
    env.capture_saved_variables("Sample")?;
    let s = env.state.borrow();
    assert!(
        s.world
            .cvars
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("uiscale") && v == "0.75")
    );
    assert!(
        s.saved_variables
            .image("Sample", false)
            .unwrap()
            .contains('8')
    );
    Ok(())
}

#[test]
fn widget_attachments_and_data_apis() -> LuaResult<()> {
    let mut env = env(Files::default())?;
    env.exec(r##"
        local s=CreateFrame("StatusBar");s:SetStatusBarTexture("Interface\\bar")
        assert(s:GetStatusBarTexture():GetTexture()=="Interface\\bar")
        local tip=CreateFrame("GameTooltip");tip:SetOwner(s,"ANCHOR_CURSOR");assert(tip:GetOwner()==s)
        local b=CreateFrame("Button");b:SetNormalTexture("icon");assert(b:GetNormalTexture():GetTexture()=="icon")
        local m=CreateFrame("ScrollingMessageFrame");m:AddMessage("abc");assert(m:GetNumMessages()==1 and m:GetMessageInfo(1)=="abc");m:Clear();assert(m:GetNumMessages()==0)
        assert(C_ChatInfo.RegisterAddonMessagePrefix("probe")==0 and C_ChatInfo.IsAddonMessagePrefixRegistered("probe"))
        assert(C_UI.GetUIParent()==UIParent and C_UI.GetWorldFrame()==WorldFrame)
        assert(C_StringUtil.EscapeLuaPatterns("a.b")=="a%.b" and C_EncodingUtil.SerializeJSON({1,2})=="[1,2]")
        local date=C_DateAndTime.GetCalendarTimeFromEpoch(0);assert(date.year==1970 and date.monthDay==1)
        assert(C_DateAndTime.AdjustTimeByDays(date,1).monthDay==2)
    "##)?;
    env.state.borrow_mut().world.auras.insert(
        "player".into(),
        vec![AuraRecord {
            aura_instance_id: 1,
            spell_id: 42,
            name: "Aura".into(),
            applications: 2,
            duration_sec: 10.,
            expiration_time_sec: 20.,
            is_helpful: true,
            secret_fields: vec!["duration".into()],
        }],
    );
    env.exec(r#"local a=C_UnitAuras.GetAuraDataByIndex("player",1,"HELPFUL");assert(a.name=="Aura" and issecretvalue(a.duration) and not issecretvalue(a.applications));assert(C_UnitAuras.GetAuraDataByIndex("player",1,"HARMFUL")==nil)"#)?;
    Ok(())
}

#[test]
fn bytecode_replay_and_xml_animation_share_generation_state() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Repeat", "Repeat.toc", "twice.lua\ntwice.lua\nui.xml");
    files.add(
        "Repeat",
        "twice.lua",
        "local n,p=...;assert(n=='Repeat');p.count=(p.count or 0)+1;calls=p.count;setfenv(1,{})",
    );
    files.add("Repeat","ui.xml",r#"<Ui><AnimationGroup name="FadeGroup" virtual="true" setToFinalAlpha="true"><Alpha duration="0.1" fromAlpha="0" toAlpha="0.8"/></AnimationGroup><Frame name="AnimatedPanel"><Animations><AnimationGroup parentKey="Fade" inherits="FadeGroup"><Scripts><OnFinished>self.finished=true</OnFinished></Scripts></AnimationGroup></Animations></Frame></Ui>"#);
    let mut env = env(files)?;
    env.state.borrow_mut().cache_policy = BytecodeCachePolicy::ReadOnly("memory-only".into());
    env.boot()?;
    env.exec("assert(calls==2);AnimatedPanel.Fade:Play()")?;
    env.advance_us(101000)?;
    env.exec(
        "assert(AnimatedPanel.Fade.finished and math.abs(AnimatedPanel:GetAlpha()-0.8)<0.0001)",
    )
}

#[test]
fn fonts_textures_lines_and_html_have_real_state() -> LuaResult<()> {
    let mut env = env(Files::default())?;
    env.exec(r#"
        local font=CreateFont("Face");font:SetFont("Example",17,"OUTLINE");assert(GetFontInfo("Face").height==17)
        local t=UIParent:CreateTexture();t:SetTexture(41);t:SetBlendMode("ADD");t:SetTexCoord(0.1,0.7,0.2,0.8)
        assert(t:GetTexture()==41 and t:GetTextureFileID()==41 and t:GetBlendMode()=="ADD")
        local x,y=t:GetTexCoord();assert(math.abs(x-0.1)<0.00001 and math.abs(y-0.2)<0.00001)
        local line=UIParent:CreateLine();line:SetStartPoint("TOP", UIParent,1,2)
        local a,b,c,d=line:GetStartPoint();assert(a=="TOP" and b==UIParent and c==1 and d==2)
        local html=CreateFrame("SimpleHTML");html:SetFont("p","F",14);html:SetText("<html><body><p>Hello</p></body></html>")
        local path,height=html:GetFont("p");assert(path=="F" and height==14 and html:GetContentHeight()>0)
        assert(html:GetTextData()[1].text=="Hello")
    "#)
}

#[test]
fn region_templates_resolve_scoped_strings_and_inherited_keys() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Example", "Example.toc", "Strings.lua\nStyles.xml");
    files.add(
        "Example",
        "Strings.lua",
        r#"LABEL="Translated";ParentMixin={fromMixin=function()return true end}"#,
    );
    files.add("Example","Styles.xml",r#"<Ui>
        <FontString name="BaseFont" virtual="true" mixin="ParentMixin" text="LABEL"><Size x="54" y="13"/><KeyValues><KeyValue key="base" value="yes" type="string"/></KeyValues></FontString>
        <FontString name="ChildFont" virtual="true" inherits="BaseFont" alpha="0.5"/>
        <Texture name="BaseTex" virtual="true"><Size x="42" y="17"/><KeyValues><KeyValue key="base" value="yes" type="string"/></KeyValues></Texture>
        <Texture name="ChildTex" virtual="true" inherits="BaseTex" alpha="0.25"/>
    </Ui>"#);
    let mut env = env(files)?;
    env.boot()?;
    env.exec(
        r#"
        local f=UIParent:CreateFontString("Label","ARTWORK","ChildFont")
        assert(f:GetText()=="Translated" and f:fromMixin() and f.base=="yes")
        assert(f:GetWidth()==54 and f:GetAlpha()==0.5)
        local t=UIParent:CreateTexture(nil,nil,"ChildTex")
        assert(t:GetWidth()==42 and t:GetHeight()==17 and t:GetAlpha()==0.25 and t.base=="yes")
        assert(not BaseFont and not ChildTex)
    "#,
    )
}

#[test]
fn pointer_dispatches_hover_click_drag_and_wheel() -> LuaResult<()> {
    let mut env = env(Files::default())?;
    env.exec(r#"
        order={}
        local b=CreateFrame("Button","Target",UIParent)
        b:SetPoint("TOPLEFT",UIParent,"TOPLEFT",0,0)
        b:SetSize(80,80)
        b:EnableMouse(true);b:EnableMouseWheel(true)
        b:RegisterForClicks("LeftButtonUp");b:RegisterForDrag("LeftButton")
        for _,script in ipairs({"OnEnter","OnLeave","OnMouseDown","OnMouseUp","OnClick","OnDragStart","OnDragStop","OnMouseWheel"}) do
            b:SetScript(script,function()table.insert(order,script) end)
        end
    "#)?;
    let button = MouseButton::Left;
    for event in [
        HostInputEvent::MouseClick {
            button,
            x: 4.,
            y: 5.,
        },
        HostInputEvent::MouseDown {
            button,
            x: 4.,
            y: 5.,
        },
        HostInputEvent::MouseMove { x: 10., y: 5. },
        HostInputEvent::MouseUp {
            button,
            x: 10.,
            y: 5.,
        },
        HostInputEvent::MouseWheel {
            delta: 1.,
            x: 10.,
            y: 5.,
        },
        HostInputEvent::MouseMove { x: 100., y: 100. },
    ] {
        env.dispatch_input(&event)?;
    }
    env.exec(r#"local actual=table.concat(order,",");assert(actual=="OnEnter,OnMouseDown,OnMouseUp,OnClick,OnMouseDown,OnDragStart,OnDragStop,OnMouseUp,OnMouseWheel,OnLeave",actual)"#)
}

#[test]
fn addon_catalog_reports_the_dependencies_used_by_loading() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("First", "First.toc", "## Title: My First");
    files.add(
        "Second",
        "Second.toc",
        "## Dependencies: First\n## OptionalDeps: Other\n## LoadOnDemand: 1",
    );
    let mut env = env(files)?;
    env.boot()?;
    env.exec(r#"
        assert(C_AddOns.GetNumAddOns()==2)
        local name,title=C_AddOns.GetAddOnInfo(1)
        assert(name=="First" and title=="My First")
        assert(C_AddOns.IsAddOnLoadOnDemand(2) and not C_AddOns.IsAddOnLoaded(2))
        assert(C_AddOns.GetAddOnDependencies(2)=="First" and C_AddOns.GetAddOnOptionalDependencies("Second")=="Other")
        assert(C_AddOns.LoadAddOn(2) and C_AddOns.IsAddOnLoaded(2))
    "#)
}

#[test]
fn an_include_declares_xml_intrinsics_before_sibling_instantiation() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Example", "Example.toc", "Main.xml");
    files.add("Example","Part.xml",r#"<Ui><Button name="MyControl" intrinsic="true"><KeyValues><KeyValue key="tag" type="number" value="67"/></KeyValues></Button></Ui>"#);
    files.add("Example","Main.xml",r#"<Ui><Include file="Part.xml"/><Frame name="Container"><Frames><MyControl name="$parentChild" parentKey="Child"><Size x="18" y="5"/></MyControl></Frames></Frame></Ui>"#);
    let mut e = env(files)?;
    e.boot()?;
    e.exec(r#"assert(not MyControl and Container.Child==ContainerChild);assert(Container.Child:IsObjectType("Button") and Container.Child.tag==67 and Container.Child:GetWidth()==18)"#)
}

#[test]
fn item_tooltip_uses_projected_records_and_fires_after_population() -> LuaResult<()> {
    struct Provider;
    impl DataProvider for Provider {
        fn global_string(&self, key: &str) -> DataLookup<Arc<str>> {
            NullDataProvider.global_string(key)
        }
        fn global_color(&self, key: &str) -> DataLookup<u32> {
            NullDataProvider.global_color(key)
        }
        fn atlas_by_name(&self, key: &str) -> DataLookup<AtlasEntry> {
            NullDataProvider.atlas_by_name(key)
        }
        fn spell_name(&self, id: u32) -> DataLookup<Arc<str>> {
            NullDataProvider.spell_name(id)
        }
        fn spell_aura_secrecy_mask(&self, id: u32) -> DataLookup<u32> {
            NullDataProvider.spell_aura_secrecy_mask(id)
        }
        fn cvar_meta(&self, key: &str) -> DataLookup<CVarMetaRecord> {
            NullDataProvider.cvar_meta(key)
        }
        fn item_tooltip(&self, query: ItemTooltipQuery) -> DataLookup<ItemTooltipRecord> {
            if query != ItemTooltipQuery::Item(17) {
                return DataLookup::NotFound;
            }
            DataLookup::Found {
                value: ItemTooltipRecord {
                    name: "Ink".to_owned(),
                    link: Some("item:17".to_owned()),
                    lines: vec![
                        ("Ink".to_owned(), None),
                        ("Price".to_owned(), Some("3".to_owned())),
                    ],
                },
                provenance: DataProvenance::SyntheticSeed,
            }
        }
    }
    let mut e = env(Files::default())?;
    e.state.borrow_mut().data_provider = Arc::new(Provider);
    e.exec(
        r#"
        local t=CreateFrame("GameTooltip")
        t:SetScript("OnTooltipSetItem",function(self) seen=self:NumLines() end)
        t:SetItemByID(17)
        local name,link=t:GetItem()
        assert(seen==2 and name=="Ink" and link=="item:17" and t:GetRightLine(2):GetText()=="3")
        t:SetTradeSkillItem(17,1);assert(t:NumLines()==0 and t:GetItem()==nil)
    "#,
    )
}
#[test]
fn xml_translation_and_path_use_virtual_time_and_restore_offsets() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Motion", "Motion.toc", "Frame.xml");
    files.add("Motion","Frame.xml",r#"<Ui><Frame name="Moving" parent="UIParent"><Size x="20" y="20"/><Animations><AnimationGroup parentKey="Motion"><Translation duration="1" offsetX="32" offsetY="-8"/></AnimationGroup></Animations></Frame></Ui>"#);
    let mut e = env(files)?;
    e.boot()?;
    e.exec("start=Moving:GetLeft(); Moving.Motion:Play()")?;
    e.advance_us(500000)?;
    e.exec("assert(Moving:GetLeft()==start+16)")?;
    e.advance_us(500000)?;
    e.exec(
        r#"
        assert(Moving:GetLeft()==start)
        local g=Moving:CreateAnimationGroup()
        local p=g:CreateAnimation("Path")
        p:SetDuration(1)
        p:CreateControlPoint():SetOffset(0,0)
        local point=p:CreateControlPoint();point:SetOrder(2);point:SetOffset(40,0)
        g:Play()
    "#,
    )?;
    e.advance_us(500000)?;
    e.exec("assert(Moving:GetLeft()==start+20); Moving:StopAnimating(); assert(Moving:GetLeft()==start)")
}

#[test]
fn frame_attribute_snippets_keep_private_state_and_honor_combat() -> LuaResult<()> {
    let mut files = Files::default();
    files.add("Sample", "Sample.toc", "Secure.xml");
    files.add("Sample","Secure.xml",r#"<Ui><Frame name="Owner"><Frames><Button name="Child" protected="true"/></Frames></Frame></Ui>"#);
    let mut e = env(files)?;
    e.boot()?;
    e.exec(
        r#"
        Child:SetAttribute("*value*",false)
        assert(Child:GetAttribute("shift-","value","1")==false)
        Child:SetAttribute("_childupdate-ping","answer=message")
        Owner:ChildUpdate("ping",42)
        Child:SetAttribute("read","return answer, _G")
        local ok,answer,globals=Child:ExecuteAttribute("read")
        assert(ok and answer==42 and globals==nil)
        Owner:SetAttribute("unsafe","return 10")
        assert(not Owner:ExecuteAttribute("unsafe"))
    "#,
    )?;
    e.state.borrow_mut().world.in_combat = true;
    e.exec("assert(not pcall(Child.ExecuteAttribute,Child,'read'));assert(not pcall(Child.SetAttribute,Child,'x',1))")
}

#[test]
fn frame_order_and_keyboard_propagation_follow_input_changes() -> LuaResult<()> {
    let mut e = env(Files::default())?;
    e.exec(
        r#"
        log={}
        for _,name in ipairs({"Outer","Inner"}) do
            local f=CreateFrame("Frame",name,UIParent)
            f:SetPoint("TOPLEFT"); f:SetSize(50,50);f:EnableMouse(true); f:EnableKeyboard(true)
            f:SetScript("OnEnter",function(self) entered=self:GetName() end)
            f:SetScript("OnKeyDown",function(self,key)table.insert(log,self:GetName()..key) end)
        end
        Outer:Raise();Outer:SetPropagateKeyboardInput(true)
    "#,
    )?;
    e.dispatch_input(&HostInputEvent::MouseMove { x: 4., y: 4. })?;
    e.dispatch_input(&HostInputEvent::KeyDown {
        key: "K".into(),
        shift: false,
        ctrl: false,
        alt: false,
    })?;
    e.exec("assert(entered=='Outer' and table.concat(log,',')=='OuterK,InnerK');Outer:Lower()")?;
    e.dispatch_input(&HostInputEvent::MouseMove { x: 4., y: 4. })?;
    e.exec("assert(entered=='Inner')")
}

#[test]
fn memory_pack_replays_bytecode_in_a_fresh_addon_environment() -> LuaResult<()> {
    fn source(body: &str) -> Files {
        let mut f = Files::default();
        f.add("Demo", "Demo.toc", "script.lua");
        f.add("Demo", "script.lua", body);
        f
    }
    let original = "local addon,private=...;runs=(runs or 0)+1;private.value=addon";
    let mut first = env(source(original))?;
    first.state.borrow_mut().cache_policy = BytecodeCachePolicy::ReadWrite("memory".into());
    first.boot()?;
    let pack = first.state.borrow().bytecode_for_export().unwrap().clone();
    assert_eq!(pack.entries().len(), 1);
    for (body, value) in [(original, 1), ("runs=7", 7)] {
        let mut next = env(source(body))?;
        let mut state = next.state.borrow_mut();
        state.cache_policy = BytecodeCachePolicy::ReadOnly("memory".into());
        state.seed_bytecode(&pack);
        assert!(state.bytecode_for_export().is_none());
        drop(state);
        next.boot()?;
        next.exec(&format!("assert(runs=={value})"))?;
    }
    Ok(())
}
