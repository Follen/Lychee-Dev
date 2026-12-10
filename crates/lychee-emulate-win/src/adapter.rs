//! Adapter bridging pure-logic `lychee_emulate` scenes/input to native D3D11/Win32 types.
use crate::scene as win_scene;

/// Convert a frozen `lychee_emulate::FrameScene` into the GPU-ready `win_scene::FrameScene`.
pub fn to_render_scene(src: &lychee_emulate::FrameScene) -> win_scene::FrameScene {
    let batches = &src.strata_batches;
    let mut out = win_scene::FrameScene {
        vertices: Vec::with_capacity(batches.iter().map(|s| s.vertices.len()).sum()),
        indices: Vec::with_capacity(batches.iter().map(|s| s.indices.len()).sum()),
        runs: Vec::with_capacity(batches.iter().map(|s| s.runs.len()).sum()),
        text: Vec::with_capacity(batches.iter().map(|s| s.text_runs.len()).sum()),
        clear: src.clear_color,
        post_process: src.post_process,
    };

    for strata in &src.strata_batches {
        let base_vertex = out.vertices.len() as u32;
        let base_index = out.indices.len() as u32;

        for v in &strata.vertices {
            let mut flags = 0u32;
            if v.flags & lychee_emulate::vertex_flags::CIRCLE_CLIP != 0 {
                flags |= win_scene::FLAG_CIRCLE_CLIP;
            }
            if v.flags & lychee_emulate::vertex_flags::COOLDOWN_SWIPE != 0 {
                flags |= win_scene::FLAG_COOLDOWN_SWIPE;
            }
            if v.flags & lychee_emulate::vertex_flags::COOLDOWN_REVERSE != 0 {
                flags |= win_scene::FLAG_COOLDOWN_REVERSE;
            }
            if v.flags & lychee_emulate::vertex_flags::MASK0_LUMINANCE != 0 {
                flags |= win_scene::FLAG_MASK_LUMINANCE;
            }
            if v.flags & lychee_emulate::vertex_flags::MASK1_LUMINANCE != 0 {
                flags |= win_scene::FLAG_MASK1_LUMINANCE;
            }
            if v.flags & lychee_emulate::vertex_flags::SNAP_PIXEL_GRID != 0 {
                flags |= win_scene::FLAG_SNAP_PIXEL_GRID;
            }
            out.vertices.push(win_scene::UiVertex {
                position: v.position,
                uv: v.tex_coords,
                color: v.color,
                local_uv: v.local_uv,
                mask_uv: [v.mask0_uv, v.mask1_uv, v.mask2_uv],
                uv_rect: v.cell_bounds,
                flags,
                desaturation: v.desat_and_progress[0],
                cooldown_progress: v.desat_and_progress[1],
                texel_snapping_bias: v.texel_snapping_bias,
            });
        }

        for &idx in &strata.indices {
            out.indices.push(base_vertex + idx);
        }

        let base_run = out.runs.len();
        for r in &strata.runs {
            out.runs.push(win_scene::DrawRun {
                index_start: base_index + r.index_start,
                index_count: r.index_count,
                blend_mode: match r.blend_mode {
                    lychee_emulate::UiBlendMode::Disable => win_scene::UiBlendMode::Disable,
                    lychee_emulate::UiBlendMode::Blend => win_scene::UiBlendMode::Blend,
                    lychee_emulate::UiBlendMode::AlphaKey => win_scene::UiBlendMode::AlphaKey,
                    lychee_emulate::UiBlendMode::Add => win_scene::UiBlendMode::Add,
                    lychee_emulate::UiBlendMode::Mod => win_scene::UiBlendMode::Mod,
                    lychee_emulate::UiBlendMode::Mod2x => win_scene::UiBlendMode::Mod2x,
                },
                scissor_rect: r.scissor_rect,
                address_mode: match r.address_mode {
                    lychee_emulate::TexAddressMode::Clamp => win_scene::TexAddressMode::Clamp,
                    lychee_emulate::TexAddressMode::TileU => win_scene::TexAddressMode::TileU,
                    lychee_emulate::TexAddressMode::TileV => win_scene::TexAddressMode::TileV,
                    lychee_emulate::TexAddressMode::TileUv => win_scene::TexAddressMode::TileUV,
                },
                texture_srv_id: r.texture_srv_id,
                mask0_srv_id: r.mask0_srv_id,
                mask1_srv_id: r.mask1_srv_id,
                mask2_srv_id: r.mask2_srv_id,
                filter_mode: r.filter_mode,
                wrap_u: r.wrap_u,
                wrap_v: r.wrap_v,
                mask_wrap: r.mask_wrap,
            });
        }

        for t in &strata.text_runs {
            out.text.push(win_scene::TextDrawRun {
                color_spans: t.color_spans.clone(),
                before_run: base_run + t.before_run.min(strata.runs.len()),
                text: t.text.clone(),
                font_key: t.font_key.clone(),
                size: t.font_height.max(1.0),
                origin: [t.rect.x.round(), t.rect.y.round()],
                wrap_width: t.rect.width.max(1.),
                word_wrap: t.word_wrap,
                justify_h: lychee_emulate::widget::TextJustify::from_wow_str(&t.justify_h),
                line_spacing: t.line_spacing,
                color: t.color,
                shadow_offset: t.shadow_offset,
                shadow_color: t.shadow_color,
                outline: match t.outline {
                    lychee_emulate::FontOutlineMode::None => win_scene::FontOutline::None,
                    lychee_emulate::FontOutlineMode::Outline => win_scene::FontOutline::Outline,
                    lychee_emulate::FontOutlineMode::ThickOutline => {
                        win_scene::FontOutline::ThickOutline
                    }
                },
                monochrome: t.monochrome,
                inline_icons: t
                    .inline_icons
                    .iter()
                    .map(|ic| win_scene::InlineIcon {
                        uv_rect: ic.uv_rect,
                        utf16_index: ic.utf16_index,
                        size: [ic.width, ic.height],
                        texture_srv_id: ic.texture_srv_id,
                    })
                    .collect(),
                scissor_rect: t.scissor_rect,
            });
        }
    }

    out
}

/// Position text vertically in its frame. DirectWrite aligns each line horizontally.
pub fn align_text_runs_with_renderer(
    src: &lychee_emulate::FrameScene,
    win_scene: &mut win_scene::FrameScene,
    renderer: &crate::render::D3D11UiRenderer,
) {
    let mut dst_idx = 0usize;
    for strata in &src.strata_batches {
        for t in &strata.text_runs {
            let Some(run) = win_scene.text.get_mut(dst_idx) else {
                return;
            };
            dst_idx += 1;
            if let Ok(m) = renderer.measure_text(run) {
                let y = if t.justify_v.eq_ignore_ascii_case("MIDDLE") {
                    t.rect.y + (t.rect.height - (m.ink_top + m.ink_bottom)) * 0.5
                } else if t.justify_v.eq_ignore_ascii_case("BOTTOM") {
                    t.rect.y + (t.rect.height - m.height)
                } else {
                    t.rect.y
                };
                run.origin[1] = y.round();
            }
        }
    }
}

/// Draw the focused EditBox selection highlight and blinking vertical caret using DirectWrite
/// measurements, and return the screen pixel `[x, y]` for Windows IME candidate positioning.
pub fn append_editbox_caret_and_selection(
    src: &lychee_emulate::FrameScene,
    win_scene: &mut win_scene::FrameScene,
    renderer: &crate::render::D3D11UiRenderer,
    show_caret: bool,
) -> Option<[i32; 2]> {
    let ov = src.focused_editbox.as_ref()?;
    let line_height = (ov.font_height * 1.25).max(12.0);
    let sample_run = |text: String| win_scene::TextDrawRun {
        color_spans: vec![],
        before_run: 0,
        text,
        font_key: ov.font_key.clone(),
        size: ov.font_height.max(1.0),
        origin: [ov.rect.x, ov.rect.y],
        wrap_width: ov.rect.width.max(1.),
        word_wrap: false,
        justify_h: lychee_emulate::widget::TextJustify::Left,
        line_spacing: 0.,
        color: ov.color,
        shadow_offset: [0.0, 0.0],
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        outline: win_scene::FontOutline::None,
        monochrome: false,
        inline_icons: Vec::new(),
        scissor_rect: ov.scissor_rect,
    };
    let measure_advance = |s: &str| -> (f32, f32) {
        if s.is_empty() {
            return (0.0, line_height);
        }
        match renderer.measure_text(&sample_run(s.to_owned())) {
            Ok(m) => (m.advance.max(m.width), m.height.max(line_height)),
            Err(_) => (
                s.chars().count() as f32 * ov.font_height * 0.55,
                line_height,
            ),
        }
    };

    let char_to_byte = |s: &str, ch: usize| -> usize {
        s.char_indices().nth(ch).map(|(b, _)| b).unwrap_or(s.len())
    };
    let total_chars = ov.text.chars().count();
    let cursor_ch = ov.cursor_char.min(total_chars);
    let cursor_byte = char_to_byte(&ov.text, cursor_ch);

    let (base_y, line_h) = if ov.multi_line {
        (ov.rect.y, line_height)
    } else {
        let (_, mh) = measure_advance(if ov.text.is_empty() { "Ag" } else { &ov.text });
        (ov.rect.y + (ov.rect.height - mh) * 0.5, mh)
    };

    let prefix_all = &ov.text[..cursor_byte];
    let (caret_line_idx, caret_line_prefix) = if ov.multi_line {
        let count = prefix_all.bytes().filter(|&b| b == b'\n').count();
        let after_nl = prefix_all.rsplit('\n').next().unwrap_or(prefix_all);
        (count, after_nl)
    } else {
        (0usize, prefix_all)
    };
    let (caret_dx, _) = measure_advance(caret_line_prefix);
    let caret_x = ov
        .caret_rect
        .map_or((ov.rect.x + caret_dx).round(), |r| r.x);
    let caret_y = ov
        .caret_rect
        .map_or((base_y + caret_line_idx as f32 * line_h).round(), |r| r.y);
    let caret_height = ov.caret_rect.map_or(line_h, |r| r.height);

    let mut push_rect = |x: f32, y: f32, w: f32, h: f32, color: [f32; 4]| {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let base = win_scene.vertices.len() as u32;
        let index_start = win_scene.indices.len() as u32;
        let pts = [
            ([x, y], [0.0, 0.0]),
            ([x + w, y], [1.0, 0.0]),
            ([x + w, y + h], [1.0, 1.0]),
            ([x, y + h], [0.0, 1.0]),
        ];
        for (position, uv) in pts {
            win_scene.vertices.push(win_scene::UiVertex {
                position,
                uv,
                color,
                local_uv: uv,
                mask_uv: [uv, uv, uv],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                flags: 0,
                desaturation: 0.0,
                cooldown_progress: 0.0,
                texel_snapping_bias: 0.3,
            });
        }
        win_scene
            .indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        win_scene.runs.push(win_scene::DrawRun {
            index_start,
            index_count: 6,
            blend_mode: win_scene::UiBlendMode::Blend,
            scissor_rect: ov.scissor_rect,
            address_mode: win_scene::TexAddressMode::Clamp,
            ..Default::default()
        });
    };

    // Draw selection highlight rectangle when a range is selected.
    if ov.highlight_start != ov.highlight_end {
        let a = ov.highlight_start.min(ov.highlight_end).min(total_chars);
        let b = ov.highlight_start.max(ov.highlight_end).min(total_chars);
        if !ov.multi_line {
            let ab = char_to_byte(&ov.text, a);
            let bb = char_to_byte(&ov.text, b);
            let (x0, _) = measure_advance(&ov.text[..ab]);
            let (x1, _) = measure_advance(&ov.text[..bb]);
            push_rect(
                (ov.rect.x + x0).round(),
                base_y.round(),
                (x1 - x0).max(2.0).round(),
                line_h.round(),
                [0.835, 0.235, 0.285, 0.34],
            );
        } else {
            let lines: Vec<&str> = ov.text.split('\n').collect();
            let mut ch_cursor = 0usize;
            for (li, line) in lines.iter().enumerate() {
                let line_chars = line.chars().count();
                let line_start = ch_cursor;
                let line_end = ch_cursor + line_chars;
                if b > line_start && a < line_end {
                    let s0 = a.saturating_sub(line_start);
                    let s1 = b.min(line_end).saturating_sub(line_start);
                    let (x0, _) = measure_advance(&line[..char_to_byte(line, s0)]);
                    let (x1, _) = measure_advance(&line[..char_to_byte(line, s1)]);
                    push_rect(
                        (ov.rect.x + x0).round(),
                        (base_y + li as f32 * line_h).round(),
                        (x1 - x0).max(2.0).round(),
                        line_h.round(),
                        [0.835, 0.235, 0.285, 0.34],
                    );
                }
                ch_cursor = line_end + 1;
            }
        }
    }

    if show_caret {
        let caret_color = [ov.color[0], ov.color[1], ov.color[2], 0.95];
        push_rect(caret_x, caret_y, 2.0, caret_height, caret_color);
    }

    Some([caret_x as i32, (caret_y + caret_height) as i32])
}

/// Convert a Win32 workbench input event into a pure-logic `lychee_emulate::HostInputEvent`.
pub fn from_win_input(ev: win_scene::HostInputEvent) -> Option<lychee_emulate::HostInputEvent> {
    use lychee_emulate::{HostInputEvent as Dst, MouseButton as DstBtn};
    use win_scene::{HostInputEvent as Src, MouseButton as SrcBtn};
    let map_btn = |b: SrcBtn| match b {
        SrcBtn::Left => DstBtn::Left,
        SrcBtn::Right => DstBtn::Right,
        SrcBtn::Middle => DstBtn::Middle,
        SrcBtn::X1 => DstBtn::Button4,
        SrcBtn::X2 => DstBtn::Button5,
    };
    let modifiers = || unsafe {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
        };
        (
            GetKeyState(i32::from(VK_SHIFT)) < 0,
            GetKeyState(i32::from(VK_CONTROL)) < 0,
            GetKeyState(i32::from(VK_MENU)) < 0,
        )
    };
    Some(match ev {
        Src::MouseMove([x, y]) => Dst::MouseMove {
            x: x as f32,
            y: y as f32,
        },
        Src::MouseDown(b, [x, y]) => Dst::MouseDown {
            button: map_btn(b),
            x: x as f32,
            y: y as f32,
        },
        Src::MouseUp(b, [x, y]) => Dst::MouseUp {
            button: map_btn(b),
            x: x as f32,
            y: y as f32,
        },
        Src::MouseWheel {
            position,
            delta: [dx, 0],
        } if dx != 0 => Dst::MouseWheelHorizontal {
            delta: dx as f32 / 120.0,
            x: position[0] as f32,
            y: position[1] as f32,
        },
        Src::MouseWheel { position, delta } => Dst::MouseWheel {
            delta: delta[1] as f32 / 120.0,
            x: position[0] as f32,
            y: position[1] as f32,
        },
        Src::KeyDown(vk) => {
            let (shift, ctrl, alt) = modifiers();
            Dst::KeyDown {
                key: vk_to_wow_key(vk),
                shift,
                ctrl,
                alt,
            }
        }
        Src::KeyUp(vk) => {
            let (shift, ctrl, alt) = modifiers();
            Dst::KeyUp {
                key: vk_to_wow_key(vk),
                shift,
                ctrl,
                alt,
            }
        }
        Src::Char(c) => {
            if c.is_control() {
                return None;
            }
            Dst::CharInput {
                text: c.to_string(),
            }
        }
        Src::ImePreedit { text, cursor } => Dst::ImePreedit { text, cursor },
        Src::ImeCommit(text) => Dst::ImeCommit { text },
        Src::ImeCancel => Dst::ImeCancel,
        Src::FocusLost => Dst::FocusLost,
        Src::Resize(_) | Src::Dpi(_) => return None,
    })
}

fn vk_to_wow_key(vk: u32) -> String {
    match vk {
        0x08 => "BACKSPACE".to_owned(),
        0x09 => "TAB".to_owned(),
        0x0D => "ENTER".to_owned(),
        0x1B => "ESCAPE".to_owned(),
        0x20 => "SPACE".to_owned(),
        0x23 => "END".to_owned(),
        0x24 => "HOME".to_owned(),
        0x25 => "LEFT".to_owned(),
        0x26 => "UP".to_owned(),
        0x27 => "RIGHT".to_owned(),
        0x28 => "DOWN".to_owned(),
        0x2E => "DELETE".to_owned(),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0xBB => "=".to_owned(),
        0xBD => "-".to_owned(),
        0xBF => "/".to_owned(),
        other => format!("VK_{other:02X}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lychee_emulate::{
        FontOutlineMode, FrameScene, SceneInlineIcon, TextDrawRun, UiBlendMode, UiRect,
    };

    #[test]
    fn physical_shortcut_keys_use_wow_binding_names() {
        for (vk, name) in [
            (0x70, "F1"),
            (0x75, "F6"),
            (0x79, "F10"),
            (0x7b, "F12"),
            (0x87, "F24"),
            (0xbd, "-"),
            (0xbb, "="),
            (0xbf, "/"),
        ] {
            assert_eq!(vk_to_wow_key(vk), name);
        }
    }

    #[test]
    fn mouse_wheel_preserves_axis_position_and_fractional_notches() {
        use lychee_emulate::HostInputEvent::{MouseWheel, MouseWheelHorizontal};
        for (delta, expected) in [
            (
                [0, -120],
                MouseWheel {
                    delta: -1.,
                    x: 5.,
                    y: -3.,
                },
            ),
            (
                [60, 0],
                MouseWheelHorizontal {
                    delta: 0.5,
                    x: 5.,
                    y: -3.,
                },
            ),
        ] {
            let event = win_scene::HostInputEvent::MouseWheel {
                position: [5, -3],
                delta,
            };
            assert_eq!(from_win_input(event), Some(expected));
        }
    }

    #[test]
    fn middle_centers_painted_button_labels() {
        use crate::render::D3D11UiRenderer;
        let mut gpu = D3D11UiRenderer::new_warp([160, 64]).unwrap();
        let font_dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
        let Ok(font) = std::fs::read(font_dir.join("msyh.ttc")) else {
            return;
        };
        gpu.load_font("cn", &font).unwrap();
        let rect = UiRect::new(8., 10., 144., 40.);
        for label in ["解锁全部插件", "关闭", "确定"] {
            let mut src = FrameScene::empty(1, 1, 160, 64, 1.);
            src.strata_batches[0].text_runs.push(TextDrawRun {
                color_spans: vec![],
                before_run: 0,
                frame_id: 1,
                rect,
                scissor_rect: [0, 0, 160, 64],
                text: label.into(),
                font_key: "cn".into(),
                font_height: 18.,
                line_spacing: 0.,
                color: [1.; 4],
                shadow_offset: [0.; 2],
                shadow_color: [0.; 4],
                outline: FontOutlineMode::None,
                monochrome: false,
                justify_h: "CENTER".into(),
                justify_v: "MIDDLE".into(),
                word_wrap: false,
                inline_icons: vec![],
            });
            let mut scene = to_render_scene(&src);
            scene.clear = [0.; 4];
            align_text_runs_with_renderer(&src, &mut scene, &gpu);
            gpu.render(&scene).unwrap();
            let pixels = gpu.readback_rgba8().unwrap();
            let mut painted = pixels
                .as_chunks::<{ 160 * 4 }>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, row)| row.as_chunks::<4>().0.iter().any(|px| px[0] > 32))
                .map(|(y, _)| y);
            let top = painted.next().unwrap();
            let bottom = painted.next_back().unwrap_or(top);
            let top_pad = top as i32 - 10;
            let bottom_pad = 49 - bottom as i32;
            assert!(
                top_pad.abs_diff(bottom_pad) <= 1,
                "{label}: ink {top}..{bottom}, padding {top_pad}/{bottom_pad}"
            );
        }
    }

    #[test]
    fn interleaves_text_and_icons_with_quads_across_strata() {
        let mut scene = FrameScene::empty(1, 1, 32, 32, 1.0);
        let rect = UiRect::new(0., 0., 32., 32.);
        let clip = [0, 0, 32, 32];
        scene.strata_batches[0].push_solid_rect(rect, [1.; 4], UiBlendMode::Blend, clip);
        let strata = &mut scene.strata_batches[1];
        for blend in [UiBlendMode::Blend, UiBlendMode::Add] {
            strata.push_solid_rect(rect, [1.; 4], blend, clip);
        }
        let text = TextDrawRun {
            color_spans: vec![],
            before_run: 1,
            frame_id: 1,
            rect,
            scissor_rect: clip,
            text: "😀\u{fffc}".into(),
            font_key: "test".into(),
            font_height: 12.,
            line_spacing: 0.,
            color: [1.; 4],
            shadow_offset: [0.; 2],
            shadow_color: [0.; 4],
            outline: FontOutlineMode::None,
            monochrome: false,
            justify_h: "LEFT".into(),
            justify_v: "TOP".into(),
            word_wrap: false,
            inline_icons: vec![SceneInlineIcon {
                uv_rect: [0., 0., 1., 1.],
                utf16_index: 2,
                width: 9.,
                height: 13.,
                texture_srv_id: 7,
            }],
        };
        strata.text_runs.push(text.clone());
        strata.text_runs.push(TextDrawRun {
            color_spans: vec![],
            before_run: usize::MAX,
            ..text
        });
        let out = to_render_scene(&scene);
        assert_eq!(out.runs.len(), 3);
        assert_eq!(out.text[0].before_run, 2);
        assert_eq!(out.text[1].before_run, 3);
        let [icon] = out.text[0].inline_icons.as_slice() else {
            panic!("missing icon")
        };
        assert_eq!(
            (icon.utf16_index, icon.size, icon.texture_srv_id),
            (2, [9., 13.], 7)
        );
    }
}
