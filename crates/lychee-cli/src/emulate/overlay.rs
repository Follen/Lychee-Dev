use lychee_emulate::{HitRegion, widget::TextJustify};
use lychee_emulate_win::{
    render::D3D11UiRenderer,
    scene::{DrawRun, FontOutline, FrameScene, TextDrawRun, UiVertex},
    workbench::Workbench,
};

pub(super) const FONT: &str = "lychee-workbench-overlay";
const PANEL: [f32; 4] = [0.012, 0.022, 0.032, 0.94];
const CYAN: [f32; 4] = [0.05, 0.88, 1., 1.];

fn quad(scene: &mut FrameScene, canvas: [u32; 2], rect: [f32; 4], color: [f32; 4]) {
    let [l, t, r, b] = rect.map(f32::round);
    let base = scene.vertices.len() as u32;
    let start = scene.indices.len() as u32;
    for position in [[l, t], [r, t], [r, b], [l, b]] {
        scene.vertices.push(UiVertex {
            position,
            color,
            ..Default::default()
        });
    }
    scene
        .indices
        .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    scene.runs.push(DrawRun {
        index_start: start,
        index_count: 6,
        scissor_rect: [0, 0, canvas[0] as i32, canvas[1] as i32],
        ..Default::default()
    });
}

fn label(text: String, size: f32, width: f32) -> TextDrawRun {
    TextDrawRun {
        before_run: 0,
        text,
        font_key: FONT.into(),
        size,
        origin: [0.; 2],
        wrap_width: width.max(1.),
        word_wrap: false,
        max_lines: 0,
        truncate_ellipsis: false,
        justify_h: TextJustify::Left,
        line_spacing: 1.,
        color_spans: Vec::new(),
        color: [1.; 4],
        shadow_offset: [0.; 2],
        shadow_color: [0.; 4],
        outline: FontOutline::None,
        monochrome: false,
        inline_icons: Vec::new(),
        scissor_rect: [0; 4],
    }
}

pub(super) fn append_reload_banner(scene: &mut FrameScene, canvas: [u32; 2], message: &str) {
    let [w, h] = canvas.map(|n| n as f32);
    let (width, height) = (w.min(232.), h.min(54.));
    let (x, y) = (((w - width) / 2.).round(), ((h - height) / 2.).round());
    quad(scene, canvas, [x, y, x + width, y + height], PANEL);
    quad(scene, canvas, [x, y, x + width, y + 2.], CYAN);
    let mut run = label(message.into(), 18., width);
    run.before_run = scene.runs.len();
    run.origin = [x, (y + (height - 24.) / 2.).round()];
    run.justify_h = TextJustify::Center;
    run.scissor_rect = [x as i32, y as i32, (x + width) as i32, (y + height) as i32];
    scene.text.push(run);
}

pub(super) fn with_reload_banner<T>(
    wb: &mut Workbench,
    title: &str,
    last_scene: &FrameScene,
    reload: impl FnOnce() -> T,
) -> T {
    wb.set_title(&format!("{title} [Reloading...]"));
    let mut visible = last_scene.clone();
    append_reload_banner(&mut visible, wb.canvas_size(), "Reloading UI...");
    let _ = wb.draw(&visible);
    let result = reload();
    wb.set_title(title);
    result
}

pub(super) fn append_fstack_overlay(
    scene: &mut FrameScene,
    canvas: [u32; 2],
    cursor: [f32; 2],
    hits: &[HitRegion],
    renderer: &mut D3D11UiRenderer,
) {
    if let Some(top) = hits.first() {
        let rect = top.rect;
        let (l, t, r, b) = (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height);
        for edge in [
            [l, t, r, (t + 2.).min(b)],
            [l, (b - 2.).max(t), r, b],
            [l, t, (l + 2.).min(r), b],
            [(r - 2.).max(l), t, r, b],
        ] {
            quad(scene, canvas, edge, CYAN);
        }
    }
    let strata = [
        "WORLD",
        "BACKGROUND",
        "LOW",
        "MEDIUM",
        "HIGH",
        "DIALOG",
        "FULLSCREEN",
        "FULLSCREEN_DIALOG",
        "TOOLTIP",
    ];
    let text = if hits.is_empty() {
        "No frames".into()
    } else {
        hits.iter()
            .take(12)
            .map(|hit| {
                format!(
                    "{}:{} {} ({}) {:.0}x{:.0} a={:.2}",
                    strata.get(hit.strata as usize).unwrap_or(&"?"),
                    hit.frame_level,
                    hit.name
                        .clone()
                        .unwrap_or_else(|| format!("anon#{}", hit.frame_id)),
                    hit.widget_type,
                    hit.rect.width,
                    hit.rect.height,
                    hit.alpha
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let [w, h] = canvas.map(|n| n as f32);
    let mut run = label(text, 14., w);
    let metrics = renderer.measure_text(&run).ok();
    let width = metrics
        .as_ref()
        .map_or(400., |m| m.width.ceil() + 16.)
        .min(w);
    let height = metrics
        .map_or(24. + 17. * hits.len().min(12) as f32, |m| {
            m.height.ceil() + 12.
        })
        .min(h);
    fn near(point: f32, size: f32, limit: f32) -> f32 {
        let offset = if point + 16. + size <= limit {
            point + 16.
        } else {
            point - 16. - size
        };
        offset.clamp(0., (limit - size).max(0.)).round()
    }
    let (x, y) = (near(cursor[0], width, w), near(cursor[1], height, h));
    quad(scene, canvas, [x, y, x + width, y + height], PANEL);
    run.before_run = scene.runs.len();
    run.origin = [x + 8., y + 6.];
    run.scissor_rect = [x as i32, y as i32, (x + width) as i32, (y + height) as i32];
    scene.text.push(run);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warp_draws_frame_outline_hud_and_centered_reload_text() {
        let size = [640, 360];
        let mut renderer = D3D11UiRenderer::new_warp(size).unwrap();
        let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
        renderer
            .load_font(FONT, &std::fs::read(fonts.join("segoeui.ttf")).unwrap())
            .unwrap();
        let hit = HitRegion {
            frame_id: 9,
            name: None,
            widget_type: "Button".into(),
            rect: lychee_emulate::UiRect::new(0., 0., 640., 360.),
            scissor_rect: [0, 0, 640, 360],
            strata: 3,
            frame_level: 2,
            creation_seq: 1,
            mouse_enabled: true,
            mouse_wheel_enabled: false,
            alpha: 0.75,
        };
        let mut scene = FrameScene::default();
        append_fstack_overlay(&mut scene, size, [639., 359.], &[hit], &mut renderer);
        let label = &scene.text[0];
        assert!(
            label
                .text
                .contains("MEDIUM:2 anon#9 (Button) 640x360 a=0.75")
        );
        let [left, top, right, bottom] = label.scissor_rect;
        assert!(left >= 0 && top >= 0 && right <= 624 && bottom <= 344);
        renderer.render(&scene).unwrap();
        let image = renderer.readback_rgba8().unwrap();
        let pixel = |x: usize, y: usize| &image[(y * 640 + x) * 4..][..3];
        assert!(pixel(320, 0)[1] > 190 && pixel(320, 1)[2] > 190);
        assert_eq!(pixel(320, 2), [0, 0, 0]);
        let has_text = |pixels: &[u8], rect: [i32; 4]| {
            let [l, t, r, b] = rect;
            (t..b).any(|y| {
                (l..r).any(|x| {
                    let i = ((y * 640 + x) * 4) as usize;
                    pixels[i..i + 3].iter().all(|c| *c > 190)
                })
            })
        };
        assert!(has_text(&image, label.scissor_rect));
        append_reload_banner(&mut scene, size, "Reloading UI...");
        renderer.render(&scene).unwrap();
        assert!(has_text(
            &renderer.readback_rgba8().unwrap(),
            [204, 153, 436, 207]
        ));
    }
}
