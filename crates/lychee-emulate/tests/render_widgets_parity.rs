use lychee_emulate::*;
#[path = "support/scene_env.rs"]
mod support;

fn vertices(scene: &FrameScene) -> impl Iterator<Item = &UiVertex> {
    scene
        .strata_batches
        .iter()
        .flat_map(|batch| &batch.vertices)
}

fn textured(scene: &FrameScene, slot: i32) -> Vec<UiVertex> {
    vertices(scene)
        .filter(|v| v.tex_slot == slot)
        .copied()
        .collect()
}

fn near(actual: [f32; 2], expected: [f32; 2]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.001),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn vertex_offsets_follow_lua_corner_order_scale_and_clear() {
    let mut env = support::env();
    env.exec(
        r#"local f=CreateFrame("Frame",nil,UIParent)
        f:SetSize(30,20); f:SetScale(2); f:SetPoint("CENTER")
        tex=f:CreateTexture(); tex:SetAllPoints(); tex:SetTexture("image")"#,
    )
    .unwrap();
    let baseline = textured(&env.emit_scene(&mut |_| Some(1)), 1);
    env.exec("for i=1,4 do tex:SetVertexOffset(i,i,-2*i) end")
        .unwrap();
    let changed = textured(&env.emit_scene(&mut |_| Some(1)), 1);
    assert_eq!(changed.len(), 4);
    for ((v, old), index) in changed.iter().zip(&baseline).zip([1., 3., 4., 2.]) {
        near(
            v.position,
            [old.position[0] + index * 2., old.position[1] + index * 4.],
        );
        assert_eq!(v.tex_coords, old.tex_coords);
    }
    env.exec("tex:ClearVertexOffsets()").unwrap();
    assert_eq!(textured(&env.emit_scene(&mut |_| Some(1)), 1), baseline);
}

#[test]
fn backdrop_insets_and_eight_atlas_cells_preserve_tiling_and_orientation() {
    let mut env = support::env();
    env.exec(
        r#"local f=CreateFrame("Frame",nil,UIParent)
        f:SetPoint("TOPLEFT",10,-20); f:SetSize(80,48)
        f:SetBackdrop({bgFile="bg",edgeFile="edge",edgeSize=8,tile=true,tileSize=4,
            insets={left=1,right=2,top=3,bottom=4}})
        f:SetBackdropBorderColor(0.25,0.5,1,0.75)"#,
    )
    .unwrap();
    let scene = env.emit_scene(&mut |p| match p {
        "bg" => Some(1),
        "edge" => Some(2),
        _ => None,
    });
    let bg = textured(&scene, 1);
    assert_eq!(bg.len(), 4);
    near(bg[0].position, [11., 23.]);
    near(bg[2].position, [88., 64.]);
    near(bg[2].tex_coords, [77. / 4., 41. / 4.]);
    let border = textured(&scene, 2);
    assert_eq!(border.len(), 8 * 4);
    for (i, (tl, br)) in [
        ([10., 28.], [18., 60.]),
        ([82., 28.], [90., 60.]),
        ([18., 20.], [82., 28.]),
        ([18., 60.], [82., 68.]),
        ([10., 20.], [18., 28.]),
        ([82., 20.], [90., 28.]),
        ([10., 60.], [18., 68.]),
        ([82., 60.], [90., 68.]),
    ]
    .into_iter()
    .enumerate()
    {
        let cell = [i as f32 / 8., 0., (i + 1) as f32 / 8., 1.];
        let q: Vec<_> = border.iter().filter(|v| v.cell_bounds == cell).collect();
        assert_eq!(q.len(), 4);
        near(q[0].position, tl);
        near(q[2].position, br);
        let expected_uvs = match i {
            0 | 1 => [[0., 0.], [1., 0.], [1., 4.], [0., 4.]],
            2 | 3 => [[0., 8.], [0., 0.], [1., 0.], [1., 8.]],
            _ => [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        };
        for (v, uv) in q.iter().zip(expected_uvs) {
            near(v.tex_coords, uv);
            assert_eq!(v.color, [0.25, 0.5, 1., 0.75]);
        }
    }
    let runs: Vec<_> = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.runs)
        .filter(|r| r.texture_srv_id == Some(2))
        .collect();
    assert!(
        runs.iter()
            .any(|r| r.wrap_v == TexWrapMode::Repeat && r.index_count == 24)
    );
    assert!(
        runs.iter()
            .any(|r| r.wrap_v == TexWrapMode::Clamp && r.index_count == 24)
    );
}

#[test]
fn solid_backdrop_preserves_four_one_pixel_edges() {
    let mut env = support::env();
    env.exec(
        r#"local f=CreateFrame("Frame",nil,UIParent)
        f:SetPoint("TOPLEFT",10.2,-20.2); f:SetSize(80,48)
        f:SetBackdrop({bgFile="bg",edgeSize=0.6}); f:SetBackdropBorderColor(0,1,0,1)"#,
    )
    .unwrap();
    let scene = env.emit_scene(&mut |_| Some(1));
    let solid = textured(&scene, -1);
    assert_eq!(solid.len(), 16);
    for q in solid.as_chunks::<4>().0 {
        let [x, y] = q[0].position;
        let [r, b] = q[2].position;
        assert_eq!([x, y, r, b].map(f32::fract), [0.; 4]);
        assert!((r - x) == 1. || (b - y) == 1.);
        assert_eq!(q[0].color, [0., 1., 0., 1.]);
    }
}

#[test]
fn cooldown_formats_centered_text_without_swipe_and_flashes_after_expiry() {
    let mut env = support::env();
    env.exec(
        r#"c=CreateFrame("Cooldown",nil,UIParent)
        c:SetPoint("TOPLEFT",10,-20); c:SetSize(48,48); c:SetDrawSwipe(false)
        c:SetBlingTexture("flash"); c:SetAlpha(0.8)"#,
    )
    .unwrap();
    let scene = |e: &WowLuaEnv| e.emit_scene(&mut |p| (p == "flash").then_some(1));
    let labels = |s: FrameScene| {
        s.strata_batches
            .into_iter()
            .flat_map(|b| b.text_runs)
            .collect::<Vec<_>>()
    };
    for (seconds, expected) in [(1.2, "1.2"), (15., "15"), (120., "2m"), (3600., "1h")] {
        env.exec(&format!("c:SetCooldown(0,{seconds})")).unwrap();
        let runs = labels(scene(&env));
        assert_eq!(runs.len(), 1);
        let run = &runs[0];
        assert_eq!(run.text, expected);
        assert_eq!(run.rect, UiRect::new(10., 20., 48., 48.));
        assert_eq!((&*run.justify_h, &*run.justify_v), ("CENTER", "MIDDLE"));
        assert!(!run.word_wrap);
    }
    env.exec("c:SetCooldown(5,1)").unwrap();
    assert!(labels(scene(&env)).is_empty());
    env.exec("c:SetCooldown(0,1); c:SetHideCountdownNumbers(true)")
        .unwrap();
    assert!(labels(scene(&env)).is_empty());
    env.exec("c:SetHideCountdownNumbers(false)").unwrap();
    assert!(textured(&scene(&env), 1).is_empty());
    env.advance_us(1_000_000).unwrap();
    let expiry = scene(&env);
    assert!(expiry.strata_batches.iter().all(|b| b.text_runs.is_empty()));
    assert!(
        expiry
            .strata_batches
            .iter()
            .flat_map(|b| &b.runs)
            .any(|r| r.texture_srv_id == Some(1) && r.blend_mode == UiBlendMode::Add)
    );
    let flash = textured(&expiry, 1);
    assert_eq!(flash.len(), 4);
    assert_eq!(flash[0].color[3], 0.8);
    env.advance_us(175_000).unwrap();
    let half = textured(&scene(&env), 1);
    assert!((half[0].color[3] - 0.4).abs() < 0.001);
    env.exec("c:SetDrawBling(false)").unwrap();
    assert!(textured(&scene(&env), 1).is_empty());
    env.exec("c:SetDrawBling(true)").unwrap();
    env.advance_us(180_000).unwrap();
    assert!(textured(&scene(&env), 1).is_empty());
}

#[test]
fn color_select_fallback_draws_white_to_hue_wheel_and_hue_to_black_bar() {
    let mut env = support::env();
    env.exec(
        r#"c=CreateFrame("ColorSelect",nil,UIParent)
        c:SetPoint("TOPLEFT"); c:SetSize(100,80); c:SetColorHSV(180,0.5,0.25)"#,
    )
    .unwrap();
    let scene = env.emit_scene(&mut |_| None);
    let has = |pos: [f32; 2], color| {
        vertices(&scene).any(|v| {
            v.color == color
                && (v.position[0] - pos[0]).abs() < 0.001
                && (v.position[1] - pos[1]).abs() < 0.001
        })
    };
    assert!(has([40., 40.], [1., 1., 1., 1.]));
    assert!(has([80., 40.], [1., 0., 0., 1.]));
    assert!(has([0., 40.], [0., 1., 1., 1.]));
    assert!(has([86., 0.], [0.5, 1., 1., 1.]));
    assert!(has([86., 80.], [0., 0., 0., 1.]));
    // The wheel thumb is halfway to cyan; the brightness thumb is 3/4 down its bar.
    assert!(has([25., 40.], [0., 0., 0., 1.]));
    assert!(has([84., 58.], [0., 0., 0., 1.]));
    env.exec("c:Hide()").unwrap();
    assert_eq!(vertices(&env.emit_scene(&mut |_| None)).count(), 0);
}

#[test]
fn color_select_uses_each_attached_region_once_and_repositions_thumbs() {
    let mut env = support::env();
    env.exec(r#"c=CreateFrame("ColorSelect",nil,UIParent)
        c:SetPoint("TOPLEFT"); c:SetSize(120,100)
        local wheel=c:CreateTexture(); wheel:SetPoint("TOPLEFT",10,-10); wheel:SetSize(50,50); wheel:SetTexture("wheel")
        c:SetColorWheelTexture(wheel)
        local bar=c:CreateTexture(); bar:SetPoint("TOPLEFT",90,-10); bar:SetSize(10,55); bar:SetTexture("bar")
        c:SetColorValueTexture(bar)
        wt=c:CreateTexture(nil,"OVERLAY"); wt:SetSize(8,6); wt:SetTexture("wt"); c:SetColorWheelThumbTexture(wt)
        local vt=c:CreateTexture(nil,"OVERLAY"); vt:SetSize(14,4); vt:SetTexture("vt"); c:SetColorValueThumbTexture(vt)
        c:SetColorHSV(90,1,0.25)"#).unwrap();
    let render = |e: &WowLuaEnv| {
        e.emit_scene(&mut |p| match p {
            "wheel" => Some(1),
            "bar" => Some(2),
            "wt" => Some(3),
            "vt" => Some(4),
            _ => None,
        })
    };
    let scene = render(&env);
    assert_eq!(vertices(&scene).count(), 16);
    for (slot, tl, br) in [
        (1, [10., 10.], [60., 60.]),
        (2, [90., 10.], [100., 65.]),
        (3, [31., 7.], [39., 13.]),
        (4, [88., 49.25], [102., 53.25]),
    ] {
        let q = textured(&scene, slot);
        assert_eq!(q.len(), 4);
        near(q[0].position, tl);
        near(q[2].position, br);
    }
    env.exec("c:SetColorRGB(1,0,0)").unwrap();
    let red = render(&env);
    near(textured(&red, 3)[0].position, [56., 32.]);
    near(textured(&red, 4)[0].position, [88., 8.]);
    env.exec("wt:Hide()").unwrap();
    assert!(textured(&render(&env), 3).is_empty());
}

#[test]
fn minimap_masks_ground_and_arrow_but_keeps_addon_button_unclipped_and_clickable() {
    let mut env = support::env();
    env.exec(
        r#"m=CreateFrame("Minimap",nil,UIParent); m:SetPoint("TOPLEFT",20,-20); m:SetSize(80,80)
        local pin=CreateFrame("Button","LibDBIcon_Test",m)
        pin:SetPoint("TOPLEFT",90,-10); pin:SetSize(10,10); pin:EnableMouse(true)
        pin:RegisterForClicks("LeftButtonUp"); pin:SetScript("OnClick",function() clicked=true end)
        local icon=pin:CreateTexture(); icon:SetAllPoints(); icon:SetTexture("icon")"#,
    )
    .unwrap();
    let render = |e: &WowLuaEnv| {
        e.emit_scene(&mut |p| match p {
            "mask" => Some(1),
            "arrow" => Some(2),
            "icon" => Some(3),
            _ => None,
        })
    };
    let plain = render(&env);
    let ground = vertices(&plain).find(|v| v.position == [20., 20.]).unwrap();
    assert_ne!(ground.flags & vertex_flags::CIRCLE_CLIP, 0);
    assert!(vertices(&plain).any(|v| v.position == [60., 52.] && v.color[0] == 1.));
    // A north tick and the gold ring distinguish the map boundary from its arrow.
    assert!(vertices(&plain).any(|v| v.position == [59., 21.] && v.color[0] == 1.));
    assert!(vertices(&plain).any(|v| v.position == [100., 60.] && v.color[0] > 0.5));
    env.exec(r#"m:SetMaskTexture("mask"); m:SetPlayerTexture("arrow")"#)
        .unwrap();
    let scene = render(&env);
    let ground = vertices(&scene).find(|v| v.position == [20., 20.]).unwrap();
    assert_eq!(ground.mask0_slot, 1);
    assert_eq!(ground.flags & vertex_flags::CIRCLE_CLIP, 0);
    near(ground.mask0_uv, [0., 0.]);
    let arrow = textured(&scene, 2);
    assert_eq!(arrow.len(), 4);
    near(arrow[0].position, [52., 52.]);
    near(arrow[2].position, [68., 68.]);
    near(arrow[0].mask0_uv, [0.4, 0.4]);
    let icon = textured(&scene, 3);
    assert_eq!(icon.len(), 4);
    near(icon[0].position, [110., 30.]);
    assert_eq!(icon[0].mask0_slot, -1);
    assert_eq!(icon[0].flags & vertex_flags::CIRCLE_CLIP, 0);
    let slots: Vec<_> = scene
        .strata_batches
        .iter()
        .flat_map(|b| &b.runs)
        .map(|r| r.texture_srv_id)
        .collect();
    assert!(
        slots.iter().position(|s| *s == Some(2)).unwrap()
            < slots.iter().position(|s| *s == Some(3)).unwrap()
    );
    let pin = scene
        .hit_regions
        .iter()
        .find(|r| r.name.as_deref() == Some("LibDBIcon_Test"))
        .unwrap();
    assert!(pin.mouse_enabled);
    assert!(pin.rect.contains(UiPoint { x: 115., y: 35. }));
    assert!(pin.scissor_rect[2] >= 120);
    let click = env.dispatch_input_with_clipboard(
        &HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: 115.,
            y: 35.,
        },
        &mut input_dispatch::MemoryClipboard::default(),
    );
    assert!(click.lua_errors.is_empty(), "{:?}", click.lua_errors);
    env.exec("assert(clicked)").unwrap();
}
