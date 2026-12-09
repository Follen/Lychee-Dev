//! Adapter bridging pure-logic `lychee_emulate` scenes/input to native D3D11/Win32 types.
use crate::scene as win_scene;

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).max(0.0).powf(2.4)
    }
}

/// Convert a frozen `lychee_emulate::FrameScene` into the GPU-ready `win_scene::FrameScene`.
pub fn to_render_scene(src: &lychee_emulate::FrameScene) -> win_scene::FrameScene {
    let mut out = win_scene::FrameScene {
        clear: [
            srgb_to_linear(src.clear_color[0]),
            srgb_to_linear(src.clear_color[1]),
            srgb_to_linear(src.clear_color[2]),
            src.clear_color[3],
        ],
        ..Default::default()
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
            out.vertices.push(win_scene::UiVertex {
                position: v.position,
                uv: v.tex_coords,
                color: v.color,
                local_uv: v.local_uv,
                mask_uv: [v.mask0_uv, v.mask1_uv],
                uv_rect: v.cell_bounds,
                flags,
                desaturation: v.desat_and_progress[0],
                cooldown_progress: v.desat_and_progress[1],
            });
        }

        for &idx in &strata.indices {
            out.indices.push(base_vertex + idx);
        }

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
            });
        }

        let after_strata_run = out.runs.len();
        for t in &strata.text_runs {
            let wrap_width = if t.word_wrap {
                t.rect.width.max(1.0)
            } else {
                t.rect.width.max(4096.0)
            };
            out.text.push(win_scene::TextDrawRun {
                before_run: after_strata_run,
                text: t.text.clone(),
                font_key: t.font_key.clone(),
                size: t.font_height.max(1.0),
                origin: [t.rect.x, t.rect.y],
                wrap_width,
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
                inline_icons: Vec::new(),
                scissor_rect: t.scissor_rect,
            });
        }
    }

    out
}

/// Align `TextDrawRun` origins inside their WoW layout boxes using real DirectWrite metrics
/// (`justify_h`: `LEFT`/`CENTER`/`RIGHT`, `justify_v`: `TOP`/`MIDDLE`/`BOTTOM`).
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
                let x = if t.justify_h.eq_ignore_ascii_case("CENTER") {
                    t.rect.x + (t.rect.width - m.width) * 0.5
                } else if t.justify_h.eq_ignore_ascii_case("RIGHT") {
                    t.rect.x + (t.rect.width - m.width)
                } else {
                    t.rect.x
                };
                let y = if t.justify_v.eq_ignore_ascii_case("MIDDLE") {
                    t.rect.y + (t.rect.height - m.height) * 0.5
                } else if t.justify_v.eq_ignore_ascii_case("BOTTOM") {
                    t.rect.y + (t.rect.height - m.height)
                } else {
                    t.rect.y
                };
                run.origin = [x.round(), y.round()];
                if !t.word_wrap {
                    run.wrap_width = m.width.max(t.rect.width).max(1.0) + 4.0;
                }
            }
        }
    }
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
        Src::MouseWheel { position, delta } => Dst::MouseWheel {
            delta: delta[1] as f32 / 120.0,
            x: position[0] as f32,
            y: position[1] as f32,
        },
        Src::KeyDown(vk) => Dst::KeyDown {
            key: vk_to_wow_key(vk),
            shift: false,
            ctrl: false,
            alt: false,
        },
        Src::KeyUp(vk) => Dst::KeyUp {
            key: vk_to_wow_key(vk),
            shift: false,
            ctrl: false,
            alt: false,
        },
        Src::Char(c) => {
            if c.is_control() {
                return None;
            }
            Dst::CharInput {
                text: c.to_string(),
            }
        }
        Src::ImePreedit(text) => {
            let cursor = text.chars().count();
            Dst::ImePreedit { text, cursor }
        }
        Src::ImeCommit(text) => Dst::ImeCommit { text },
        Src::ImeCancel => Dst::ImeCancel,
        Src::FocusLost => Dst::FocusLost,
        Src::Resize(_) | Src::Dpi(_) => return None,
    })
}

fn vk_to_wow_key(vk: u32) -> String {
    match vk {
        0x08 => "BACKSPACE".to_owned(),
        0x0D => "ENTER".to_owned(),
        0x1B => "ESCAPE".to_owned(),
        0x25 => "LEFT".to_owned(),
        0x26 => "UP".to_owned(),
        0x27 => "RIGHT".to_owned(),
        0x28 => "DOWN".to_owned(),
        0x2E => "DELETE".to_owned(),
        other => format!("VK_{other:02X}"),
    }
}
