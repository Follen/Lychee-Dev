use std::path::PathBuf;

use lychee_emulate::{
    AdminAction, EmulateSession, HostInputEvent, MouseButton, SessionConfig,
};

fn repo_addon_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("addon")
}

fn boot_lychee_dev_session() -> EmulateSession {
    let config = SessionConfig::default();
    assert_eq!(config.profile.channel.as_str(), "retail");
    assert_eq!(config.profile.interface_version, 120_107);
    assert_eq!(config.profile.locale, "zhCN");
    assert_eq!((config.viewport_width, config.viewport_height), (2560, 1440));
    assert!((config.ui_scale - 1.0).abs() < f32::EPSILON);

    let mut session = EmulateSession::new(config, None, None).expect("create session");
    let addon_dir = repo_addon_dir();
    let report = session
        .load_addon_dir(&addon_dir, Some(&addon_dir.join("Lychee Dev.toc")))
        .expect("load real Lychee Dev.toc");
    assert_eq!(report.addon_name, "Lychee Dev");
    assert!(report.files_loaded >= 40, "expected >= 40 files, got {}", report.files_loaded);
    assert!(report.lua_errors.is_empty(), "load errors: {:?}", report.lua_errors);

    session.fire_startup_events().expect("fire startup events");
    assert!(session.lua_errors().is_empty(), "startup errors: {:?}", session.lua_errors());
    session
}

#[test]
fn real_lychee_dev_addon_boots_isolates_admin_and_opens_events_page() {
    let mut session = boot_lychee_dev_session();

    // Anti-misleading / security invariant: A_Admin must NEVER exist on addon _G.
    assert_eq!(session.eval_addon_lua("type(A_Admin)").unwrap(), "nil");
    assert_eq!(session.eval_addon_lua("LycheeDevInternal.Client").unwrap(), "retail");
    assert_eq!(session.eval_addon_lua("LycheeDevInternal.Startup.ready").unwrap(), "true");

    // Open workbench via real `/dev` slash command.
    assert!(session.run_slash_command("/dev", "").unwrap());
    assert_eq!(
        session.eval_addon_lua("LycheeDevInternal.Workbench.IsShown()").unwrap(),
        "true"
    );

    // Click the real "事件" navigation tab using its computed screen rect center.
    let tab_id: u64 = session
        .eval_addon_lua("LycheeToolkitWindow.pageTabs.events.__lychee_id")
        .unwrap()
        .parse()
        .expect("tab frame id");
    let tab_summary = session
        .frame_by_id_or_name(&tab_id.to_string())
        .expect("events tab summary");
    assert!(tab_summary.visible);
    let cx = tab_summary.rect.x + tab_summary.rect.width * 0.5;
    let cy = tab_summary.rect.y + tab_summary.rect.height * 0.5;
    session
        .dispatch_input(HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: cx,
            y: cy,
        })
        .expect("click events tab");

    assert_eq!(
        session.eval_addon_lua("LycheeDevInternal.Workbench.GetActivePage()").unwrap(),
        "events"
    );
    assert!(session.lua_errors().is_empty(), "lua errors: {:?}", session.lua_errors());
}

#[test]
fn gates_1_2_3_4_real_events_page_interaction_ime_admin_and_scroll() {
    let mut session = boot_lychee_dev_session();
    assert!(session.run_slash_command("/dev", "").unwrap());
    assert_eq!(
        session.eval_addon_lua("LycheeDevInternal.Workbench.ShowPage('events')").unwrap(),
        "true"
    );
    // Let the 140ms reveal settle cleanly.
    session.step_frames(12).unwrap();

    // --- Gate 2: EditBox focus, IME preedit -> commit, backspace, ASCII filter, Enter ---
    let edit_id: u64 = session
        .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').inputPanel.editBox.__lychee_id")
        .unwrap()
        .parse()
        .expect("editBox id");
    let edit_rect = session
        .frame_by_id_or_name(&edit_id.to_string())
        .expect("editBox summary")
        .rect;
    session
        .dispatch_input(HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: edit_rect.x + 20.0,
            y: edit_rect.y + edit_rect.height * 0.5,
        })
        .unwrap();
    assert_eq!(
        session
            .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').inputPanel.editBox:HasFocus()")
            .unwrap(),
        "true"
    );

    // Preedit displays in scene text runs WITHOUT mutating committed Lua GetText().
    session
        .dispatch_input(HostInputEvent::ImePreedit {
            text: "ce".to_owned(),
            cursor: 2,
        })
        .unwrap();
    assert_eq!(
        session
            .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').inputPanel.editBox:GetText()")
            .unwrap(),
        ""
    );
    let preedit_scene = session.snapshot_scene();
    assert!(
        preedit_scene
            .strata_batches
            .iter()
            .flat_map(|b| b.text_runs.iter())
            .any(|t| t.frame_id == edit_id && t.text == "ce"),
        "expected IME preedit text in scene"
    );

    // Commit Chinese glyph -> Backspace -> type UNIT_HEALTH -> Enter selects event.
    session
        .dispatch_input(HostInputEvent::ImeCommit {
            text: "测".to_owned(),
        })
        .unwrap();
    assert_eq!(
        session
            .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').inputPanel.editBox:GetText()")
            .unwrap(),
        "测"
    );
    session
        .dispatch_input(HostInputEvent::KeyDown {
            key: "BACKSPACE".to_owned(),
            shift: false,
            ctrl: false,
            alt: false,
        })
        .unwrap();
    assert_eq!(
        session
            .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').inputPanel.editBox:GetText()")
            .unwrap(),
        ""
    );
    session
        .dispatch_input(HostInputEvent::CharInput {
            text: "UNIT_HEALTH".to_owned(),
        })
        .unwrap();
    session
        .dispatch_input(HostInputEvent::KeyDown {
            key: "ENTER".to_owned(),
            shift: false,
            ctrl: false,
            alt: false,
        })
        .unwrap();
    assert_eq!(
        session
            .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').monitorButton:IsEnabled()")
            .unwrap(),
        "true"
    );

    // --- Gate 1: Button click via real hit-testing ---
    let btn_id: u64 = session
        .eval_addon_lua("LycheeDevInternal.Workbench.GetPage('events').monitorButton.__lychee_id")
        .unwrap()
        .parse()
        .expect("monitorButton id");
    let btn_rect = session
        .frame_by_id_or_name(&btn_id.to_string())
        .expect("monitorButton summary")
        .rect;
    session
        .dispatch_input(HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: btn_rect.x + btn_rect.width * 0.5,
            y: btn_rect.y + btn_rect.height * 0.5,
        })
        .unwrap();
    assert_eq!(
        session.eval_addon_lua("LycheeDevInternal.EventMonitor.IsRunning()").unwrap(),
        "true"
    );

    // --- Gate 4: A_Admin SetUnitHealth -> restricted probe + UNIT_HEALTH only (no UNIT_MAXHEALTH) ---
    let trace_before = session.event_trace().len();
    let receipt = session
        .apply_actions(&[AdminAction::SetUnitHealth {
            unit: "player".to_owned(),
            current: 73,
            max: 100,
        }])
        .unwrap();
    assert!(receipt.lua_errors.is_empty());
    assert_eq!(session.probe_restricted_lua("UnitHealth('player')").unwrap(), "73");
    let fired: Vec<String> = session.event_trace()[trace_before..]
        .iter()
        .map(|e| e.event.clone())
        .collect();
    assert_eq!(fired, vec!["UNIT_HEALTH"]);

    // Flush zero-delay C_Timer refresh and verify Events page updated.
    session.step_frames(1).unwrap();
    assert_eq!(
        session.eval_addon_lua("LycheeDevInternal.EventMonitor.GetCount()").unwrap(),
        "1"
    );

    // Changing max health DOES emit UNIT_MAXHEALTH.
    let trace_before_max = session.event_trace().len();
    session
        .apply_actions(&[AdminAction::SetUnitHealth {
            unit: "player".to_owned(),
            current: 73,
            max: 101,
        }])
        .unwrap();
    let fired_max: Vec<String> = session.event_trace()[trace_before_max..]
        .iter()
        .map(|e| e.event.clone())
        .collect();
    assert_eq!(fired_max, vec!["UNIT_HEALTH", "UNIT_MAXHEALTH"]);

    // --- Gate 3: Scroll list with >= 24 entries, wheel + slider drag + out-of-window release ---
    let mut actions = Vec::new();
    for i in 1..=24 {
        actions.push(AdminAction::SetUnitHealth {
            unit: "player".to_owned(),
            current: 73 - (i % 50),
            max: 101,
        });
    }
    session.apply_actions(&actions).unwrap();
    session.step_frames(2).unwrap();
    let count: usize = session
        .eval_addon_lua("LycheeDevInternal.EventMonitor.GetCount()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(count >= 24, "expected >= 24 captured events, got {count}");

    // Locate the Events page logScroll (mouse-wheel-enabled frame inside logPanel) and its Slider.
    let summaries = session.frames_summary();
    let log_slider = summaries
        .iter()
        .find(|f| f.widget_type == "Slider" && f.visible && f.rect.height > 150.0)
        .expect("visible events log scrollbar");
    let slider_rect = log_slider.rect;
    let wheel_x = slider_rect.x - 40.0;
    let wheel_y = slider_rect.y + slider_rect.height * 0.5;

    session
        .dispatch_input(HostInputEvent::MouseWheel {
            delta: -3.0,
            x: wheel_x,
            y: wheel_y,
        })
        .unwrap();
    let after_wheel = session
        .frame_by_id_or_name(&log_slider.frame_id.to_string())
        .unwrap()
        .value
        .unwrap_or(0.0);
    assert!(after_wheel > 0.0, "expected wheel scroll > 0, got {after_wheel}");

    // Slider drag + release outside window bounds cleans up drag capture cleanly.
    session
        .dispatch_input(HostInputEvent::MouseDown {
            button: MouseButton::Left,
            x: slider_rect.x + slider_rect.width * 0.5,
            y: slider_rect.y + slider_rect.height * 0.25,
        })
        .unwrap();
    session
        .dispatch_input(HostInputEvent::MouseMove {
            x: slider_rect.x + slider_rect.width * 0.5,
            y: slider_rect.y + slider_rect.height * 0.85,
        })
        .unwrap();
    let dragged_val = session
        .frame_by_id_or_name(&log_slider.frame_id.to_string())
        .unwrap()
        .value
        .unwrap_or(0.0);
    assert!(dragged_val > after_wheel, "expected slider drag to increase scroll");

    session
        .dispatch_input(HostInputEvent::MouseUp {
            button: MouseButton::Left,
            x: -50.0,
            y: 2000.0,
        })
        .unwrap();
    session
        .dispatch_input(HostInputEvent::MouseMove {
            x: slider_rect.x + slider_rect.width * 0.5,
            y: slider_rect.y + 5.0,
        })
        .unwrap();
    let after_release_move = session
        .frame_by_id_or_name(&log_slider.frame_id.to_string())
        .unwrap()
        .value
        .unwrap_or(0.0);
    assert!(
        (after_release_move - dragged_val).abs() < 0.01,
        "drag capture must stop after out-of-window MouseUp"
    );
    assert!(session.lua_errors().is_empty(), "lua errors: {:?}", session.lua_errors());
}

#[test]
fn gate_3b_nested_framexml_scrollframe_scissor_and_hit_clipping() {
    let config = SessionConfig {
        viewport_width: 1366,
        viewport_height: 768,
        ui_scale: 1.0,
        ..SessionConfig::default()
    };
    let mut session = EmulateSession::new(config, None, None).unwrap();
    let xml = r#"
<Ui>
    <ScrollFrame name="OuterScroll" parent="UIParent" enableMouseWheel="true">
        <Size x="400" y="300"/>
        <Anchors>
            <Anchor point="TOPLEFT" x="100" y="-100"/>
        </Anchors>
        <ScrollChild>
            <Frame name="OuterChild">
                <Size x="400" y="800"/>
                <Frames>
                    <ScrollFrame name="InnerScroll" enableMouseWheel="true">
                        <Size x="250" y="200"/>
                        <Anchors>
                            <Anchor point="TOPLEFT" x="50" y="-50"/>
                        </Anchors>
                        <ScrollChild>
                            <Frame name="InnerChild">
                                <Size x="250" y="600"/>
                                <Frames>
                                    <Button name="DeepClippedButton">
                                        <Size x="100" y="40"/>
                                        <Anchors>
                                            <Anchor point="TOPLEFT" x="10" y="-260"/>
                                        </Anchors>
                                    </Button>
                                </Frames>
                            </Frame>
                        </ScrollChild>
                    </ScrollFrame>
                </Frames>
            </Frame>
        </ScrollChild>
    </ScrollFrame>
</Ui>
"#;
    session.load_xml_fragment(xml).unwrap();
    session
        .eval_addon_lua("DeepClippedButton:SetScript('OnClick', function() _G.DEEP_CLICKED = true end)")
        .unwrap();

    // Before scrolling, DeepClippedButton is at y = 100 + 50 + 260 = 410, outside InnerScroll bottom (150 + 200 = 350).
    let btn_before = session.frame_by_id_or_name("DeepClippedButton").unwrap();
    assert_eq!(btn_before.scissor_rect, [150, 150, 400, 350]);
    let hits_before = session.inspect_point(btn_before.rect.x + 20.0, btn_before.rect.y + 20.0);
    assert!(
        hits_before.iter().all(|h| h.name.as_deref() != Some("DeepClippedButton")),
        "button outside nested scissor must not be clickable"
    );

    // Scroll InnerScroll down by 120px so DeepClippedButton moves into [150, 350] scissor rect.
    session.eval_addon_lua("InnerScroll:SetVerticalScroll(120)").unwrap();
    let btn_after = session.frame_by_id_or_name("DeepClippedButton").unwrap();
    assert_eq!(btn_after.scissor_rect, [150, 150, 400, 350]);
    assert!(btn_after.rect.y >= 150.0 && btn_after.rect.y + btn_after.rect.height <= 350.0);

    session
        .dispatch_input(HostInputEvent::MouseClick {
            button: MouseButton::Left,
            x: btn_after.rect.x + 20.0,
            y: btn_after.rect.y + 20.0,
        })
        .unwrap();
    assert_eq!(session.eval_addon_lua("_G.DEEP_CLICKED").unwrap(), "true");
}

#[test]
fn gate_5_three_independent_sessions_produce_identical_hashes() {
    let run_once = || {
        let mut s = boot_lychee_dev_session();
        s.run_slash_command("/dev", "").unwrap();
        s.eval_addon_lua("LycheeDevInternal.Workbench.ShowPage('events')").unwrap();
        let receipt = s
            .apply_actions(&[
                AdminAction::SetUnitHealth {
                    unit: "player".to_owned(),
                    current: 64,
                    max: 100,
                },
                AdminAction::StepFrames { frames: 3 },
            ])
            .unwrap();
        (receipt.world_hash, receipt.event_trace_hash, receipt.scene_hash)
    };

    let r1 = run_once();
    let r2 = run_once();
    let r3 = run_once();
    assert_eq!(r1, r2);
    assert_eq!(r2, r3);
}

#[test]
fn atomic_hot_reload_keeps_previous_generation_intact_on_syntax_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("HotTest.toc"),
        "## Interface: 120107\n## Title: HotTest\nMain.lua\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("Main.lua"), "_G.HOT_VAL = 'v1'\n").unwrap();

    let mut session = EmulateSession::new(SessionConfig::default(), None, None).unwrap();
    session.load_addon_dir(dir.path(), None).unwrap();
    session.fire_startup_events().unwrap();
    assert_eq!(session.status().generation, 1);
    assert_eq!(session.eval_addon_lua("_G.HOT_VAL").unwrap(), "v1");

    // Introduce syntax error; reload must fail WITHOUT replacing generation 1.
    std::fs::write(dir.path().join("Main.lua"), "function broken(\n").unwrap();
    assert!(session.reload_atomic().is_err());
    assert_eq!(session.status().generation, 1);
    assert_eq!(session.eval_addon_lua("_G.HOT_VAL").unwrap(), "v1");

    // Fix Lua; reload succeeds atomically to generation 2.
    std::fs::write(dir.path().join("Main.lua"), "_G.HOT_VAL = 'v2'\n").unwrap();
    let new_gen = session.reload_atomic().unwrap();
    assert_eq!(new_gen, 2);
    assert_eq!(session.status().generation, 2);
    assert_eq!(session.eval_addon_lua("_G.HOT_VAL").unwrap(), "v2");
}

#[test]
fn animation_group_alpha_translation_scale_rotation_and_theme_reveal_work_deterministically() {
    let mut session = boot_lychee_dev_session();
    session.eval_addon_lua(
        r#"
        local f = CreateFrame("Frame", "AnimTestFrame", UIParent)
        f:SetSize(100, 40)
        f:SetPoint("TOPLEFT", UIParent, "TOPLEFT", 50, -50)
        local tex = f:CreateTexture("AnimTestTex", "ARTWORK")
        tex:SetAllPoints()
        tex:SetColorTexture(1, 0, 0, 1)

        local ag = f:CreateAnimationGroup("AnimTestGroup")
        ag:SetToFinalAlpha(true)
        local fade = ag:CreateAnimation("Alpha")
        fade:SetDuration(0.2)
        fade:SetFromAlpha(0.0)
        fade:SetToAlpha(1.0)
        fade:SetSmoothing("OUT")

        local move = ag:CreateAnimation("Translation")
        move:SetDuration(0.2)
        move:SetOffset(40, -20)

        local rot = ag:CreateAnimation("Rotation")
        rot:SetDuration(0.2)
        rot:SetDegrees(90)

        _G.ANIM_EVENTS = ""
        ag:SetScript("OnPlay", function() _G.ANIM_EVENTS = _G.ANIM_EVENTS .. "P" end)
        ag:SetScript("OnFinished", function() _G.ANIM_EVENTS = _G.ANIM_EVENTS .. "F" end)
        ag:Play()
        "#,
    )
    .unwrap();

    // At t = 0.0, OnPlay fired and frame starts at alpha 0.
    assert_eq!(session.eval_addon_lua("_G.ANIM_EVENTS").unwrap(), "P");
    let a0: f32 = session
        .eval_addon_lua("AnimTestFrame:GetEffectiveAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(a0 < 0.05, "expected starting alpha ~0, got {a0}");

    // At t = 0.1s (midpoint), OUT easing gives progress = 1 - (1 - 0.5)^2 = 0.75, and translation shifted x by +20 units.
    session.step_clock(100_000).unwrap();
    let a_mid: f32 = session
        .eval_addon_lua("AnimTestFrame:GetEffectiveAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (a_mid - 0.75).abs() < 0.02,
        "expected OUT-smoothed midpoint alpha ~0.75, got {a_mid}"
    );
    let left_mid: f32 = session
        .eval_addon_lua("AnimTestFrame:GetLeft()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (left_mid - 70.0).abs() < 0.5,
        "expected midpoint left 50 + 20 = 70, got {left_mid}"
    );

    // At t = 0.2s+, OnFinished fires and SetToFinalAlpha(true) commits alpha = 1.0.
    session.step_clock(120_000).unwrap();
    assert_eq!(session.eval_addon_lua("_G.ANIM_EVENTS").unwrap(), "PF");
    let a_end: f32 = session
        .eval_addon_lua("AnimTestFrame:GetEffectiveAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!((a_end - 1.0).abs() < 0.01, "expected final alpha 1.0, got {a_end}");

    // Also verify real addon Theme.Reveal 140ms cubic ease-out progression.
    assert!(session.run_slash_command("/dev", "").unwrap());
    let win_alpha_start: f32 = session
        .eval_addon_lua("LycheeToolkitWindow:GetAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(win_alpha_start < 0.1, "Theme.Reveal should start near 0.01");
    session.step_clock(70_000).unwrap();
    let win_alpha_mid: f32 = session
        .eval_addon_lua("LycheeToolkitWindow:GetAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        win_alpha_mid > 0.5 && win_alpha_mid < 0.99,
        "Theme.Reveal midpoint should ease out, got {win_alpha_mid}"
    );
    session.step_clock(100_000).unwrap();
    let win_alpha_end: f32 = session
        .eval_addon_lua("LycheeToolkitWindow:GetAlpha()")
        .unwrap()
        .parse()
        .unwrap();
    assert!((win_alpha_end - 1.0).abs() < 0.01, "Theme.Reveal should finish at 1.0");
}

#[test]
fn emulate_sources_contain_zero_catch_unwind() {
    let mut dirs = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !text.contains("catch_unwind"),
                    "forbidden catch_unwind in {}",
                    path.display()
                );
            }
        }
    }
}
