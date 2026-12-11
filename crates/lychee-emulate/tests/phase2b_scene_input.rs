#[path = "support/session.rs"]
mod session_assertions;
use session_assertions::SessionAssertions;

use lychee_emulate::{
    input_dispatch::{HitGrid, MemoryClipboard},
    *,
};
#[path = "support/scene_env.rs"]
mod support;
use HostInputEvent::*;
use MouseButton::Left;
fn key(k: &str, shift: bool, ctrl: bool) -> HostInputEvent {
    KeyDown {
        key: k.into(),
        shift,
        ctrl,
        alt: false,
    }
}
fn send(
    env: &mut WowLuaEnv,
    event: HostInputEvent,
    clip: &mut MemoryClipboard,
) -> input_dispatch::InputDispatchResult {
    let r = env.dispatch_input_with_clipboard(&event, clip);
    assert!(r.lua_errors.is_empty(), "{event:?}: {:?}", r.lua_errors);
    r
}
#[test]
fn default_texture_quad_matches_explicit_identity_uvs() {
    let mut env = support::env();
    env.exec(
        r#"local f=CreateFrame("Frame",nil,UIParent)
        f:SetSize(45.25,17.5); f:SetPoint("CENTER",3,-7); f:SetScale(1.25)
        Tex=f:CreateTexture(); Tex:SetAllPoints(); Tex:SetColorTexture(0.2,0.4,0.8,0.9)
        Tex:SetVertexColor(0.3,0.7,1); Tex:SetTexelSnappingBias(0.75)"#,
    )
    .unwrap();
    let plain = env.emit_scene(&mut |_| None);
    assert!(
        plain
            .strata_batches
            .iter()
            .any(|batch| batch.vertices.len() >= 4)
    );
    env.exec("Tex:SetTexCoord(0,1,0,1)").unwrap();
    assert_eq!(
        env.emit_scene(&mut |_| None).strata_batches,
        plain.strata_batches
    );
}

#[test]
fn point_inspection_tracks_scene_mutations_and_viewport_changes() {
    let mut session = EmulateSession::new(SessionConfig::default(), None, None).unwrap();
    session.eval_addon_lua("Hit = CreateFrame('Button', 'Hit', UIParent); Hit:SetSize(40, 40); Hit:SetPoint('CENTER'); Hit:EnableMouse(true)").unwrap();
    let is_hit = |s: &EmulateSession, x, y| {
        s.inspect_point(x, y)
            .iter()
            .any(|r| r.name.as_deref() == Some("Hit"))
    };
    session.snapshot_scene();
    assert!(is_hit(&session, 1280.0, 720.0));
    session.set_viewport(800, 600);
    assert!(!is_hit(&session, 1280.0, 720.0));
    assert!(is_hit(&session, 400.0, 300.0));
    session.snapshot_scene();
    session.eval_addon_lua("Hit:Hide()").unwrap();
    assert!(!is_hit(&session, 400.0, 300.0));
}

#[test]
fn paint_order_markup_and_utf16_slots() {
    let mut e = support::env();
    e.exec(r#"local f=CreateFrame("Frame",nil,UIParent);f:SetSize(160,60);f:SetPoint("TOPLEFT")
 local t=f:CreateTexture(nil,"ARTWORK");t:SetAllPoints();t:SetColorTexture(1,0,0)
 local label=f:CreateFontString(nil,"ARTWORK");label:SetAllPoints();label:SetText("😀|cff00ff00中|Ti:12:8|t|r|A:gem:10:9|a")
 local top=f:CreateTexture(nil,"ARTWORK");top:SetAllPoints();top:SetColorTexture(0,0,1)"#).unwrap();
    let scene = e.emit_scene(&mut |p| match p {
        "i" => Some(17),
        "atlas:gem" => Some(18),
        _ => None,
    });
    let list = scene
        .strata_batches
        .iter()
        .find(|b| !b.text_runs.is_empty())
        .unwrap();
    let text = &list.text_runs[0];
    assert_eq!(list.runs.len(), 2);
    assert_eq!(
        (
            list.runs[0].index_count,
            text.before_run,
            list.runs[1].index_start
        ),
        (6, 1, 6)
    );
    assert_eq!(text.text, "😀中\u{fffc}\u{fffc}");
    assert_eq!(
        (text.color_spans[0].start, text.color_spans[0].length),
        (2, 2)
    );
    let icons = &text.inline_icons;
    assert_eq!(
        (
            icons[0].utf16_index,
            icons[0].texture_srv_id,
            icons[0].width,
            icons[0].height
        ),
        (3, 17, 8., 12.)
    );
    assert_eq!((icons[1].utf16_index, icons[1].texture_srv_id), (4, 18));
}
#[test]
fn fontstring_spacing_updates_layout_and_scales_into_the_scene() {
    let mut env = support::env();
    env.exec(
        r#"local f=UIParent:CreateFontString(nil,"ARTWORK")
        f:SetPoint("CENTER"); f:SetScale(1.5); f:SetText("A\nB")
        local before=f:GetStringHeight()
        f:SetSpacing(6)
        assert(f:GetSpacing()==6 and f:GetStringHeight()==before+6)"#,
    )
    .unwrap();
    let scene = env.emit_scene(&mut |_| None);
    let run = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.text_runs)
        .find(|r| r.text == "A\nB")
        .unwrap();
    assert_eq!(run.line_spacing, 9.);
}
#[test]
fn axis_aligned_thin_border_textures_keep_one_physical_pixel() {
    let mut env = support::env();
    env.exec(
        r#"local f=CreateFrame("Frame",nil,UIParent)
        f:SetPoint("TOPLEFT",10.2,-10.2); f:SetSize(30,20)
        for _,edge in ipairs({"TOP","BOTTOM","LEFT","RIGHT"}) do
            local t=f:CreateTexture(); t:SetTexture("white"); t:SetPoint(edge)
            if edge=="TOP" or edge=="BOTTOM" then t:SetSize(30,0.53) else t:SetSize(0.53,20) end
        end"#,
    )
    .unwrap();
    let scene = env.emit_scene(&mut |_| Some(1));
    let verts: Vec<_> = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.vertices)
        .collect();
    let mut edges = Vec::new();
    let (quads, remainder) = verts.as_chunks::<4>();
    assert!(remainder.is_empty());
    for quad in quads {
        let [x, y] = quad[0].position;
        let [right, bottom] = quad[2].position;
        assert_eq!([x, y, right, bottom].map(f32::fract), [0.; 4]);
        edges.push([x as i32, y as i32, (right - x) as i32, (bottom - y) as i32]);
    }
    edges.sort();
    assert_eq!(
        edges,
        [
            [10, 10, 1, 20],
            [10, 10, 30, 1],
            [10, 29, 30, 1],
            [39, 10, 1, 20]
        ]
    );
}

#[test]
fn sliced_texture_and_dual_masks_share_screen_space() {
    let mut e = support::env();
    e.exec(r#"f=CreateFrame('Frame',nil,UIParent);f:SetSize(80,60);f:SetPoint('TOPLEFT',10,-10)
 t=f:CreateTexture();t:SetAllPoints();t:SetTexture('image');t:SetTextureSliceMargins(5,6,7,8);t:SetHorizTile(true);t:SetVertTile(true)
 for i=1,2 do local m=f:CreateMaskTexture();m:SetPoint('TOPLEFT',-10*i,10*i);m:SetSize(100,100);m:SetTexture('m'..i);t:AddMaskTexture(m) end
 assert(t:GetNumMaskTextures()==2)"#).unwrap();
    let scene = e.emit_scene(&mut |k| match k {
        "image" => Some(1),
        "m1" => Some(2),
        "m2" => Some(3),
        _ => None,
    });
    let b = scene
        .strata_batches
        .iter()
        .find(|b| !b.runs.is_empty())
        .unwrap();
    assert_eq!(b.vertices.len(), 36);
    assert_eq!(b.indices.len(), 54);
    assert!(b.runs.iter().all(|r| r.texture_srv_id == Some(1)
        && r.mask0_srv_id == Some(2)
        && r.mask1_srv_id == Some(3)));
    assert!(
        b.runs
            .iter()
            .any(|r| r.address_mode == TexAddressMode::TileUv)
    );
    let v = b.vertices[0];
    assert!(v.mask0_uv.iter().all(|v| (v - 0.1).abs() < 1e-6));
    assert!(v.mask1_uv.iter().all(|v| (v - 0.2).abs() < 1e-6));
    // Verified from Wow.exe ui.bls PERM 1: MaskTexture samples alpha only (never luminance).
    let lum_flags = vertex_flags::MASK0_LUMINANCE | vertex_flags::MASK1_LUMINANCE;
    assert_eq!(v.flags & lum_flags, 0);
    assert_ne!(v.flags & vertex_flags::SNAP_PIXEL_GRID, 0);
}
#[test]
fn cooldown_uses_manual_clock_and_changes_fingerprint() {
    let mut e = support::env();
    e.exec("c=CreateFrame('Cooldown',nil,UIParent);c:SetSize(50,50);c:SetPoint('TOPLEFT');c:SetCooldown(0,4);c:SetReverse(true)").unwrap();
    let a = e.emit_scene(&mut |_| None);
    assert_eq!(
        a.visual_fingerprint(),
        e.emit_scene(&mut |_| None).visual_fingerprint()
    );
    e.advance_us(1_000_000).unwrap();
    let b = e.emit_scene(&mut |_| None);
    let v = b
        .strata_batches
        .iter()
        .flat_map(|s| &s.vertices)
        .find(|v| v.flags & vertex_flags::COOLDOWN_SWIPE != 0)
        .unwrap();
    assert_ne!(v.flags & vertex_flags::COOLDOWN_REVERSE, 0);
    assert_eq!(v.desat_and_progress[1], 0.25);
    assert_ne!(a.visual_fingerprint(), b.visual_fingerprint());
}
#[test]
fn hit_grid_clips_and_dispatches_hover_click_and_wheel() {
    let mut e = support::env();
    e.exec(r#"log={}
 local low=CreateFrame('Button','Low',UIParent);low:SetAllPoints();low:SetFrameStrata('LOW')
 local f=CreateFrame('ScrollFrame','View',UIParent);f:SetPoint('TOPLEFT');f:SetSize(40,40);f:SetFrameStrata('HIGH')
 local child=CreateFrame('Button','Child',f);child:SetSize(100,100);child:SetPoint('TOPLEFT');f:SetScrollChild(child);child:EnableMouseWheel(true);child:RegisterForClicks("RightButtonUp")
 for _,name in ipairs({'OnEnter','OnLeave','PreClick','OnClick','PostClick','OnMouseWheel'}) do
 child:SetScript(name,function(self,arg) if name=='OnEnter' then assert(self:IsMouseOver()) end;if name=='OnLeave' then assert(not self:IsMouseOver()) end;if name=='OnMouseWheel' then assert(arg==-2) end;table.insert(log,name) end) end"#).unwrap();
    let scene = e.emit_scene(&mut |_| None);
    let grid = HitGrid::new(&scene.hit_regions);
    let id = |n| e.state.borrow().widgets.get_id_by_name(n);
    assert_eq!(
        grid.hit_test(UiPoint { x: 39., y: 30. }, false),
        id("Child")
    );
    assert_eq!(grid.hit_test(UiPoint { x: 40., y: 30. }, false), id("Low"));
    let mut c = MemoryClipboard::default();
    for ev in [
        MouseMove { x: 10., y: 10. },
        MouseClick {
            button: MouseButton::Right,
            x: 10.,
            y: 10.,
        },
        MouseWheel {
            delta: -2.,
            x: 10.,
            y: 10.,
        },
        MouseMove { x: 100., y: 50. },
    ] {
        send(&mut e, ev, &mut c);
    }
    e.exec("assert(table.concat(log,',')=='OnEnter,PreClick,OnClick,PostClick,OnMouseWheel,OnLeave',table.concat(log,','))").unwrap()
}
#[test]
fn pointer_moves_frame_and_button_state() {
    let mut e = support::env();
    e.exec(r#"f=CreateFrame('Button','DragMe',UIParent);f:SetSize(50,40);f:SetPoint('TOPLEFT',10,-10);f:SetMovable(true);f:RegisterForDrag('LeftButton')
 f:SetScript('OnDragStart',function(self) self:StartMoving() end);f:SetScript('OnDragStop',function(self) self:StopMovingOrSizing() end)
 f:SetNormalTexture('normal');f:SetPushedTexture('pressed');f:SetDisabledTexture('disabled')"#).unwrap();
    let mut c = MemoryClipboard::default();
    let slots = |e: &WowLuaEnv| {
        e.emit_scene(&mut |p| match p {
            "normal" => Some(1),
            "pressed" => Some(2),
            "disabled" => Some(3),
            _ => None,
        })
        .strata_batches
        .into_iter()
        .flat_map(|b| b.runs)
        .filter_map(|r| r.texture_srv_id)
        .collect::<Vec<_>>()
    };
    assert_eq!(slots(&e), [1]);
    send(
        &mut e,
        MouseDown {
            button: Left,
            x: 15.,
            y: 15.,
        },
        &mut c,
    );
    assert_eq!(slots(&e), [2]);
    send(&mut e, MouseMove { x: 35., y: 25. }, &mut c);
    send(
        &mut e,
        MouseUp {
            button: Left,
            x: 35.,
            y: 25.,
        },
        &mut c,
    );
    e.exec("assert(f:GetLeft()==30 and f:GetButtonState()=='NORMAL');f:Disable()")
        .unwrap();
    assert_eq!(slots(&e), [3]);
}
#[test]
fn clipboard_and_composition_edit_only_the_committed_selection() {
    let mut e = support::env();
    e.exec(r#"e=CreateFrame('EditBox','Edit',UIParent);e:SetPoint('TOPLEFT');e:SetSize(160,32);e:SetText('AB')
 e:SetScript('OnTextChanged',function(_,user) if user then changed=(changed or 0)+1 end end)
 e:SetScript('OnEditFocusLost',function() lost=true end)
 panel=CreateFrame('Frame','Panel',UIParent);table.insert(UISpecialFrames,'Panel')"#).unwrap();
    let mut c = MemoryClipboard::default();
    send(
        &mut e,
        MouseClick {
            button: Left,
            x: 6.,
            y: 10.,
        },
        &mut c,
    );
    e.exec("assert(e:HasFocus() and e:GetCursorPosition()==0)")
        .unwrap();
    for ev in [
        key("END", false, false),
        key("LEFT", true, false),
        key("C", false, true),
        key("HOME", false, false),
        key("V", false, true),
    ] {
        send(&mut e, ev, &mut c);
    }
    assert_eq!(c.0, "B");
    e.exec("assert(e:GetText()=='BAB' and changed==1)").unwrap();
    let result = send(
        &mut e,
        ImePreedit {
            text: "你😀".into(),
            cursor: 1,
        },
        &mut c,
    );
    e.exec("assert(e:GetText()=='BAB' and changed==1)").unwrap();
    let ov = e.emit_scene(&mut |_| None).focused_editbox.unwrap();
    assert_eq!(
        (&*ov.text, &*ov.preedit_text, ov.preedit_cursor),
        ("BAB", "你😀", 1)
    );
    assert_eq!(result.ime_caret_rect, ov.caret_rect);
    assert!(ov.caret_rect.unwrap().x > ov.rect.x);
    send(
        &mut e,
        ImeCommit {
            text: "你😀".into(),
        },
        &mut c,
    );
    e.exec("assert(e:GetText()=='B你😀AB' and changed==2)")
        .unwrap();
    send(&mut e, key("BACKSPACE", false, false), &mut c);
    send(&mut e, key("DELETE", false, false), &mut c);
    e.exec("assert(e:GetText()=='B你B')").unwrap();
    send(&mut e, FocusLost, &mut c);
    send(&mut e, key("ESCAPE", false, false), &mut c);
    e.exec("assert(lost and not Panel:IsShown())").unwrap()
}

#[test]
fn widget_geometry_and_document_rows_match_lua_changes() {
    let mut e = support::env();
    e.exec(r#"
        bar=CreateFrame('StatusBar',nil,UIParent);bar:SetPoint('TOPLEFT');bar:SetSize(80,12)
        bar:SetMinMaxValues(0,100);bar:SetValue(25);bar:SetStatusBarTexture('bar');bar:SetStatusBarColor(1,0.5,0.25,1)
        slide=CreateFrame('Slider',nil,UIParent);slide:SetPoint('TOPLEFT',5,-22);slide:SetSize(110,10);slide:SetMinMaxValues(0,100);slide:SetOrientation('HORIZONTAL')
        slide:SetThumbTexture('thumb');slide:GetThumbTexture():SetSize(10,10);slide:SetScript('OnValueChanged',function(self,v) moved=v end)
        line=UIParent:CreateLine();line:SetStartPoint('TOPLEFT',UIParent,1,-1);line:SetEndPoint('TOPLEFT',UIParent,31,-41);line:SetThickness(2);line:SetTexture('line')
        chat=CreateFrame('MessageFrame',nil,UIParent);chat:SetSize(80,20);chat:SetPoint('TOPLEFT',0,-38);chat:AddMessage('Message',0.2,0.3,0.4)
        tip=CreateFrame('GameTooltip',nil,UIParent);tip:SetSize(96,32);tip:SetPoint('TOPLEFT',90,-40);tip:AddDoubleLine('Left','Right');tip:Show()
        html=CreateFrame('SimpleHTML',nil,UIParent);html:SetSize(160,40);html:SetPoint('TOPLEFT',0,-80);html:SetJustifyH('LEFT')
        html:SetText('<html><body><p><a href="quest:42">Link</a></p></body></html>');html:SetScript('OnHyperlinkClick',function(_,link,label,button) clicked=link..label..button end)
        model=CreateFrame('PlayerModel','ModelProof',UIParent);model:SetSize(20,20);model:SetPoint('TOPLEFT')
    "#).unwrap();
    let mut c = MemoryClipboard::default();
    send(
        &mut e,
        MouseDown {
            button: Left,
            x: 10.,
            y: 25.,
        },
        &mut c,
    );
    send(&mut e, MouseMove { x: 85., y: 25. }, &mut c);
    send(
        &mut e,
        MouseUp {
            button: Left,
            x: 85.,
            y: 25.,
        },
        &mut c,
    );
    e.exec("assert(moved==75 and slide:GetValue()==75)")
        .unwrap();
    send(
        &mut e,
        MouseClick {
            button: Left,
            x: 3.,
            y: 85.,
        },
        &mut c,
    );
    e.exec("assert(clicked=='quest:42LinkLeftButton',tostring(clicked))")
        .unwrap();
    let scene = e.emit_scene(&mut |k| match k {
        "bar" => Some(1),
        "thumb" => Some(2),
        "line" => Some(3),
        _ => None,
    });
    let verts = |id| {
        scene
            .strata_batches
            .iter()
            .flat_map(|b| &b.vertices)
            .filter(|v| v.tex_slot == id)
            .collect::<Vec<_>>()
    };
    let bar = verts(1);
    assert_eq!(bar.len(), 4);
    assert_eq!(bar[1].position[0] - bar[0].position[0], 20.);
    assert_eq!(bar[0].color, [1., 0.5, 0.25, 1.]);
    assert_eq!(verts(2)[0].position, [80., 22.]);
    let line = verts(3);
    assert_eq!(line.len(), 4);
    let dx = line[1].position[0] - line[0].position[0];
    let dy = line[1].position[1] - line[0].position[1];
    assert!((dx - 30.).abs() < 1e-4 && (dy - 40.).abs() < 1e-4);
    let labels = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.text_runs)
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>();
    for expected in ["Message", "Left", "Right", "Link"] {
        assert!(labels.contains(&expected), "{labels:?}");
    }
    assert_eq!(scene.unsupported_3d[0].name.as_deref(), Some("ModelProof"));
}
#[test]
fn click_registration_double_click_and_focus_keys() {
    let mut e = support::env();
    e.exec(r#"log={};b=CreateFrame('Button',nil,UIParent);b:SetSize(40,50);b:SetPoint('TOPLEFT');b:RegisterForClicks('AnyDown','RightButtonUp')
    b:SetScript('OnClick',function(_,button,down) table.insert(log,button..(down and 'D' or 'U')) end);b:SetScript('OnDoubleClick',function() double=true end)
    e=CreateFrame('EditBox',nil,UIParent);e:SetPoint('TOPLEFT',50,0);e:SetSize(90,30)
    e:SetScript('OnEnterPressed',function() enter=true end);e:SetScript('OnEscapePressed',function() escaped=true end)
    e:SetScript('OnKeyUp',function(_,key) released=key end)"#).unwrap();
    let mut c = MemoryClipboard::default();
    for _ in 0..2 {
        send(
            &mut e,
            MouseClick {
                button: MouseButton::Right,
                x: 5.,
                y: 5.,
            },
            &mut c,
        );
    }
    e.exec("assert(double and table.concat(log,',')=='RightButtonD,RightButtonU,RightButtonD,RightButtonU');e:SetFocus();e:SetText('text')").unwrap();
    for ev in [
        key("A", false, true),
        key("X", false, true),
        ImePreedit {
            text: "字".into(),
            cursor: 1,
        },
        ImeCancel,
        key("ENTER", false, false),
        key("ESCAPE", false, false),
        KeyUp {
            key: "ESCAPE".into(),
            ctrl: false,
            shift: false,
            alt: false,
        },
    ] {
        send(&mut e, ev, &mut c);
    }
    e.exec("assert(e:GetText()=='' and enter and escaped and released=='ESCAPE')")
        .unwrap();
    assert_eq!(c.0, "text");
    assert!(
        e.emit_scene(&mut |_| None)
            .focused_editbox
            .unwrap()
            .preedit_text
            .is_empty()
    );
}

#[test]
fn intrinsic_image_size_controls_tile_repeat_and_editbox_parses_markup() {
    struct Image;
    impl scene_emit::SceneTextureLookup for Image {
        fn resolve(&mut self, key: &str) -> Option<u32> {
            (key == "tile").then_some(1)
        }
        fn dimensions(&self, id: u32) -> Option<[u32; 2]> {
            (id == 1).then_some([16, 8])
        }
    }
    let mut e = support::env();
    e.exec(r#"local b=CreateFrame("EditBox",nil,UIParent);b:SetSize(64,32);b:SetPoint("TOPLEFT");b:SetText("😀|cff00ff00中|Ttile:8:8|t|r");
    local t=b:CreateTexture();t:SetAllPoints();t:SetTexture("tile");t:SetHorizTile(true);t:SetVertTile(true)"#).unwrap();
    let scene = e.emit_scene_with_lookup(&mut Image);
    let b = scene
        .strata_batches
        .iter()
        .find(|b| !b.text_runs.is_empty())
        .unwrap();
    assert!(b.vertices.iter().any(|v| v.tex_coords == [4., 4.]));
    assert_eq!(b.text_runs[0].text, "😀中\u{fffc}");
    assert_eq!(b.text_runs[0].inline_icons[0].utf16_index, 3);
}

#[test]
fn same_level_siblings_paint_in_frame_order() {
    let mut e = support::env();
    e.exec(
        r#"
        local a=CreateFrame("Frame",nil,UIParent);a:SetSize(40,40);a:SetPoint("TOPLEFT")
        local b=CreateFrame("Frame",nil,UIParent);b:SetAllPoints(a)
        assert(a:GetFrameLevel()==b:GetFrameLevel())
        local back=b:CreateTexture(nil,"BACKGROUND");back:SetAllPoints();back:SetTexture("b")
        local front=a:CreateTexture(nil,"OVERLAY");front:SetAllPoints();front:SetTexture("a")
    "#,
    )
    .unwrap();
    let scene = e.emit_scene(&mut |name| match name {
        "a" => Some(1),
        "b" => Some(2),
        _ => None,
    });
    let slots: Vec<_> = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.runs)
        .filter_map(|r| r.texture_srv_id)
        .collect();
    assert_eq!(slots, [1, 2]);
}

#[test]
fn wow_render_pipeline_three_masks_wraps_filters_font_flags_and_post_process_across_all_builds() {
    for (alias, version, iface) in [
        ("retail", "12.0.5", 120005),
        ("forever", "1.60.1", 16001),
        ("classic", "5.5.0", 50500),
        ("titan", "3.80.0", 38000),
        ("classic-era", "1.15.8", 11508),
        ("anniversary", "2.5.5", 20505),
    ] {
        let mut e = support::env_for_channel(alias, version, iface);
        // Default CVars must yield an identity post-process pass (zero extra GPU pass).
        let default_scene = e.emit_scene(&mut |_| None);
        assert!(
            default_scene.post_process.is_identity(),
            "{alias}: default post_process must be identity: {:?}",
            default_scene.post_process
        );

        e.exec(
            r#"
            local f = CreateFrame("Frame", "RenderPipeTest", UIParent)
            f:SetSize(64, 64)
            f:SetPoint("TOPLEFT", 10, -10)
            local t = f:CreateTexture(nil, "ARTWORK")
            t:SetAllPoints()
            t:SetTexture("base_tex", "MIRROR", "CLAMPTOWHITE", "NEAREST")
            t:SetTexelSnappingBias(0.75)
            local m1 = f:CreateMaskTexture()
            m1:SetAllPoints()
            m1:SetTexture("mask_a", "REPEAT", "CLAMP")
            local m2 = f:CreateMaskTexture()
            m2:SetAllPoints()
            m2:SetTexture("mask_b", "CLAMPTOBLACK", "MIRROR")
            local m3 = f:CreateMaskTexture()
            m3:SetAllPoints()
            m3:SetTexture("mask_c")
            m3:SetTextureSliceMargins(8, 8, 8, 8)
            t:AddMaskTexture(m1)
            t:AddMaskTexture(m2)
            t:AddMaskTexture(m3)

            local fs = f:CreateFontString(nil, "OVERLAY")
            fs:SetPoint("CENTER")
            fs:SetFont("Fonts\\FRIZQT__.TTF", 14, "OUTLINE, MONOCHROME, SLUG")
            fs:SetText("Hello")

            SetCVar("contrast", "75")
            SetCVar("brightness", "60")
            SetCVar("gamma", "2.0")
            SetCVar("colorblindSimulator", "2")
            SetCVar("colorblindWeaknessFactor", "0.8")
        "#,
        )
        .unwrap();

        let scene = e.emit_scene(&mut |name| match name {
            "base_tex" => Some(1),
            "mask_a" => Some(2),
            "mask_b" => Some(3),
            "mask_c" => Some(4),
            _ => None,
        });
        let run = scene
            .strata_batches
            .iter()
            .flat_map(|b| &b.runs)
            .find(|r| r.texture_srv_id == Some(1))
            .expect("base_tex run missing");
        assert_eq!(run.mask0_srv_id, Some(2));
        assert_eq!(run.mask1_srv_id, Some(3));
        assert_eq!(run.mask2_srv_id, Some(4));
        assert_eq!(run.filter_mode, TexFilterMode::Nearest);
        assert_eq!(run.wrap_u, TexWrapMode::Mirror);
        assert_eq!(run.wrap_v, TexWrapMode::ClampToWhite);
        assert_eq!(run.mask_wrap[0], [TexWrapMode::Repeat, TexWrapMode::Clamp]);
        assert_eq!(
            run.mask_wrap[1],
            [TexWrapMode::ClampToBlack, TexWrapMode::Mirror]
        );
        assert_eq!(
            run.mask_wrap[2],
            [
                TexWrapMode::ClampToBlackAdditive,
                TexWrapMode::ClampToBlackAdditive
            ]
        );

        let vert = scene
            .strata_batches
            .iter()
            .flat_map(|b| &b.vertices)
            .find(|v| v.tex_slot == 1)
            .expect("base_tex vertex missing");
        assert!((vert.texel_snapping_bias - 0.75).abs() < 1e-5);

        let tr = scene
            .strata_batches
            .iter()
            .flat_map(|b| &b.text_runs)
            .find(|tr| tr.text == "Hello")
            .expect("Hello text run missing");
        assert!(tr.monochrome);
        assert_eq!(tr.outline, FontOutlineMode::Outline);

        assert!(!scene.post_process.is_identity());
        assert!((scene.post_process.contrast - 1.5).abs() < 1e-4);
        assert!((scene.post_process.brightness - 0.1).abs() < 1e-4);
        assert!((scene.post_process.gamma - 0.5).abs() < 1e-4);
        assert_eq!(scene.post_process.colorblind_mode, 2);
        assert!((scene.post_process.colorblind_strength - 0.8).abs() < 1e-4);
    }
}

#[test]
fn visual_epoch_stays_stable_on_idle_ticks_and_redundant_setters() {
    let mut s = EmulateSession::new(SessionConfig::default(), None, None).unwrap();
    s.fire_startup_events().unwrap();
    s.eval_addon_lua(
        r#"
        VisFrame = CreateFrame("Frame", "VisFrame", UIParent)
        VisFrame:SetSize(120, 40)
        VisFrame:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 20, -20)
        VisLabel = VisFrame:CreateFontString(nil, "OVERLAY")
        VisLabel:SetPoint("CENTER")
        VisLabel:SetText("Stable")
        VisLabel:SetTextColor(1, 1, 1, 1)

        HidFrame = CreateFrame("Frame", "HidFrame", UIParent)
        HidFrame:SetSize(80, 30)
        HidFrame:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 10, -10)
        HidLabel = HidFrame:CreateFontString(nil, "OVERLAY")
        HidLabel:SetText("Hidden")
        HidFrame:Hide()

        VisFrame:SetScript("OnUpdate", function()
            VisFrame:ClearAllPoints()
            VisFrame:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 20, -20)
            VisLabel:SetText("Stable")
            VisLabel:SetTextColor(1, 1, 1, 1)
            HidLabel:SetText("MutatedHidden" .. tostring(GetTime()))
        end)
        "#,
    )
    .unwrap();
    let _ = s.snapshot_scene();
    s.step_clock(16_667).unwrap();

    let baseline = s.visual_epoch();
    for _ in 0..5 {
        s.step_clock(16_667).unwrap();
    }
    assert_eq!(
        s.visual_epoch(),
        baseline,
        "idle OnUpdate with identical anchor/text and hidden-frame edits must not advance visual_epoch"
    );

    s.eval_addon_lua(r#"VisFrame:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 48, -20)"#)
        .unwrap();
    assert_ne!(
        s.visual_epoch(),
        baseline,
        "moving a visible frame must advance visual_epoch"
    );

    let before_show = s.visual_epoch();
    s.eval_addon_lua("HidFrame:Show()").unwrap();
    assert_ne!(
        s.visual_epoch(),
        before_show,
        "showing a previously hidden frame must advance visual_epoch"
    );
}

#[test]
fn scroll_offset_updates_visual_and_hit_without_marking_subtree_layout_dirty() {
    let mut e = support::env();
    e.exec(
        r#"
        local sf = CreateFrame("ScrollFrame", "PerfScroll", UIParent)
        sf:SetSize(200, 100)
        sf:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 10, -10)
        local child = CreateFrame("Frame", "PerfScrollChild", sf)
        child:SetSize(200, 400)
        sf:SetScrollChild(child)
        local btn = CreateFrame("Button", "PerfScrollBtn", child)
        btn:SetSize(180, 30)
        btn:SetPoint("TOPLEFT", child, "TOPLEFT", 10, -120)
        btn:EnableMouse(true)
        "#,
    )
    .unwrap();
    let _ = e.emit_scene(&mut |_| None);
    let epoch_before = e.state.borrow().visual_epoch();

    e.exec("PerfScroll:SetVerticalScroll(100)").unwrap();
    assert!(
        !e.state.borrow().widgets.has_pending_layout_work(),
        "SetVerticalScroll must not mark the scrolled subtree rect-dirty"
    );
    assert_ne!(
        e.state.borrow().visual_epoch(),
        epoch_before,
        "SetVerticalScroll must advance visual_epoch"
    );
    let scene = e.emit_scene(&mut |_| None);
    let hit = scene
        .hit_regions
        .iter()
        .find(|r| r.name.as_deref() == Some("PerfScrollBtn"))
        .expect("scrolled button should be visible inside clip");
    assert!((hit.rect.y - 30.0).abs() < 1.5, "got {:?}", hit.rect);
}

#[test]
fn active_on_update_cache_skips_hidden_frames_and_refreshes_on_show_hide() {
    let mut s = EmulateSession::new(SessionConfig::default(), None, None).unwrap();
    s.fire_startup_events().unwrap();
    s.eval_addon_lua(
        r#"
        _G.HiddenTicks = 0
        _G.VisibleTicks = 0
        HidTickFrame = CreateFrame("Frame", "HidTickFrame", UIParent)
        HidTickFrame:Hide()
        HidTickFrame:SetScript("OnUpdate", function() _G.HiddenTicks = _G.HiddenTicks + 1 end)

        VisTickFrame = CreateFrame("Frame", "VisTickFrame", UIParent)
        VisTickFrame:SetScript("OnUpdate", function() _G.VisibleTicks = _G.VisibleTicks + 1 end)
        "#,
    )
    .unwrap();
    s.step_clock(16_667).unwrap();
    s.step_clock(16_667).unwrap();
    s.assert_lua("return _G.HiddenTicks", "0");
    s.assert_lua("return _G.VisibleTicks", "2");

    s.eval_addon_lua("HidTickFrame:Show(); VisTickFrame:Hide()")
        .unwrap();
    s.step_clock(16_667).unwrap();
    s.assert_lua("return _G.HiddenTicks", "1");
    s.assert_lua("return _G.VisibleTicks", "2");
}
