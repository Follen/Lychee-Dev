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
        mask_uv: [uv, uv],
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
            texture_srv_id: None,
            mask0_srv_id: None,
            mask1_srv_id: None,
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
fn linear(byte: u8) -> f32 {
    let v = f32::from(byte) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn srgb(v: f32) -> u8 {
    let x = if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    };
    (x * 255.).round().clamp(0., 255.) as u8
}

#[test]
fn six_blends_match_exact_pixels_across_backgrounds() {
    use UiBlendMode::*;
    let mut g = gpu();
    let mut signatures = Vec::new();
    let rgb = [128, 64, 192];
    let alpha = 0.25;
    for mode in [Disable, Blend, AlphaKey, Add, Mod, Mod2x] {
        let mut signature = Vec::new();
        for bg in [[0, 0, 0], [128, 128, 128], [255, 128, 0]] {
            let mut s = quad([128. / 255., 64. / 255., 192. / 255., alpha]);
            let dst = bg.map(linear);
            s.clear = [dst[0], dst[1], dst[2], 0.4];
            s.runs[0].blend_mode = mode;
            let got = render(&mut g, &s).get_pixel(0, 0).0;
            let mut expected = [0; 4];
            for i in 0..3 {
                let src = linear(rgb[i]);
                expected[i] = srgb(match mode {
                    Disable => src,
                    Blend => src * alpha + dst[i] * (1. - alpha),
                    AlphaKey => dst[i],
                    Add => src * alpha + dst[i],
                    Mod => src * dst[i],
                    Mod2x => src * dst[i] * 2.,
                });
            }
            expected[3] = match mode {
                Disable => 64,
                Blend => 140,
                _ => 102,
            };
            assert_eq!(got, expected, "{mode:?} on {bg:?}");
            signature.push(got);
        }
        assert!(!signatures.contains(&signature));
        signatures.push(signature);
    }
    let mut s = quad([1., 0., 0., 0.5]);
    s.runs[0].blend_mode = AlphaKey;
    assert_eq!(render(&mut g, &s).get_pixel(15, 15).0, [255, 0, 0, 255]);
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
    assert_eq!(px[3], 28);
    assert_eq!(image.get_pixel(0, 0)[3], 0);
    for (channel, expected) in px[..3]
        .iter()
        .zip([srgb(0.6063), srgb(0.1063), srgb(0.1063)])
    {
        assert!(channel.abs_diff(expected) <= 1);
    }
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
