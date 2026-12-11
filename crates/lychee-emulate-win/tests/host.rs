#![cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
mod support;
use lychee_emulate_win::{
    intl::*, ipc::*, render::RendererAdapter, scene::*, text::TextEngine, workbench::*,
};
use serde_json::json;
use std::{
    fs, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

fn font_bytes() -> Vec<u8> {
    ["msyh.ttc", "segoeui.ttf", "arial.ttf"]
        .iter()
        .find_map(|name| fs::read(Path::new(r"C:\Windows\Fonts").join(name)).ok())
        .unwrap()
}
fn run(text: &str) -> TextDrawRun {
    TextDrawRun {
        color_spans: vec![],
        before_run: 0,
        text: text.into(),
        font_key: "ui".into(),
        size: 22.,
        origin: [4., 4.],
        wrap_width: 84.,
        word_wrap: true,
        max_lines: 0,
        truncate_ellipsis: false,
        justify_h: lychee_emulate::widget::TextJustify::Left,
        line_spacing: 0.,
        color: [1.; 4],
        shadow_offset: [1., 2.],
        shadow_color: [0., 0., 0., 1.],
        outline: FontOutline::None,
        monochrome: false,
        inline_icons: Vec::new(),
        scissor_rect: [0, 0, 128, 128],
    }
}
#[test]
fn directwrite_measures_and_rasterizes_in_memory_latin_cjk_and_icons() {
    let mut engine = TextEngine::new().unwrap();
    engine.load_font("ui", &font_bytes()).unwrap();
    for text in ["Hello world, wrapping text", "中文字体测试中文字体测试"] {
        let mut r = run(text);
        let m = engine.measure_text(&r).unwrap();
        assert!(
            m.width > 0. && m.advance >= m.width && m.lines >= 2 && m.height > 30.,
            "{text}: {m:?}"
        );
        let plain = engine.rasterize(&r).unwrap();
        assert!(plain.coverage.iter().any(|&v| v > 0 && v < 255));
        let mut previous = plain.coverage.iter().filter(|&&v| v > 0).count();
        for outline in [FontOutline::Outline, FontOutline::ThickOutline] {
            r.outline = outline;
            let atlas = engine.rasterize(&r).unwrap();
            let count = atlas.stroke.unwrap().into_iter().filter(|&v| v > 0).count();
            assert!(count > previous);
            previous = count;
        }
        r.monochrome = true;
        let atlas = engine.rasterize(&r).unwrap();
        assert!(atlas.coverage.contains(&255));
        assert!(atlas.coverage.iter().all(|&v| v == 0 || v == 255));
    }
    let mut r = run("A\u{fffc}B");
    r.inline_icons.push(InlineIcon {
        uv_rect: [0., 0., 1., 1.],
        utf16_index: 1,
        size: [10., 14.],
        texture_srv_id: 9,
    });
    let width = engine.measure_text(&r).unwrap().advance;
    r.inline_icons[0].size[0] += 8.;
    assert!((engine.measure_text(&r).unwrap().advance - width - 8.).abs() < 0.01);
    let a = engine.rasterize(&r).unwrap();
    assert!(a.icons[0].1[0] > 0.);
}
// Leftmost ink and first painted row of each line, relative to the layout origin.
fn painted_lines(atlas: &lychee_emulate_win::text::GlyphAtlas) -> Vec<(i32, i32)> {
    let mut lines: Vec<(i32, i32)> = Vec::new();
    let mut new_line = true;
    for (y, row) in atlas
        .coverage
        .chunks_exact(atlas.size[0] as usize)
        .enumerate()
    {
        if let Some(x) = row.iter().position(|&v| v > 32) {
            let left = x as i32 + atlas.offset[0] as i32;
            if new_line {
                lines.push((left, y as i32 + atlas.offset[1] as i32));
            } else {
                let line = lines.last_mut().unwrap();
                line.0 = line.0.min(left);
            }
            new_line = false;
        } else {
            new_line = true;
        }
    }
    lines
}

#[test]
fn cjk_fallback_matches_the_selected_face_across_both_glyphs() {
    let mut engine = TextEngine::new().unwrap();
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
    let Ok(chinese) = fs::read(fonts.join("msyh.ttc")) else {
        return;
    };
    let addon_font = std::env::var_os("LYCHEEDEV_WOW_ROOT")
        .map(PathBuf::from)
        .and_then(|root| {
            fs::read(root.join("_retail_/Interface/AddOns/EllesmereUI/media/fonts/Expressway.TTF"))
                .ok()
        });
    let latin = addon_font.unwrap_or_else(|| fs::read(fonts.join("arial.ttf")).unwrap());
    engine.load_font("ui", &latin).unwrap();
    engine.load_font("chinese", &chinese).unwrap();
    engine.set_fallback_font(&chinese).unwrap();
    let r = run("常规");
    let fallback = engine.rasterize(&r).unwrap();
    let direct = engine
        .rasterize(&TextDrawRun {
            font_key: "chinese".into(),
            ..r.clone()
        })
        .unwrap();
    let ink = |a: &lychee_emulate_win::text::GlyphAtlas| {
        a.coverage
            .chunks_exact(a.size[0] as usize)
            .filter(|row| row.iter().any(|&x| x != 0))
            .map(<[u8]>::to_vec)
            .collect::<Vec<_>>()
    };
    assert_eq!(ink(&fallback), ink(&direct));
    let split =
        (engine.measure_text(&r).unwrap().advance / 2. - fallback.offset[0]).round() as usize;
    let bounds = [0..split, split..fallback.size[0] as usize].map(|cols| {
        let mut rows = fallback
            .coverage
            .chunks_exact(fallback.size[0] as usize)
            .enumerate()
            .filter(|(_, row)| row[cols.clone()].iter().any(|&p| p > 32))
            .map(|(i, _)| i);
        let first = rows.next().unwrap();
        (first, rows.next_back().unwrap_or(first))
    });
    assert!(
        bounds[0].0.abs_diff(bounds[1].0) <= 1 && bounds[0].1.abs_diff(bounds[1].1) <= 1,
        "{bounds:?}"
    );
}

#[test]
fn multiline_alignment_and_spacing_move_the_rasterized_lines() {
    use lychee_emulate::widget::TextJustify::{Center, Left, Right};
    let mut engine = TextEngine::new().unwrap();
    engine.load_font("ui", &font_bytes()).unwrap();
    let mut r = run("MMMMM\nMM");
    r.wrap_width = 180.;
    let widths = ["MMMMM", "MM"].map(|text| {
        engine
            .measure_text(&TextDrawRun {
                text: text.into(),
                ..r.clone()
            })
            .unwrap()
            .width
    });
    for wrap in [false, true] {
        r.word_wrap = wrap;
        r.justify_h = Left;
        r.line_spacing = 0.;
        let natural = engine.measure_text(&r).unwrap();
        let left = painted_lines(&engine.rasterize(&r).unwrap());
        assert_eq!(left.len(), 2);
        for (alignment, fraction) in [(Center, 0.5), (Right, 1.)] {
            r.justify_h = alignment;
            let lines = painted_lines(&engine.rasterize(&r).unwrap());
            assert_eq!(lines.len(), 2);
            for i in 0..2 {
                let shift = (r.wrap_width - widths[i]) * fraction;
                assert!(
                    ((lines[i].0 - left[i].0) as f32 - shift).abs() <= 1.,
                    "{lines:?}"
                );
            }
        }
        r.line_spacing = 7.;
        let spaced = engine.measure_text(&r).unwrap();
        assert!((spaced.height - natural.height - 7.).abs() < 0.01);
        let lines = painted_lines(&engine.rasterize(&r).unwrap());
        assert_eq!(lines.len(), 2);
        assert_eq!([lines[0].1, lines[1].1], [left[0].1, left[1].1 + 7]);
    }
}

#[test]
fn outlines_have_partial_coverage_outside_monochrome_ink() {
    let mut engine = TextEngine::new().unwrap();
    engine.load_font("ui", &font_bytes()).unwrap();
    let mut r = run("M");
    r.monochrome = true;
    for style in [FontOutline::Outline, FontOutline::ThickOutline] {
        r.outline = style;
        let atlas = engine.rasterize(&r).unwrap();
        let stroke = atlas.stroke.unwrap();
        assert!(
            stroke
                .iter()
                .zip(atlas.coverage)
                .any(|(&edge, ink)| ink == 0 && (1..255).contains(&edge))
        );
    }
}

#[test]
fn warp_preserves_directwrite_coverage_per_pixel() {
    use lychee_emulate_win::render::D3D11UiRenderer;
    let mut gpu = D3D11UiRenderer::new([128, 96], RendererAdapter::Warp).unwrap();
    let mut engine = TextEngine::new().unwrap();
    let bytes = font_bytes();
    engine.load_font("ui", &bytes).unwrap();
    gpu.load_font("ui", &bytes).unwrap();
    let mut r = run("中Aa");
    r.shadow_color[3] = 0.;
    let atlas = engine.rasterize(&r).unwrap();
    let x = (r.origin[0] + atlas.offset[0]).round() as usize;
    let y = (r.origin[1] + atlas.offset[1]).round() as usize;
    let width = atlas.size[0] as usize;
    assert!(atlas.coverage.iter().any(|v| (64..=192).contains(v)));
    for white in [true, false] {
        let tint = if white { 1. } else { 0. };
        r.color = [tint, tint, tint, 1.];
        gpu.render(&FrameScene {
            text: vec![r.clone()],
            clear: [0.; 4],
            ..Default::default()
        })
        .unwrap();
        let output = gpu.readback_rgba8().unwrap();
        for (i, &coverage) in atlas.coverage.iter().enumerate() {
            let offset = 4 * ((y + i / width) * 128 + x + i % width);
            if white {
                assert!(output[offset].abs_diff(coverage) <= 1, "sRGB at {i}");
            } else {
                assert_eq!(output[offset + 3], coverage, "black alpha at {i}");
            }
        }
    }
}

#[test]
fn gpu_composites_glyph_atlas_shadow_stroke_and_inline_icon() {
    use lychee_emulate_win::render::D3D11UiRenderer;
    let mut gpu = D3D11UiRenderer::new([128, 96], RendererAdapter::Warp).unwrap();
    gpu.load_font("ui", &font_bytes()).unwrap();
    gpu.upload(
        42,
        &GpuTextureUpload::Rgba8(TextureMips {
            size: [1, 1],
            levels: vec![vec![255, 0, 0, 255]],
        }),
    )
    .unwrap();
    let mut r = run("Hi\u{fffc}");
    r.inline_icons.push(InlineIcon {
        uv_rect: [0., 0., 1., 1.],
        utf16_index: 2,
        size: [12., 14.],
        texture_srv_id: 42,
    });
    r.shadow_offset = [4., 4.];
    r.shadow_color = [0., 1., 0., 1.];
    r.outline = FontOutline::Outline;
    gpu.render(&FrameScene {
        text: vec![r],
        ..Default::default()
    })
    .unwrap();
    let pixels = gpu.readback_rgba8().unwrap();
    for color in [[255, 0, 0, 255], [255; 4], [0, 255, 0, 255], [0, 0, 0, 255]] {
        assert!(
            pixels.as_chunks::<4>().0.contains(&color),
            "missing {color:?}"
        );
    }
}
#[test]
fn system_icu_formats_parses_and_searches_english_and_chinese() {
    let icu = Icu::load().unwrap();
    assert_eq!(doctor_report().unwrap().version, icu.version());
    assert!(icu.version()[0] > 0);
    assert_eq!(icu.error_name(1), "U_ILLEGAL_ARGUMENT_ERROR");
    for (locale, unit, currency, year) in [
        ("enUS", "hours", "US Dollar", "1970"),
        ("zhCN", "小时", "美元", "1970"),
    ] {
        assert_eq!(
            icu.format_number(locale, NumberStyle::Decimal, 1234.5, None)
                .unwrap(),
            "1,234.5"
        );
        let price = icu
            .format_number(locale, NumberStyle::Currency, 19.25, Some("USD"))
            .unwrap();
        assert_eq!(
            icu.parse_number(locale, NumberStyle::Currency, &price, true)
                .unwrap(),
            Some((19.25, Some("USD".into())))
        );
        assert_eq!(
            icu.parse_number(locale, NumberStyle::Integer, "5oops", false)
                .unwrap(),
            None
        );
        assert!(
            icu.currency_name(locale, "usd", CurrencyName::Long)
                .unwrap()
                .unwrap()
                .contains(currency)
        );
        let parts = [
            DurationPart {
                unit: Unit::Hour,
                value: 2.,
                fraction_digits: 0,
            },
            DurationPart {
                unit: Unit::Second,
                value: 3.125,
                fraction_digits: 3,
            },
        ];
        let duration = icu
            .format_duration_units(locale, &parts, Width::Wide, Whitespace::Keep)
            .unwrap();
        assert!(
            duration.contains(unit) && duration.contains("3.125"),
            "{duration}"
        );
        let date = icu
            .format_date_time(locale, 0., DateStyle::Full, DateStyle::None, "UTC")
            .unwrap();
        assert!(date.contains(year), "{date}");
        let name = icu.display_name("zhCN", locale).unwrap();
        assert!(
            name.contains(if locale == "enUS" {
                "Chinese"
            } else {
                "中文"
            }),
            "{name}"
        );
        let text = "😀Café: cafe 中";
        let matches = icu
            .find_matches(locale, text, "cafe", Strength::Primary)
            .unwrap();
        assert_eq!(
            matches.iter().map(|m| &text[m.clone()]).collect::<Vec<_>>(),
            ["Café", "cafe"]
        );
    }
    assert_eq!(icu.currency_fraction_digits("JPY").unwrap(), Some(0));
    assert_eq!(icu.currency_fraction_digits("XYZ").unwrap(), None);
    assert_eq!(
        icu.transliterate("中国", "Han-Latin; Latin-ASCII").unwrap(),
        "zhong guo"
    );
    assert_eq!(
        icu.transliterate("Résumé", "Latin-ASCII").unwrap(),
        "Resume"
    );
    assert!(
        icu.format_date_time("enUS", 0., DateStyle::Short, DateStyle::None, "Bad/Zone")
            .is_err()
    );
}
#[test]
fn live_directory_notifications_debounce_and_classify() {
    let dir = support::TempDir::new().unwrap();
    let sub = dir.path().join("nested");
    fs::create_dir(&sub).unwrap();
    let mut watcher = DirectoryWatcher::new(dir.path()).unwrap();
    let start = Instant::now();
    fs::write(sub.join("tex.blp"), [1, 2]).unwrap();
    assert!(watcher.poll(Duration::from_millis(35)).unwrap().is_none());
    fs::write(sub.join("more.tga"), [3, 4]).unwrap();
    let last = Instant::now();
    let b = watcher.poll(Duration::from_secs(4)).unwrap().unwrap();
    assert!(last.elapsed() >= DEBOUNCE && start.elapsed() >= DEBOUNCE);
    assert_eq!(b.kind, ReloadKind::AssetOnly, "{:?}", b.paths);
    assert_eq!(b.paths.len(), 2);
    fs::write(sub.join("code.lua"), "return 1").unwrap();
    fs::write(sub.join("tex.blp"), [3]).unwrap();
    let b = watcher.poll(Duration::from_secs(3)).unwrap().unwrap();
    assert_eq!(b.kind, ReloadKind::CodeReload);
    assert!(b.paths.iter().any(|p| p.ends_with("code.lua")));
    assert!(watcher.poll(Duration::ZERO).unwrap().is_none());
}
#[test]
fn win32_canvas_presents_and_panel_keeps_its_own_input() {
    use windows_sys::{Win32::UI::WindowsAndMessaging::*, w};
    assert_eq!(canvas_size([600, 300], 100, 144), [450, 300]);
    assert_eq!(canvas_size([40, 50], 100, 96), [0, 50]);
    let title = "Lychee P3 hidden integration window";
    let mut host = Workbench::new(title, [500, 320], 110, RendererAdapter::Warp, false).unwrap();
    assert!(host.is_open());
    assert!(host.canvas_size()[0] >= 200);
    host.draw(&FrameScene::default()).unwrap();
    host.set_panel_text("Inspector").unwrap();
    host.set_ime_caret([10, 10]);
    host.poll();
    unsafe {
        let root = FindWindowW(
            w!("LycheeEmulateWorkbench"),
            w!("Lychee P3 hidden integration window"),
        );
        let canvas = FindWindowExW(
            root,
            std::ptr::null_mut(),
            w!("LycheeEmulateWorkbench"),
            std::ptr::null(),
        );
        let panel = FindWindowExW(root, std::ptr::null_mut(), w!("EDIT"), std::ptr::null());
        assert!(!root.is_null() && !panel.is_null() && !canvas.is_null());
        SendMessageW(panel, WM_CHAR, 65, 0);
        assert!(host.poll().is_empty());
        SendMessageW(canvas, WM_CHAR, 66, 0);
        assert_eq!(host.poll(), [HostInputEvent::Char('B')]);
        SendMessageW(canvas, WM_LBUTTONDOWN, 1, (6 << 16) | 5);
        assert!(
            host.poll()
                .contains(&HostInputEvent::MouseDown(MouseButton::Left, [5, 6]))
        );
        assert_eq!(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture(),
            canvas
        );
        SendMessageW(canvas, WM_KILLFOCUS, panel as usize, 0);
        assert!(host.poll().contains(&HostInputEvent::FocusLost));
        assert_ne!(
            windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture(),
            canvas
        );
        let original_size = host.canvas_size();
        MoveWindow(root, 0, 0, 540, 330, 0);
        assert_ne!(host.canvas_size(), original_size);
        host.draw(&FrameScene::default()).unwrap();
        SendMessageW(root, WM_CLOSE, 0, 0);
        assert!(!host.is_open());
    }
}
#[test]
fn pipe_round_trip_identity_replay_conflicts_and_shutdown() {
    let sid = format!("test-{}", std::process::id());
    let mut server = PipeServer::bind(&sid).unwrap();
    assert!(PipeServer::bind(&sid).is_err());
    let owner = ProcessIdentity::get(std::process::id()).unwrap();
    assert!(
        connect(
            &sid,
            ProcessIdentity {
                creation_time: owner.creation_time + 1,
                ..owner
            }
        )
        .is_err()
    );
    // Rejecting the mismatched client closed its end. Consume that connection.
    {
        match server.accept() {
            Ok(connection) => drop(connection),
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::BrokenPipe),
        }
    }
    let worker = thread::spawn(move || -> io::Result<u64> {
        let mut journal = SessionJournal::default();
        let mut conn = server.accept()?;
        let stream = conn.stream();
        loop {
            let req: Request = read_frame(&mut *stream)?;
            let stop = req.payload == json!("shutdown");
            let reply = journal.apply(req, |body| Ok(body.clone()))?;
            write_frame(&mut *stream, &reply)?;
            if stop {
                break;
            }
        }
        conn.finish()?;
        Ok(journal.revision())
    });
    let mut client = connect(&sid, owner).unwrap();
    let mut send = |id: &str, r: u64, p: serde_json::Value| {
        write_frame(
            &mut client,
            &Request {
                request_id: id.into(),
                if_revision: Some(r),
                payload: p,
            },
        )
        .unwrap();
        read_frame::<_, Reply>(&mut client).unwrap()
    };
    let first = send("a", 0, json!({"delta":"中"}));
    assert!(matches!(first, Reply::Applied(Receipt { revision: 1, .. })));
    assert_eq!(send("a", 0, json!({"delta":"中"})), first);
    assert_eq!(send("a", 0, json!(3)), Reply::Conflict { revision: 1 });
    assert_eq!(send("b", 0, json!(2)), Reply::Conflict { revision: 1 });
    assert!(matches!(
        send("stop", 1, json!("shutdown")),
        Reply::Applied(Receipt { revision: 2, .. })
    ));
    assert_eq!(worker.join().unwrap().unwrap(), 2);
    drop(client);
    assert!(PipeServer::bind(&sid).is_ok());
}
#[test]
fn live_pipe_dacl_allows_only_the_owner_and_system() {
    use std::ptr::null_mut;
    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{Authorization::*, *},
    };
    let sid = format!("acl-{}", std::process::id());
    let _server = PipeServer::bind(&sid).unwrap();
    let client = connect(&sid, ProcessIdentity::get(std::process::id()).unwrap()).unwrap();
    unsafe {
        let mut owner = null_mut();
        let mut dacl = null_mut();
        let mut sd = null_mut();
        let status = GetSecurityInfo(
            client.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        );
        assert_eq!(status, ERROR_SUCCESS);
        assert!(!dacl.is_null());
        assert_eq!((*dacl).AceCount, 2);
        let mut found_owner = false;
        let mut found_system = false;
        for i in 0..2 {
            let mut ace = null_mut();
            assert_ne!(GetAce(dacl, i, &mut ace), 0);
            let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(ace.Header.AceType, 0);
            let sid = (&raw const ace.SidStart).cast_mut().cast();
            found_owner |= EqualSid(owner, sid) != 0;
            found_system |= IsWellKnownSid(sid, WinLocalSystemSid) != 0;
        }
        LocalFree(sd);
        assert!(found_owner && found_system);
    }
}
#[test]
fn malformed_or_oversized_frames_are_rejected() {
    for bytes in [
        vec![1, 0, 0, 0, 0xff],
        vec![1, 0, 16, 0],
        vec![2, 0, 0, 0, b'{'],
        vec![0; 4],
    ] {
        assert!(read_frame::<_, serde_json::Value>(&bytes[..]).is_err());
    }
    assert!(write_frame(io::sink(), &"x".repeat(MAX_FRAME)).is_err());
}
#[test]
fn dropping_foreground_job_ends_host_and_detached_host_survives() {
    use windows_sys::Win32::{Foundation::*, System::Threading::*};
    let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/ping.exe");
    for mode in [SpawnMode::Foreground, SpawnMode::Detached] {
        let child = spawn_host(&exe, &["-n".into(), "2".into(), "127.0.0.1".into()], mode).unwrap();
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                child.identity.pid,
            )
        };
        assert!(!handle.is_null());
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        assert_eq!(
            ProcessIdentity::get(child.identity.pid).unwrap(),
            child.identity
        );
        drop(child);
        if mode == SpawnMode::Detached {
            assert_eq!(
                unsafe { WaitForSingleObject(handle.as_raw_handle(), 50) },
                WAIT_TIMEOUT
            );
        }
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 3000) },
            WAIT_OBJECT_0
        );
        if mode == SpawnMode::Detached {
            let mut code = 1;
            assert_ne!(
                unsafe { GetExitCodeProcess(handle.as_raw_handle(), &mut code) },
                0
            );
            assert_eq!(code, 0);
        }
    }
}

#[test]
fn directwrite_truncates_single_line_with_ellipsis_and_caps_max_lines() {
    let mut engine = TextEngine::new().unwrap();
    engine.load_font("ui", &font_bytes()).unwrap();

    let long = "隐藏解锁模式菜单按钮，显示微缩地图按钮";
    let mut untruncated = run(long);
    untruncated.wrap_width = 140.;
    untruncated.word_wrap = false;
    untruncated.truncate_ellipsis = false;
    let wide_atlas = engine.rasterize(&untruncated).unwrap();

    let mut truncated = untruncated.clone();
    truncated.max_lines = 1;
    truncated.truncate_ellipsis = true;
    let clipped_atlas = engine.rasterize(&truncated).unwrap();

    assert!(
        wide_atlas.size[0] > 180,
        "untruncated string should overflow 140px: {:?}",
        wide_atlas.size
    );
    assert!(
        clipped_atlas.size[0] <= 146,
        "ellipsis-trimmed atlas must stay within wrap_width (+pad): {:?}",
        clipped_atlas.size
    );
    assert_eq!(painted_lines(&clipped_atlas).len(), 1);

    let mut multi = run("Line 1\nLine 2\nLine 3\nLine 4");
    multi.wrap_width = 180.;
    multi.word_wrap = true;
    multi.max_lines = 2;
    multi.truncate_ellipsis = true;
    let m = engine.measure_text(&multi).unwrap();
    assert_eq!(m.lines, 2);
    let capped = engine.rasterize(&multi).unwrap();
    assert_eq!(painted_lines(&capped).len(), 2);
}
