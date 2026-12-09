#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
#[path = "../../lychee-emulate/tests/support/scene_env.rs"]
mod support;
use lychee_emulate_win::{
    adapter,
    render::D3D11UiRenderer,
    scene::{GpuTextureUpload, TextureMips},
};
#[test]
fn circular_luminance_mask_and_text_interleaving_reach_warp_pixels() {
    let mut env = support::env();
    env.exec(r#"local b=CreateFrame('Button',nil,UIParent);b:SetSize(32,32);b:SetPoint('TOPLEFT',8,-8)
    local t=b:CreateTexture();t:SetAllPoints();t:SetTexture('icon');
    local m=b:CreateMaskTexture();m:SetAllPoints();m:SetTexture('mask');t:AddMaskTexture(m)
    local panel=CreateFrame('Frame',nil,UIParent);panel:SetSize(120,48);panel:SetPoint('TOPLEFT',50,-8)
    local back=panel:CreateTexture();back:SetAllPoints();back:SetColorTexture(0,0,1)
    local text=panel:CreateFontString();text:SetAllPoints();text:SetFont('test',32);text:SetJustifyH('LEFT');text:SetJustifyV('TOP');text:SetText('|cffff0000MMMM|r')
    front=panel:CreateTexture();front:SetPoint('TOPLEFT');front:SetSize(46,48);front:SetColorTexture(0,1,0);front:Hide()"#).unwrap();
    let mut gpu = D3D11UiRenderer::new_warp([192, 128]).unwrap();
    gpu.load_font(
        "test",
        &std::fs::read(
            std::path::Path::new(&std::env::var_os("WINDIR").unwrap()).join("Fonts/segoeui.ttf"),
        )
        .unwrap(),
    )
    .unwrap();
    let mask = (0..32 * 32)
        .flat_map(|i| {
            let x = (i % 32) as f32 - 15.5;
            let y = (i / 32) as f32 - 15.5;
            let v = if x * x + y * y <= 225. { 255 } else { 0 };
            [v, v, v, 255]
        })
        .collect();
    for (id, size, bytes) in [(7, [1, 1], vec![184, 62, 30, 255]), (8, [32, 32], mask)] {
        gpu.upload(
            id,
            &GpuTextureUpload::Rgba8(TextureMips {
                size,
                levels: vec![bytes],
            }),
        )
        .unwrap();
    }
    let paint = |g: &mut D3D11UiRenderer, e: &lychee_emulate::WowLuaEnv| {
        let scene = e.emit_scene(&mut |p| match p {
            "icon" => Some(7),
            "mask" => Some(8),
            _ => None,
        });
        let mut out = adapter::to_render_scene(&scene);
        adapter::align_text_runs_with_renderer(&scene, &mut out, g);
        g.render(&out).unwrap();
        g.readback_rgba8().unwrap()
    };
    let before = paint(&mut gpu, &env);
    env.exec("front:Show()").unwrap();
    let after = paint(&mut gpu, &env);
    let pixel = |data: &[u8], x: usize, y: usize| -> [u8; 4] {
        data[(y * 192 + x) * 4..(y * 192 + x + 1) * 4]
            .try_into()
            .unwrap()
    };
    let bg = pixel(&after, 0, 0);
    for (x, y) in [(8, 8), (39, 8), (8, 39), (39, 39)] {
        assert_eq!(pixel(&after, x, y), bg);
    }
    assert_eq!(pixel(&after, 24, 24), [184, 62, 30, 255]);
    let red = |x, y| pixel(&before, x, y) == [255, 0, 0, 255];
    assert!((8..56).any(|y| (50..96).any(|x| red(x, y))));
    assert!((8..56).all(|y| (50..96).all(|x| pixel(&after, x, y) == [0, 255, 0, 255])));
    assert!(
        (8..56)
            .any(|y| (96..170).any(|x| red(x, y) && pixel(&after, x, y) == pixel(&before, x, y)))
    );
}
