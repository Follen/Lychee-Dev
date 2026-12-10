#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
use image::RgbaImage;
mod support;
use lychee_emulate_win::{
    render::{D3D11UiRenderer, RendererAdapter},
    scene::*,
    visual_diff::*,
};

const SIZE: [u32; 2] = [16, 16];
fn gpu() -> D3D11UiRenderer {
    D3D11UiRenderer::new(SIZE, RendererAdapter::Warp).unwrap()
}
fn quad(color: [f32; 4]) -> FrameScene {
    let vertices = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|uv| UiVertex {
        position: uv.map(|n| n * 16.),
        uv,
        local_uv: uv,
        mask_uv: [uv, uv, uv],
        color,
        ..Default::default()
    });
    FrameScene {
        vertices: vertices.to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        runs: vec![DrawRun {
            index_start: 0,
            index_count: 6,
            blend_mode: UiBlendMode::Disable,
            scissor_rect: [0, 0, 16, 16],
            address_mode: TexAddressMode::Clamp,
            ..Default::default()
        }],
        ..Default::default()
    }
}
fn render(g: &mut D3D11UiRenderer, s: &FrameScene) -> RgbaImage {
    g.render(s).unwrap();
    RgbaImage::from_raw(16, 16, g.readback_rgba8().unwrap()).unwrap()
}
fn fingerprint() -> RenderFingerprint {
    RenderFingerprint {
        build: "test".into(),
        viewport: SIZE,
        ui_scale: 1.,
        font_hash: "font".into(),
    }
}
fn unorm(v: f32) -> u8 {
    (v * 255.).round().clamp(0., 255.) as u8
}

#[test]
fn six_blends_match_exact_pixels_across_backgrounds() {
    // Verified 1:1 against Wow.exe SwapChain (DXGI_FORMAT_R8G8B8A8_UNORM @ 0x3a4f5cb),
    // CGxDeviceD3D11 blend tables (0x3a4a8d0), ui.bls, and ui_alphatest.bls (128/255).
    use UiBlendMode::*;
    let mut g = gpu();
    let mut signatures = Vec::new();
    let rgb = [128u8, 64, 192];
    let alpha = 0.25f32;
    let dst_alpha = 0.4f32;
    for mode in [Disable, Blend, AlphaKey, Add, Mod, Mod2x] {
        let mut signature = Vec::new();
        for bg in [[0u8, 0, 0], [128, 128, 128], [255, 128, 0]] {
            let mut s = quad([128. / 255., 64. / 255., 192. / 255., alpha]);
            let dst = bg.map(|b| f32::from(b) / 255.);
            s.clear = [dst[0], dst[1], dst[2], dst_alpha];
            s.runs[0].blend_mode = mode;
            let got = render(&mut g, &s).get_pixel(0, 0).0;
            let mut expected = [0u8; 4];
            for i in 0..3 {
                let src = f32::from(rgb[i]) / 255.;
                expected[i] = unorm(match mode {
                    Disable => src,
                    Blend => src * alpha + dst[i] * (1. - alpha),
                    AlphaKey => dst[i],
                    Add => src * alpha + dst[i],
                    Mod => src * dst[i],
                    Mod2x => src * dst[i] * 2.,
                });
            }
            expected[3] = unorm(match mode {
                Disable => alpha,
                Blend => alpha + dst_alpha * (1. - alpha),
                AlphaKey | Add => dst_alpha,
                Mod => alpha * dst_alpha,
                Mod2x => (alpha * dst_alpha) * 2.,
            });
            for c in 0..4 {
                assert!(
                    got[c].abs_diff(expected[c]) <= 1,
                    "{mode:?} on {bg:?}: got {got:?} vs expected {expected:?}"
                );
            }
            signature.push(got);
        }
        assert!(!signatures.contains(&signature));
        signatures.push(signature);
    }
    // AlphaKey threshold is 128/255 (~0.501961) per Wow.exe ui_alphatest.bls:
    // 0.50 (127.5/255) clips; 128/255 passes!
    let mut s = quad([1., 0., 0., 128. / 255.]);
    s.runs[0].blend_mode = AlphaKey;
    assert_eq!(render(&mut g, &s).get_pixel(15, 15).0, [255, 0, 0, 255]);
    let mut s_clip = quad([1., 0., 0., 127. / 255.]);
    s_clip.runs[0].blend_mode = AlphaKey;
    assert_eq!(render(&mut g, &s_clip).get_pixel(15, 15).0, [0, 0, 0, 0]);
}
#[test]
fn nested_clip_has_no_leaks_and_png_round_trips() {
    let mut g = gpu();
    let mut s = quad([1.; 4]);
    s.runs[0].scissor_rect = intersect_clip([1, 4, 13, 15], [4, 1, 15, 12]);
    let pixels = render(&mut g, &s);
    for (x, y, p) in pixels.enumerate_pixels() {
        assert_eq!(
            p.0,
            if (4..13).contains(&x) && (4..12).contains(&y) {
                [255; 4]
            } else {
                [0; 4]
            }
        );
    }
    let dir = support::TempDir::new().unwrap();
    let path = dir.path().join("frame.png");
    g.save_png(&path).unwrap();
    assert_eq!(image::open(path).unwrap().to_rgba8(), pixels);
}
fn block(format: u32, color: u16) -> Vec<u8> {
    let mut b = match format {
        1 => vec![],
        2 => vec![255; 8],
        3 => vec![255, 255, 0, 0, 0, 0, 0, 0],
        _ => unreachable!(),
    };
    b.extend(color.to_le_bytes());
    b.extend([0; 6]);
    b
}
#[test]
fn invalid_scene_preserves_last_frame_and_empty_runs_clear() {
    let mut g = gpu();
    let mut scene = quad([1.; 4]);
    let previous = render(&mut g, &scene);
    scene.runs[0].texture_srv_id = Some(777);
    assert!(g.render(&scene).is_err());
    assert_eq!(g.readback_rgba8().unwrap(), previous.into_raw());
    scene.runs[0].index_count = 0;
    scene.indices.clear();
    scene.vertices.clear();
    assert!(render(&mut g, &scene).as_raw().iter().all(|&b| b == 0));
}
#[test]
fn bc_formats_sample_compressed_top_and_lower_mips() {
    let mut g = gpu();
    for format in [1, 2, 3] {
        let m = TextureMips {
            size: [8, 8],
            levels: vec![
                block(format, 0xf800).repeat(4),
                block(format, 0x07e0),
                block(format, 0x001f),
                block(format, 0xffff),
            ],
        };
        let texture = match format {
            1 => GpuTextureUpload::Bc1Srgb(m),
            2 => GpuTextureUpload::Bc2Srgb(m),
            _ => GpuTextureUpload::Bc3Srgb(m),
        };
        g.upload(9, &texture).unwrap();
        let mut s = quad([1.; 4]);
        s.runs[0].texture_srv_id = Some(9);
        assert_eq!(render(&mut g, &s).get_pixel(4, 4).0, [255, 0, 0, 255]);
        for v in &mut s.vertices {
            v.position = v.position.map(|x| x / 4.);
        }
        assert_eq!(render(&mut g, &s).get_pixel(1, 1).0, [0, 255, 0, 255]);
    }
}
#[test]
fn clock_sweep_covers_correct_quadrants_in_both_directions() {
    let mut g = gpu();
    let mut s = quad([1.; 4]);
    for reverse in [false, true] {
        for progress in [0., 0.25, 0.5, 1.] {
            for v in &mut s.vertices {
                v.flags = FLAG_COOLDOWN_SWIPE | if reverse { FLAG_COOLDOWN_REVERSE } else { 0 };
                v.cooldown_progress = progress;
            }
            let pixels = render(&mut g, &s);
            let probes = [(12, 3), (12, 12), (3, 12), (3, 3)];
            for (i, (x, y)) in probes.into_iter().enumerate() {
                let order = if reverse { 3 - i } else { i };
                assert_eq!(
                    pixels.get_pixel(x, y)[3] > 0,
                    order >= ((progress * 4.) as usize)
                );
            }
            assert_eq!(
                pixels.pixels().filter(|p| p[3] != 0).count(),
                (256. * (1. - progress)) as usize
            );
        }
    }
}
#[test]
fn masks_circle_tiling_and_continuous_linear_luminance() {
    let mut g = gpu();
    let rgba = |v: Vec<u8>, size| {
        GpuTextureUpload::Rgba8(TextureMips {
            size,
            levels: vec![v],
        })
    };
    g.upload(0, &rgba(vec![0, 0, 0, 128], [1, 1])).unwrap();
    g.upload(1, &rgba(vec![128, 128, 128, 255], [1, 1]))
        .unwrap();
    let mut s = quad([1., 0., 0., 1.]);
    s.runs[0].mask0_srv_id = Some(0);
    s.runs[0].mask1_srv_id = Some(1);
    for v in &mut s.vertices {
        v.flags = FLAG_MASK1_LUMINANCE | FLAG_CIRCLE_CLIP;
        v.desaturation = 0.5;
    }
    let image = render(&mut g, &s);
    let px = image.get_pixel(8, 8).0;
    // Mask0 alpha (128/255) * Mask1 opaque luminance (128/255) = ~64/255 in UNORM.
    assert!(px[3].abs_diff(64) <= 1, "got alpha {}", px[3]);
    assert_eq!(image.get_pixel(0, 0)[3], 0);
    // Verified from Wow.exe ui.bls: Rec.601 luma = 0.299 on [1,0,0], lerp 0.5 -> [0.6495, 0.1495, 0.1495].
    for (channel, expected) in px[..3]
        .iter()
        .zip([unorm(0.6495), unorm(0.1495), unorm(0.1495)])
    {
        assert!(
            channel.abs_diff(expected) <= 1,
            "got {px:?} vs expected Rec.601"
        );
    }
    // Verify Wow.exe ui.bls pre-tint desaturation: a desaturated texture tinted green stays green!
    g.upload(3, &rgba(vec![200, 0, 0, 255], [1, 1])).unwrap();
    let mut s_desat = quad([0.0, 1.0, 0.0, 1.0]);
    s_desat.runs[0].texture_srv_id = Some(3);
    for v in &mut s_desat.vertices {
        v.desaturation = 1.0;
    }
    let desat_px = render(&mut g, &s_desat).get_pixel(8, 8).0;
    let expected_g = unorm((200. / 255.) * 0.299);
    assert_eq!(desat_px[0], 0);
    assert!(desat_px[1].abs_diff(expected_g) <= 1, "got {desat_px:?}");
    assert_eq!(desat_px[2], 0);
    g.upload(
        2,
        &rgba(
            vec![
                0, 0, 255, 255, 200, 0, 0, 255, 0, 200, 0, 255, 0, 0, 255, 255,
            ],
            [4, 1],
        ),
    )
    .unwrap();
    let mut s = quad([0.502, 1., 1., 1.]);
    s.runs[0].texture_srv_id = Some(2);
    s.runs[0].address_mode = TexAddressMode::TileU;
    for v in &mut s.vertices {
        v.uv_rect = [0.25, 0., 0.75, 1.];
        v.uv[0] *= 2.;
    }
    let out = render(&mut g, &s);
    assert_eq!(out.get_pixel(0, 8).0, [100, 0, 0, 255]);
    assert_eq!(out.get_pixel(8, 8).0, [100, 0, 0, 255]);
    assert_eq!(out.get_pixel(7, 8).0, [0, 200, 0, 255]);
}
#[test]
fn visual_oracle_rejects_injected_faults_and_mismatched_captures() {
    let mut g = gpu();
    let mut s = quad([1.; 4]);
    s.runs[0].scissor_rect = [4, 4, 12, 12];
    let original = render(&mut g, &s);
    let fp = fingerprint();
    let diff = |expected: &RgbaImage, actual: &RgbaImage, kind| {
        let report = compare(
            (&fp, expected),
            (&fp, actual),
            &[Region {
                rect: [0, 0, 16, 16],
                kind,
            }],
            &[],
        )
        .unwrap();
        let Comparison::Comparable { regions, .. } = &report else {
            panic!("same scene must be comparable")
        };
        assert!(regions[0].mismatch_rate() > 0.);
        let dir = support::TempDir::new().unwrap();
        let path = dir.path().join("diff.png");
        report.save_heatmap(&path).unwrap();
        assert!(
            image::open(path)
                .unwrap()
                .to_rgba8()
                .pixels()
                .any(|p| p[0] == 255)
        );
    };
    s.runs[0].scissor_rect = [5, 4, 13, 12];
    diff(&original, &render(&mut g, &s), RegionKind::GeometryEdge);
    s.runs.clear();
    diff(&original, &render(&mut g, &s), RegionKind::TextEdge);
    let mut s = quad([1., 0., 0., 0.25]);
    let base = render(&mut g, &s);
    s.runs[0].blend_mode = UiBlendMode::Blend;
    diff(&base, &render(&mut g, &s), RegionKind::Flat);
    for v in &mut s.vertices {
        v.flags = FLAG_COOLDOWN_SWIPE;
        v.cooldown_progress = 0.25;
    }
    let base = render(&mut g, &s);
    for v in &mut s.vertices {
        v.flags |= FLAG_COOLDOWN_REVERSE;
    }
    diff(&base, &render(&mut g, &s), RegionKind::GeometryEdge);
    for other in [
        RenderFingerprint {
            build: "other".into(),
            ..fp.clone()
        },
        RenderFingerprint {
            viewport: [8, 16],
            ..fp.clone()
        },
        RenderFingerprint {
            ui_scale: 2.,
            ..fp.clone()
        },
        RenderFingerprint {
            font_hash: "other".into(),
            ..fp.clone()
        },
    ] {
        assert!(matches!(
            compare((&fp, &original), (&other, &original), &[], &[]).unwrap(),
            Comparison::Incomparable
        ));
    }
    let mut flaw = original.clone();
    flaw.get_pixel_mut(0, 0)[0] = 1;
    flaw.get_pixel_mut(2, 2)[0] = 20;
    let regions = [
        Region {
            rect: [0, 0, 4, 4],
            kind: RegionKind::Flat,
        },
        Region {
            rect: [0, 0, 4, 4],
            kind: RegionKind::OutsideScissor,
        },
    ];
    let Comparison::Comparable { regions, .. } =
        compare((&fp, &original), (&fp, &flaw), &regions, &[[2, 2, 3, 3]]).unwrap()
    else {
        panic!()
    };
    assert_eq!(regions[0].different, 0);
    assert_eq!(regions[1].different, 1);
    assert_eq!(regions[0].compared, 15);
}

#[test]
fn three_masks_six_wrap_modes_filters_and_post_process_match_wow_shaders() {
    let mut g = gpu();
    let rgba = |v: Vec<u8>, size| {
        GpuTextureUpload::Rgba8(TextureMips {
            size,
            levels: vec![v],
        })
    };
    // 1. Three simultaneous MaskTextures (0..3 masks verified in Wow.exe ps_ui.bls PERM 0..3).
    g.upload(10, &rgba(vec![0, 0, 0, 200], [1, 1])).unwrap();
    g.upload(11, &rgba(vec![0, 0, 0, 180], [1, 1])).unwrap();
    g.upload(12, &rgba(vec![0, 0, 0, 128], [1, 1])).unwrap();
    let mut s3 = quad([1., 1., 1., 1.]);
    s3.runs[0].mask0_srv_id = Some(10);
    s3.runs[0].mask1_srv_id = Some(11);
    s3.runs[0].mask2_srv_id = Some(12);
    let expected_a = unorm((200. / 255.) * (180. / 255.) * (128. / 255.));
    let px3 = render(&mut g, &s3).get_pixel(8, 8).0;
    assert!(
        px3[3].abs_diff(expected_a) <= 1,
        "3-mask alpha got {} expected {}",
        px3[3],
        expected_a
    );

    // 2. All 6 ps_ui.bls wrap modes on a 2x1 [Red, Blue] texture with UV spanning [0.0, 2.0].
    g.upload(13, &rgba(vec![255, 0, 0, 255, 0, 0, 255, 255], [2, 1]))
        .unwrap();
    let test_wrap = |g: &mut D3D11UiRenderer, mode: TexWrapMode| -> [u8; 4] {
        let mut s = quad([1., 1., 1., 1.]);
        s.runs[0].texture_srv_id = Some(13);
        s.runs[0].filter_mode = TexFilterMode::Nearest;
        s.runs[0].wrap_u = mode;
        for v in &mut s.vertices {
            v.uv[0] *= 2.0; // pixel 15 has u = 15.5/16 * 2.0 = 1.9375 (outside [0,1])
        }
        render(g, &s).get_pixel(15, 8).0
    };
    assert_eq!(test_wrap(&mut g, TexWrapMode::Clamp), [0, 0, 255, 255]);
    assert_eq!(test_wrap(&mut g, TexWrapMode::Repeat), [0, 0, 255, 255]);
    assert_eq!(test_wrap(&mut g, TexWrapMode::ClampToBlack), [0, 0, 0, 255]);
    assert_eq!(
        test_wrap(&mut g, TexWrapMode::ClampToBlackAdditive),
        [0, 0, 0, 0]
    );
    assert_eq!(
        test_wrap(&mut g, TexWrapMode::ClampToWhite),
        [255, 255, 255, 255]
    );
    // Mirror at u=1.9375 reflects to 0.0625 -> left red texel!
    assert_eq!(test_wrap(&mut g, TexWrapMode::Mirror), [255, 0, 0, 255]);

    // 3. NEAREST vs LINEAR sampler filtering across a 2x1 Red/Blue transition at center (x=8).
    let sample_center = |g: &mut D3D11UiRenderer, filter: TexFilterMode| -> [u8; 4] {
        let mut s = quad([1., 1., 1., 1.]);
        s.runs[0].texture_srv_id = Some(13);
        s.runs[0].filter_mode = filter;
        render(g, &s).get_pixel(8, 8).0
    };
    let nearest_px = sample_center(&mut g, TexFilterMode::Nearest);
    let linear_px = sample_center(&mut g, TexFilterMode::Linear);
    assert_eq!(nearest_px, [0, 0, 255, 255], "NEAREST must snap to right texel");
    assert!(
        linear_px[0] > 40 && linear_px[2] > 40,
        "LINEAR must blend red and blue at seam, got {linear_px:?}"
    );

    // 4. Per-vertex texel_snapping_bias (0.0 smooth linear vs 1.0 crisp texel-center snap).
    let sample_bias = |g: &mut D3D11UiRenderer, bias: f32| -> [u8; 4] {
        let mut s = quad([1., 1., 1., 1.]);
        s.runs[0].texture_srv_id = Some(13);
        s.runs[0].filter_mode = TexFilterMode::Trilinear;
        for v in &mut s.vertices {
            v.flags = FLAG_SNAP_PIXEL_GRID;
            v.texel_snapping_bias = bias;
        }
        render(g, &s).get_pixel(7, 8).0
    };
    let bias_linear = sample_bias(&mut g, 0.0);
    let bias_crisp = sample_bias(&mut g, 1.0);
    assert!(
        bias_crisp[0] > bias_linear[0],
        "bias=1.0 must snap closer to pure red than bias=0.0: {bias_crisp:?} vs {bias_linear:?}"
    );

    // 5. Full-screen ps_ffxcolorcorrection (Contrast -> Brightness -> Gamma) + Colorblind simulation.
    let mut s_post = quad([0.6, 0.4, 0.2, 1.0]);
    assert!(s_post.post_process.is_identity());
    let base_px = render(&mut g, &s_post).get_pixel(8, 8).0;
    assert_eq!(base_px, [unorm(0.6), unorm(0.4), unorm(0.2), 255]);

    s_post.post_process = PostProcessConfig {
        contrast: 1.5,
        brightness: 0.1,
        gamma: 0.5,
        colorblind_mode: 0,
        colorblind_strength: 0.0,
    };
    let cc_px = render(&mut g, &s_post).get_pixel(8, 8).0;
    for (i, ch) in [0.6f32, 0.4, 0.2].into_iter().enumerate() {
        let expected = unorm(((ch - 0.5) * 1.5 + 0.1 + 0.5).clamp(0.0, 1.0).powf(0.5));
        assert!(
            cc_px[i].abs_diff(expected) <= 2,
            "channel {i}: got {} expected {expected}",
            cc_px[i]
        );
    }

    // Colorblind Protanopia / Deuteranopia / Tritanopia must each shift pure red [1,0,0] distinctly.
    let mut s_cb = quad([1.0, 0.0, 0.0, 1.0]);
    s_cb.post_process = PostProcessConfig {
        colorblind_mode: 1,
        colorblind_strength: 1.0,
        ..Default::default()
    };
    let protan = render(&mut g, &s_cb).get_pixel(8, 8).0;
    assert!(
        protan[0] < 160 && protan[1] > 120,
        "Protanopia should shift pure red toward olive/yellow, got {protan:?}"
    );
    s_cb.post_process.colorblind_mode = 2;
    let deutan = render(&mut g, &s_cb).get_pixel(8, 8).0;
    assert!(
        deutan[1] > protan[1],
        "Deuteranopia should produce higher G than Protanopia on pure red: {deutan:?} vs {protan:?}"
    );
    s_cb.post_process.colorblind_mode = 3;
    let tritan = render(&mut g, &s_cb).get_pixel(8, 8).0;
    assert!(
        tritan[0] > 235 && tritan[1] < 10,
        "Tritanopia should keep pure red mostly red, got {tritan:?}"
    );
}
