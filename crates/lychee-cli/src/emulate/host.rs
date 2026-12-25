use super::*;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionDescriptor {
    session_id: String,
    pid: u32,
    creation_time: u64,
    pipe_name: String,
    headed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HostLaunchSpec {
    #[serde(default)]
    wtf: wtf::WtfImport,
    #[serde(default)]
    fstack: bool,
    #[serde(default)]
    saved_vars_dir: Option<PathBuf>,
    #[serde(default)]
    audio: bool,
    #[serde(default)]
    scenario: ScenarioChoice,
    #[serde(default)]
    blizzard_ui: BlizzardUi,
    session_id: String,
    addons: Vec<PathBuf>,
    toc: Option<PathBuf>,
    channel: String,
    viewport: String,
    ui_scale: f32,
    locale: String,
    adapter: AdapterChoice,
    headed: bool,
    watch: bool,
    seed: u32,
    #[serde(default)]
    initial_actions: Vec<AdminAction>,
    #[serde(default)]
    startup_actions: Vec<AdminAction>,
}

fn validate_session_id(sid: &str) -> Result<()> {
    if sid.is_empty()
        || sid.len() > 128
        || !sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(CliError::args(format!(
            "invalid --session `{sid}`: use 1..=128 ASCII alphanumeric, `-`, or `_` characters"
        )));
    }
    Ok(())
}

fn session_state_path(sid: &str) -> Result<PathBuf> {
    validate_session_id(sid)?;
    Ok(default_emulate_state_dir()?.join(format!("{sid}.json")))
}

fn load_descriptor(sid: &str) -> Result<SessionDescriptor> {
    let path = session_state_path(sid)?;
    let bytes = fs::read(&path).map_err(|e| {
        path_io_error(
            "--session",
            &path,
            e,
            "Run `lycheedev emulate start --addon <dir>` first.",
        )
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|e| CliError::protocol(format!("corrupt session descriptor: {e}")))
}

pub(super) fn start(input: StartInput) -> Result<StartOutput> {
    use lychee_emulate_win::ipc::{self, SpawnMode, spawn_host};

    if input.headed && !cfg!(feature = "emulate-gui") {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "headed window requires the `emulate-gui` feature",
        ));
    }
    let _ = parse_viewport(&input.display.viewport)?;
    resolve_channel(&input.channel).map_err(|e| CliError::args(e.to_string()))?;
    let saved_vars_dir = input
        .saved_vars
        .as_deref()
        .map(lychee_emulate::saved_vars::SavedVariables::validate_dir)
        .transpose()?;

    input.wtf.resolve(saved_vars_dir.as_deref())?;

    let session_id = match input.session {
        Some(sid) => {
            validate_session_id(&sid)?;
            sid
        }
        None => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("emu-{:x}-{}", std::process::id(), nanos & 0xFFFF_FFFF)
        }
    };

    let plan = parse_action_plan(input.actions_json.as_deref(), input.actions_file.as_deref())?;
    let state_dir = default_emulate_state_dir()?;
    fs::create_dir_all(&state_dir)?;
    let launch_path = state_dir.join(format!("{session_id}.launch.json"));
    let launch = HostLaunchSpec {
        wtf: input.wtf,
        fstack: input.fstack,
        saved_vars_dir,
        audio: input.audio,
        scenario: input.scenario,
        blizzard_ui: input.blizzard_ui,
        session_id: session_id.clone(),
        addons: input.addons,
        toc: input.toc,
        channel: input.channel,
        viewport: input.display.viewport,
        ui_scale: input.display.ui_scale,
        locale: input.display.locale,
        adapter: input.adapter.unwrap_or(if input.headed {
            AdapterChoice::Auto
        } else {
            AdapterChoice::Warp
        }),
        headed: input.headed,
        watch: input.watch,
        seed: input.seed,
        initial_actions: plan.initial,
        startup_actions: plan.actions,
    };
    write_atomic(
        &launch_path,
        &serde_json::to_vec(&launch)
            .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?,
    )?;

    let exe = std::env::current_exe()?;
    let args = vec![
        OsString::from("__emulate-host-serve"),
        launch_path.as_os_str().to_os_string(),
    ];
    let spawned = spawn_host(&exe, &args, SpawnMode::Detached)
        .map_err(|e| CliError::new(ExitCode::CapabilityOrEnv, format!("spawn host failed: {e}")))?;

    let pipe_name = format!(r"\\.\pipe\lycheedev-emulate-{session_id}");
    let desc = SessionDescriptor {
        session_id: session_id.clone(),
        pid: spawned.identity.pid,
        creation_time: spawned.identity.creation_time,
        pipe_name: pipe_name.clone(),
        headed: input.headed,
    };
    let desc_path = session_state_path(&session_id)?;
    write_atomic(
        &desc_path,
        &serde_json::to_vec_pretty(&desc)
            .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?,
    )?;

    // A bound channel loads the full FrameXML tree before serving requests.
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut last_err = String::from("timed out waiting for emulate host pipe");
    let status: SessionStatus = loop {
        match ipc::connect(&session_id, spawned.identity) {
            Ok(mut stream) => {
                let req = ipc::Request {
                    request_id: format!("__handshake_{session_id}"),
                    if_revision: None,
                    payload: json!({ "cmd": "inspect", "kind": "status" }),
                };
                if let Err(e) = ipc::write_frame(&mut stream, &req) {
                    last_err = e.to_string();
                } else {
                    match ipc::read_frame::<_, Value>(&mut stream) {
                        Ok(resp) => {
                            if let Some(err) = resp.get("error").and_then(Value::as_str) {
                                return Err(CliError::new(
                                    ExitCode::ExternalOrBusinessFailure,
                                    err.to_owned(),
                                ));
                            }
                            if let Some(st) = resp.get("data") {
                                break serde_json::from_value(st.clone()).map_err(|e| {
                                    CliError::protocol(format!("invalid status payload: {e}"))
                                })?;
                            }
                        }
                        Err(e) => last_err = e.to_string(),
                    }
                }
            }
            Err(e) => last_err = e.to_string(),
        }
        if let Some(exit) = spawned.try_wait()? {
            let _ = fs::remove_file(&desc_path);
            let _ = fs::remove_file(&launch_path);
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                format!("emulate host exited during startup ({exit})"),
            ));
        }
        if Instant::now() >= deadline {
            spawned.terminate()?;
            let _ = fs::remove_file(&desc_path);
            let _ = fs::remove_file(&launch_path);
            return Err(CliError::new(ExitCode::Pending, last_err));
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    Ok(StartOutput {
        evidence_kind: EvidenceKind::Emulated,
        session_id,
        pid: spawned.identity.pid,
        creation_time: spawned.identity.creation_time,
        pipe_name,
        headed: input.headed,
        status,
    })
}

fn send_pipe_request(
    desc: &SessionDescriptor,
    req: &lychee_emulate_win::ipc::Request,
) -> Result<Value> {
    use lychee_emulate_win::ipc::{self, ProcessIdentity};

    let identity = ProcessIdentity {
        pid: desc.pid,
        creation_time: desc.creation_time,
    };
    let mut stream = ipc::connect(&desc.session_id, identity).map_err(|e| {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("cannot connect to session `{}`: {e}", desc.session_id),
        )
        .with_hint("Verify the session is running or restart with `lycheedev emulate start`.")
    })?;
    ipc::write_frame(&mut stream, req).map_err(|e| CliError::protocol(e.to_string()))?;
    ipc::read_frame(&mut stream).map_err(|e| CliError::protocol(e.to_string()))
}

pub(super) fn apply(input: ApplyInput) -> Result<ApplyOutput> {
    use lychee_emulate_win::ipc::{Reply, Request};

    if input.request_id.trim().is_empty() {
        return Err(CliError::args("--request-id must not be empty"));
    }
    let desc = load_descriptor(&input.session)?;
    let plan = parse_action_plan(input.actions_json.as_deref(), input.actions_file.as_deref())?;
    if !plan.initial.is_empty() {
        return Err(CliError::args(
            "`initial` actions run before addon load during `emulate run` or `emulate start`; pass runtime actions under `actions` or as a JSON array to `emulate apply`",
        ));
    }
    let actions = plan.actions;
    let payload = json!({
        "cmd": "apply",
        "actions": actions,
        "slash": input.slash,
        "slash_args": input.slash_args,
        "eval": input.eval,
        "reload": input.reload,
    });
    let req = Request {
        request_id: input.request_id.clone(),
        if_revision: input.if_revision,
        payload,
    };
    let resp = send_pipe_request(&desc, &req)?;
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        return Err(CliError::new(
            ExitCode::ExternalOrBusinessFailure,
            err.to_owned(),
        ));
    }
    let reply: Reply = serde_json::from_value(
        resp.get("reply")
            .cloned()
            .ok_or_else(|| CliError::protocol("missing reply in pipe response"))?,
    )
    .map_err(|e| CliError::protocol(format!("invalid reply payload: {e}")))?;

    match reply {
        Reply::Conflict { revision } => Err(CliError::new(
            ExitCode::InvalidInputOrProtocol,
            format!(
                "revision or idempotency conflict for request `{}` (current revision: {revision})",
                input.request_id
            ),
        )
        .with_hint(format!(
            "Retry with --if-revision {revision} and a fresh --request-id."
        ))),
        Reply::Applied(journal_receipt) => {
            if let Some(err) = journal_receipt
                .result
                .get("eval_error")
                .and_then(Value::as_str)
            {
                return Err(CliError::new(
                    ExitCode::ExternalOrBusinessFailure,
                    format!(
                        "{err} (recorded at revision {} for idempotent request `{}`)",
                        journal_receipt.revision, journal_receipt.request_id
                    ),
                ));
            }
            let receipt: ApplyReceipt = serde_json::from_value(
                journal_receipt
                    .result
                    .get("receipt")
                    .cloned()
                    .ok_or_else(|| CliError::protocol("missing apply receipt"))?,
            )
            .map_err(|e| CliError::protocol(format!("invalid apply receipt: {e}")))?;
            let eval_result = journal_receipt
                .result
                .get("eval_result")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            Ok(ApplyOutput {
                evidence_kind: EvidenceKind::Emulated,
                session_id: input.session,
                request_id: journal_receipt.request_id,
                journal_revision: journal_receipt.revision,
                receipt,
                eval_result,
            })
        }
    }
}

pub(super) fn stop(input: StopInput) -> Result<StopOutput> {
    use lychee_emulate_win::ipc::Request;

    let desc_path = session_state_path(&input.session)?;
    let desc = match load_descriptor(&input.session) {
        Ok(d) => d,
        Err(e) => {
            if input.force {
                let _ = fs::remove_file(&desc_path);
                return Ok(StopOutput {
                    evidence_kind: EvidenceKind::Emulated,
                    session_id: input.session,
                    stopped: false,
                    pid: 0,
                });
            }
            return Err(e);
        }
    };
    let req = Request {
        request_id: "__shutdown".to_owned(),
        if_revision: None,
        payload: json!({ "cmd": "shutdown" }),
    };
    let stopped = match send_pipe_request(&desc, &req) {
        Ok(reply) => {
            if let Some(error) = reply.get("error").and_then(Value::as_str) {
                return Err(CliError::new(ExitCode::ExternalOrBusinessFailure, error));
            }
            true
        }
        Err(_) if input.force => true,
        Err(e) => return Err(e),
    };
    let _ = fs::remove_file(&desc_path);
    let _ = fs::remove_file(
        default_emulate_state_dir()?.join(format!("{}.launch.json", input.session)),
    );
    let _ = fs::remove_file(
        default_emulate_state_dir()?.join(format!("{}.journal.json", input.session)),
    );
    Ok(StopOutput {
        evidence_kind: EvidenceKind::Emulated,
        session_id: input.session,
        stopped,
        pid: desc.pid,
    })
}

fn journal_path_for(session_id: &str) -> Option<PathBuf> {
    default_emulate_state_dir()
        .ok()
        .map(|d| d.join(format!("{session_id}.journal.json")))
}

fn load_journal(path: Option<&Path>) -> lychee_emulate_win::ipc::SessionJournal {
    path.and_then(|p| fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn persist_journal(
    path: Option<&Path>,
    journal: &lychee_emulate_win::ipc::SessionJournal,
) -> std::result::Result<(), String> {
    if let Some(p) = path {
        let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
        write_atomic(p, &bytes).map_err(|e| e.message)?;
    }
    Ok(())
}

pub(crate) fn serve_host_args(args: &[OsString]) -> ExitCode {
    use lychee_emulate_win::ipc::{PipeServer, Request, read_frame, write_frame};

    let Some(launch_path) = args.first().map(PathBuf::from) else {
        return ExitCode::InvalidArgs;
    };
    let Ok(bytes) = fs::read(&launch_path) else {
        return ExitCode::CapabilityOrEnv;
    };
    let Ok(spec) = serde_json::from_slice::<HostLaunchSpec>(&bytes) else {
        return ExitCode::InvalidInputOrProtocol;
    };
    let Ok((mut session, source)) = build_session_from_args(SessionBootArgs {
        wtf: Some(&spec.wtf),
        saved_vars_dir: spec.saved_vars_dir.as_deref(),
        blizzard_ui: spec.blizzard_ui,
        addons: &spec.addons,
        toc: spec.toc.as_deref(),
        channel: &spec.channel,
        viewport_str: &spec.viewport,
        ui_scale: spec.ui_scale,
        locale: &spec.locale,
        seed: spec.seed,
        font: None,
        initial_actions: &spec.initial_actions,
    }) else {
        return ExitCode::ExternalOrBusinessFailure;
    };
    if !spec.startup_actions.is_empty() && session.apply_actions(&spec.startup_actions).is_err() {
        return ExitCode::ExternalOrBusinessFailure;
    }
    session.set_fstack(spec.fstack);
    if let Some(dir) = &spec.saved_vars_dir {
        session.set_saved_variables_output(dir.clone());
    }
    if !spec.headed
        && let Err(error) = session.service_ui_reload()
    {
        eprintln!("{error}");
        return ExitCode::ExternalOrBusinessFailure;
    }
    let addon_roots = source.addon_roots();
    let Ok(mut server) = PipeServer::bind(&spec.session_id) else {
        return ExitCode::CapabilityOrEnv;
    };
    let jpath = journal_path_for(&spec.session_id);
    let mut journal = load_journal(jpath.as_deref());

    #[cfg(feature = "emulate-gui")]
    if spec.headed {
        return serve_headed_host(spec, session, addon_roots, server, journal, jpath);
    }

    #[cfg(feature = "emulate-gui")]
    let mut watchers: Vec<lychee_emulate_win::workbench::DirectoryWatcher> = if spec.watch {
        addon_roots
            .values()
            .filter_map(|p| lychee_emulate_win::workbench::DirectoryWatcher::new(p).ok())
            .collect()
    } else {
        Vec::new()
    };

    loop {
        let Ok(mut conn) = server.accept() else {
            continue;
        };
        #[cfg(feature = "emulate-gui")]
        if watchers
            .iter_mut()
            .any(|w| w.poll(Duration::ZERO).ok().flatten().is_some())
            && session.reload_atomic().is_ok()
        {
            let _ = session.persist_compiled_packs(cache::write_cache);
        }
        let req = match read_frame::<_, Request>(conn.stream()) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let shutdown = req.payload["cmd"] == "shutdown";
        let resp = dispatch_request(
            req,
            &mut session,
            &addon_roots,
            &mut journal,
            jpath.as_deref(),
            spec.saved_vars_dir.as_deref(),
        );
        let _ = session.persist_compiled_packs(cache::write_cache);
        let _ = write_frame(conn.stream(), &resp);
        let _ = conn.finish();
        if shutdown && resp["ok"] == true {
            break;
        }
    }
    ExitCode::Complete
}

fn dispatch_request(
    req: lychee_emulate_win::ipc::Request,
    session: &mut EmulateSession,
    addon_roots: &BTreeMap<String, PathBuf>,
    journal: &mut lychee_emulate_win::ipc::SessionJournal,
    journal_path: Option<&Path>,
    saved_vars: Option<&Path>,
) -> Value {
    match req.payload["cmd"].as_str().unwrap_or("") {
        "shutdown" => shutdown_response(session, saved_vars),
        "inspect" => handle_host_inspect(session, &req.payload),
        "screenshot" => handle_host_screenshot(session, addon_roots, &req.payload),
        "apply" => apply_request(req, journal, journal_path, |payload| {
            execute_host_apply(session, payload)
        }),
        _ => json!({ "error": "unknown host command" }),
    }
}

fn apply_request(
    req: lychee_emulate_win::ipc::Request,
    journal: &mut lychee_emulate_win::ipc::SessionJournal,
    path: Option<&Path>,
    run: impl FnOnce(&Value) -> std::result::Result<Value, String>,
) -> Value {
    match journal.apply(req, |payload| run(payload).map_err(std::io::Error::other)) {
        Ok(reply) => match persist_journal(path, journal) {
            Ok(()) => json!({ "reply": reply }),
            Err(e) => json!({ "error": format!("failed to persist journal: {e}") }),
        },
        Err(e) => json!({ "error": e.to_string() }),
    }
}

fn shutdown_response(session: &mut EmulateSession, dir: Option<&Path>) -> Value {
    let _ = session.persist_compiled_packs(cache::write_cache);
    if let Some(dir) = dir {
        let result = session
            .fire_event("PLAYER_LOGOUT", &[])
            .and_then(|()| Ok(session.save_saved_variables_dir(dir)?));
        if let Err(error) = result {
            return json!({ "error": format!("could not save SavedVariables to {}: {error}", dir.display()) });
        }
    }
    json!({ "ok": true })
}

#[cfg(feature = "emulate-gui")]
fn serve_headed_host(
    spec: HostLaunchSpec,
    mut session: EmulateSession,
    addon_roots: BTreeMap<String, PathBuf>,
    mut server: lychee_emulate_win::ipc::PipeServer,
    mut journal: lychee_emulate_win::ipc::SessionJournal,
    jpath: Option<PathBuf>,
) -> ExitCode {
    use lychee_emulate::HostInputEvent as EmuInput;
    use lychee_emulate_win::adapter::{
        align_text_runs_with_renderer, append_editbox_caret_and_selection, from_win_input,
        to_render_scene,
    };
    use lychee_emulate_win::ipc::{Request, read_frame, write_frame};
    use lychee_emulate_win::render::RendererAdapter;
    use lychee_emulate_win::scene::HostInputEvent as WinInput;
    use lychee_emulate_win::workbench::{
        DirectoryWatcher, Workbench, get_clipboard_text, set_clipboard_text,
    };
    use std::collections::BTreeSet;
    use std::sync::mpsc;

    let (w, h) = parse_viewport(&spec.viewport).unwrap_or((1600, 900));
    let gpu_adapter = match spec.adapter {
        AdapterChoice::Warp => RendererAdapter::Warp,
        AdapterChoice::Hardware => RendererAdapter::Hardware,
        AdapterChoice::Auto => RendererAdapter::Auto,
    };
    let title = format!("Lychee Dev Emulate — {}", spec.session_id);
    // Pure WoW viewport canvas (panel_width = 0) so no Win32 side panel clips the right edge.
    let Ok(mut wb) = Workbench::new(&title, [w, h], 0, gpu_adapter, true) else {
        return ExitCode::CapabilityOrEnv;
    };
    let font_bytes = match fallback_font_bytes(session.channel())
        .map(Ok)
        .unwrap_or_else(|| {
            resolve_font_bytes_for_key("FRIZQT__.TTF", session.channel(), None, &addon_roots)
                .map(|(bytes, _)| bytes)
        }) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{}", e.message);
            return e.code;
        }
    };
    let renderer = wb.renderer_mut();
    if let Err(e) = renderer
        .set_fallback_font(&font_bytes)
        .and_then(|()| renderer.load_font(overlay::FONT, &font_bytes))
    {
        eprintln!("{}", fallback_font_error(e).message);
        return ExitCode::CapabilityOrEnv;
    }
    let initial_canvas = wb.canvas_size();
    if initial_canvas[0] > 0 && initial_canvas[1] > 0 {
        session.set_viewport(initial_canvas[0], initial_canvas[1]);
    }

    let mut watchers: Vec<DirectoryWatcher> = if spec.watch {
        addon_roots
            .values()
            .filter_map(|p| DirectoryWatcher::new(p).ok())
            .collect()
    } else {
        Vec::new()
    };

    let boot = spec.scenario.boot();
    if !boot.is_empty()
        && let Err(error) = session.apply_actions(&boot)
    {
        eprintln!("{error}");
        return ExitCode::ExternalOrBusinessFailure;
    }
    let (req_tx, req_rx) = mpsc::channel::<(Request, mpsc::Sender<Value>)>();
    let pipe_thread = std::thread::spawn(move || {
        loop {
            let Ok(mut conn) = server.accept() else {
                continue;
            };
            let Ok(req) = read_frame::<_, Request>(conn.stream()) else {
                continue;
            };
            let is_shutdown = req.payload.get("cmd").and_then(Value::as_str) == Some("shutdown");
            let (resp_tx, resp_rx) = mpsc::channel();
            if req_tx.send((req, resp_tx)).is_err() {
                break;
            }
            if let Ok(resp) = resp_rx.recv() {
                let stopped = is_shutdown && resp["ok"] == true;
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
                if stopped {
                    break;
                }
            }
        }
    });

    let mut resolver = assets::AssetTextureResolver::new(session.channel(), &spec.locale);
    let mut attempted_fonts: BTreeSet<String> = BTreeSet::new();
    let mut scene_for_window = |wb: &mut Workbench,
                                resolver: &mut assets::AssetTextureResolver,
                                session: &EmulateSession,
                                caret_visible: bool|
     -> Result<lychee_emulate_win::scene::FrameScene> {
        let scene = resolver.snapshot(session, &addon_roots);
        let channel = session.channel();
        let mut win_scene = to_render_scene(&scene);
        resolver.upload_scene(&scene, &mut win_scene, &addon_roots, wb.renderer_mut())?;
        for tr in &win_scene.text {
            if attempted_fonts.insert(tr.font_key.clone())
                && let Ok((font_bytes, _)) =
                    resolve_font_bytes_for_key(&tr.font_key, channel, None, &addon_roots)
            {
                let _ = wb.renderer_mut().load_font(&tr.font_key, &font_bytes);
            }
        }
        if let Some(ref ov) = scene.focused_editbox
            && attempted_fonts.insert(ov.font_key.clone())
            && let Ok((font_bytes, _)) =
                resolve_font_bytes_for_key(&ov.font_key, channel, None, &addon_roots)
        {
            let _ = wb.renderer_mut().load_font(&ov.font_key, &font_bytes);
        }
        align_text_runs_with_renderer(&scene, &mut win_scene, wb.renderer_mut());
        if let Some(ime_pos) = append_editbox_caret_and_selection(
            &scene,
            &mut win_scene,
            wb.renderer_mut(),
            caret_visible,
        ) {
            wb.set_ime_caret(ime_pos);
        }
        Ok(win_scene)
    };
    let mut last_scene = match scene_for_window(&mut wb, &mut resolver, &session, false) {
        Ok(scene) => scene,
        Err(e) => {
            eprintln!("{}", e.message);
            return e.code;
        }
    };
    let _ = wb.draw(&last_scene);
    let mut last_cursor = None;
    let mut displayed_cursor = None;
    let mut pressed = BTreeSet::new();
    let mut shortcuts = BTreeSet::new();
    let mut audio = spec.audio.then(|| {
        sound::SoundAssetResolver::new(
            session.channel(),
            spec.locale.clone(),
            addon_roots.clone(),
            session.generation(),
        )
    });
    let mut scenario_generation = session.generation();
    let frame_period = Duration::from_micros(16_667);
    let min_draw_interval = Duration::from_millis(8);
    let mut last_tick = Instant::now();
    let scenario_active = spec.scenario != ScenarioChoice::None;
    let mut last_combat_tick = last_tick;
    let mut combat_step = 0u32;
    let mut last_draw_at = Instant::now() - frame_period;
    let mut last_input_at = Instant::now();
    let mut last_drawn_epoch: Option<u64> = None;
    let mut last_drawn_size: [u32; 2] = [0, 0];
    let mut last_drawn_caret: Option<bool> = None;

    while wb.is_open() {
        // 1. Drain native Win32 events, coalescing high-frequency MouseMove and MouseWheel.
        let mut manual_reload = false;
        let mut had_input = false;
        let mut pending_move: Option<[i32; 2]> = None;
        let mut pending_wheel: Option<([i32; 2], [i32; 2])> = None;
        let flush_coalesced =
            |session: &mut EmulateSession,
             pending_move: &mut Option<[i32; 2]>,
             pending_wheel: &mut Option<([i32; 2], [i32; 2])>| {
                if let Some([mx, my]) = pending_move.take() {
                    let _ = session.dispatch_input(EmuInput::MouseMove {
                        x: mx as f32,
                        y: my as f32,
                    });
                }
                if let Some(([wx, wy], [dx, dy])) = pending_wheel.take() {
                    if dy != 0 {
                        let _ = session.dispatch_input(EmuInput::MouseWheel {
                            delta: dy as f32 / 120.0,
                            x: wx as f32,
                            y: wy as f32,
                        });
                    }
                    if dx != 0 {
                        let _ = session.dispatch_input(EmuInput::MouseWheelHorizontal {
                            delta: dx as f32 / 120.0,
                            x: wx as f32,
                            y: wy as f32,
                        });
                    }
                }
            };

        for ev in wb.poll() {
            match ev {
                WinInput::Resize([cw, ch]) => {
                    if cw > 0 && ch > 0 {
                        session.set_viewport(cw, ch);
                        had_input = true;
                    }
                }
                WinInput::MouseMove(pos) => {
                    last_cursor = Some(pos.map(|n| n as f32));
                    pending_move = Some(pos);
                    had_input = true;
                }
                WinInput::MouseWheel { position, delta } => {
                    if let Some((prev_pos, [prev_dx, prev_dy])) = pending_wheel {
                        pending_wheel = Some((prev_pos, [prev_dx + delta[0], prev_dy + delta[1]]));
                    } else {
                        pending_wheel = Some((position, delta));
                    }
                    had_input = true;
                }
                other => {
                    flush_coalesced(&mut session, &mut pending_move, &mut pending_wheel);
                    match &other {
                        WinInput::KeyDown(key) => {
                            let first = pressed.insert(*key);
                            let held = |keys: &[u32]| keys.iter().any(|k| pressed.contains(k));
                            if first
                                && matches!(*key, 0x46 | 0x52)
                                && held(&[0x10, 0xa0, 0xa1])
                                && held(&[0x11, 0xa2, 0xa3])
                                && !held(&[0x12, 0xa4, 0xa5])
                                && !session.has_focused_editbox()
                            {
                                shortcuts.insert(*key);
                                if *key == 0x46 {
                                    session.toggle_fstack();
                                } else {
                                    manual_reload = true;
                                }
                            }
                            if shortcuts.contains(key) {
                                continue;
                            }
                        }
                        WinInput::KeyUp(key) => {
                            pressed.remove(key);
                            if shortcuts.remove(key) {
                                continue;
                            }
                        }
                        WinInput::FocusLost => {
                            pressed.clear();
                            shortcuts.clear();
                            last_cursor = None;
                        }
                        _ => {}
                    }
                    if let Some(mapped) = from_win_input(other) {
                        had_input = true;
                        let mut clipboard = lychee_emulate::input_dispatch::ClipboardCallbacks {
                            read: get_clipboard_text,
                            write: set_clipboard_text,
                        };
                        let input = session.dispatch_input_with_clipboard(&mapped, &mut clipboard);
                        if let Some(caret) = input.ime_caret_rect {
                            wb.set_ime_caret([
                                caret.x.round() as i32,
                                (caret.y + caret.height).round() as i32,
                            ]);
                        }
                    }
                }
            }
        }
        flush_coalesced(&mut session, &mut pending_move, &mut pending_wheel);
        if had_input {
            last_input_at = Instant::now();
        }

        // 2. Drain hot-reload file watchers across all loaded addon roots if enabled.
        let mut host_mutated = false;
        if watchers
            .iter_mut()
            .any(|w| w.poll(Duration::ZERO).ok().flatten().is_some())
            || manual_reload
        {
            let result = overlay::with_reload_banner(&mut wb, &title, &last_scene, || {
                session.reload_atomic()
            });
            host_mutated = true;
            if let Err(error) = result {
                eprintln!("{error}");
            }
        }

        // 3. Process pending Named Pipe commands without blocking the 60fps UI loop.
        let mut shutdown = false;
        while let Ok((req, reply_tx)) = req_rx.try_recv() {
            let is_shutdown = req.payload["cmd"] == "shutdown";
            let coverage = req.payload["cmd"] == "inspect" && req.payload["kind"] == "coverage";
            let mut resp = if req.payload["cmd"] == "apply" {
                let resp = apply_request(req, &mut journal, jpath.as_deref(), |payload| {
                    if payload["reload"] == true {
                        host_mutated = true;
                        overlay::with_reload_banner(&mut wb, &title, &last_scene, || {
                            execute_host_apply(&mut session, payload)
                        })
                    } else {
                        execute_host_apply(&mut session, payload)
                    }
                });
                host_mutated |= resp.get("reply").is_some();
                resp
            } else {
                dispatch_request(
                    req,
                    &mut session,
                    &addon_roots,
                    &mut journal,
                    jpath.as_deref(),
                    spec.saved_vars_dir.as_deref(),
                )
            };
            if coverage {
                resp["data"]["missing_assets"] = json!(resolver.missing);
            }
            shutdown = is_shutdown && resp["ok"] == true;
            let _ = reply_tx.send(resp);
            if shutdown {
                break;
            }
        }
        if host_mutated {
            let _ = session.persist_compiled_packs(cache::write_cache);
        }
        if shutdown {
            // Keep the process alive until the pipe has delivered the shutdown receipt.
            let _ = pipe_thread.join();
            return ExitCode::Complete;
        }

        // 4. Advance virtual clock only when timers/OnUpdate/animations are active,
        //    and only snapshot/draw when input, animation, resize, or caret blink changed state.
        let now = Instant::now();
        let elapsed = now.duration_since(last_tick);
        let pending_tick = scenario_active || session.has_pending_tick();
        let ticked = if pending_tick && elapsed >= frame_period {
            let dt_us = elapsed.as_micros().min(50_000) as u64;
            last_tick = now;
            let _ = session.step_clock(dt_us);
            true
        } else {
            if !pending_tick {
                last_tick = now;
            }
            false
        };

        if session.ui_reload_requested() {
            let result = overlay::with_reload_banner(&mut wb, &title, &last_scene, || {
                session.service_ui_reload()
            });
            host_mutated = true;
            if let Err(error) = result {
                eprintln!("{error}");
            }
        }
        if scenario_generation != session.generation() {
            let actions = spec.scenario.boot();
            if !actions.is_empty() {
                if let Err(error) = session.apply_actions(&actions) {
                    eprintln!("{error}");
                    return ExitCode::ExternalOrBusinessFailure;
                }
                combat_step = 0;
                last_combat_tick = now;
                host_mutated = true;
            }
            scenario_generation = session.generation();
        }
        if scenario_active && now.duration_since(last_combat_tick) >= Duration::from_secs(1) {
            last_combat_tick = now;
            match session.apply_actions(&spec.scenario.tick(combat_step)) {
                Ok(_) => host_mutated = true,
                Err(error) => eprintln!("{error}"),
            }
            combat_step = combat_step.wrapping_add(1);
        }
        if let Some(audio) = &mut audio {
            audio.tick(&mut session);
        } else {
            session.take_pending_sounds();
            session.take_stopped_sounds();
        }
        wb.set_cursor(session.desired_cursor());

        let canvas_sz = wb.canvas_size();
        let has_focus = session.has_focused_editbox();
        let caret_visible =
            has_focus && (now.duration_since(last_input_at).as_millis() / 530).is_multiple_of(2);
        let cur_epoch = session.visual_epoch();
        let active_cooldown = ticked && session.has_active_visible_cooldown();
        let inspector_cursor = last_cursor.filter(|_| session.fstack_enabled());
        let dirty_visual = displayed_cursor != inspector_cursor
            || last_drawn_epoch != Some(cur_epoch)
            || resolver.generation() != Some(session.generation())
            || last_drawn_size != canvas_sz
            || last_drawn_caret != Some(caret_visible)
            || active_cooldown
            || host_mutated;
        let can_draw_now = last_drawn_epoch.is_none()
            || host_mutated
            || ticked
            || last_drawn_size != canvas_sz
            || now.duration_since(last_draw_at) >= min_draw_interval;
        let needs_redraw = dirty_visual && can_draw_now;

        if needs_redraw {
            let win_scene = match scene_for_window(&mut wb, &mut resolver, &session, caret_visible)
            {
                Ok(mut scene) => {
                    if let Some([mx, my]) = inspector_cursor {
                        let hits = session.inspect_point(mx, my);
                        overlay::append_fstack_overlay(
                            &mut scene,
                            canvas_sz,
                            [mx, my],
                            &hits,
                            wb.renderer_mut(),
                        );
                    }
                    scene
                }
                Err(e) => {
                    eprintln!("{}", e.message);
                    return e.code;
                }
            };
            if wb.draw(&win_scene).is_ok() {
                last_drawn_epoch = Some(session.visual_epoch());
                last_drawn_size = canvas_sz;
                displayed_cursor = inspector_cursor;
                last_scene = win_scene;
                last_drawn_caret = Some(caret_visible);
                last_draw_at = Instant::now();
            }
        } else {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let resp = shutdown_response(&mut session, spec.saved_vars_dir.as_deref());
    if let Some(error) = resp["error"].as_str() {
        eprintln!("{error}");
        return ExitCode::ExternalOrBusinessFailure;
    }
    ExitCode::Complete
}

fn execute_host_apply(
    session: &mut EmulateSession,
    payload: &Value,
) -> std::result::Result<Value, String> {
    // 1. Validate all inputs BEFORE any session state mutation.
    let actions: Vec<AdminAction> = payload
        .get("actions")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let reload = payload
        .get("reload")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let slash = payload.get("slash").and_then(Value::as_str);
    let slash_args = payload
        .get("slash_args")
        .and_then(Value::as_str)
        .unwrap_or("");
    let eval_code = payload.get("eval").and_then(Value::as_str);
    if let Some(code) = eval_code {
        session.check_lua_syntax(code).map_err(|e| e.to_string())?;
    }

    // Only swap a watch/apply candidate once the entire batch succeeds.
    let mut candidate = if reload {
        Some(
            session
                .build_reload_candidate()
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let target = candidate.as_mut().unwrap_or(session);
    let receipt = target.apply_actions(&actions).map_err(|e| e.to_string())?;
    let partial_error = |session: &mut EmulateSession, mutated: bool, reason: String| {
        if reload || !mutated {
            return Err(reason);
        }
        let latest = session.apply_actions(&[]).map_err(|e| e.to_string())?;
        Ok(json!({ "receipt": latest, "eval_error": reason }))
    };
    if let Some(cmd) = slash
        && !target
            .run_slash_command(cmd, slash_args)
            .map_err(|e| e.to_string())?
    {
        return partial_error(
            target,
            !actions.is_empty(),
            format!("slash command `{cmd}` not registered"),
        );
    }
    let eval_result = match eval_code
        .map(|code| target.eval_addon_lua(code))
        .transpose()
    {
        Ok(value) => value,
        Err(e) => {
            return partial_error(
                target,
                !actions.is_empty() || slash.is_some(),
                e.to_string(),
            );
        }
    };
    let receipt = if !reload && (slash.is_some() || eval_code.is_some()) {
        target.apply_actions(&[]).map_err(|e| e.to_string())?
    } else {
        receipt
    };
    if let Some(candidate) = candidate {
        *session = candidate;
    }
    Ok(json!({ "receipt": receipt, "eval_result": eval_result }))
}

fn handle_host_inspect(session: &mut EmulateSession, payload: &Value) -> Value {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("status");
    match kind {
        "status" => json!({ "data": session.status() }),
        "frames" => {
            let frames = session.frames_summary();
            json!({ "data": frames })
        }
        "frame" => {
            let target = payload.get("target").and_then(Value::as_str).unwrap_or("");
            json!({ "data": session.frame_by_id_or_name(target) })
        }
        "point" => {
            let x = payload.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let y = payload.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            json!({ "data": session.inspect_point(x, y) })
        }
        "state" => json!({ "data": session.world_state() }),
        "admin" => {
            if let Some(probe) = payload.get("probe").and_then(Value::as_str) {
                match session.probe_restricted_lua(probe) {
                    Ok(v) => json!({ "data": { "probe": probe, "result": v } }),
                    Err(e) => json!({ "error": e.to_string() }),
                }
            } else {
                json!({ "data": { "world": session.world_state(), "status": session.status() } })
            }
        }
        "trace" => {
            json!({ "data": { "hash": session.event_trace_hash(), "events": session.event_trace() } })
        }
        "coverage" => json!({ "data": session.coverage() }),
        other => json!({ "error": format!("unsupported inspect kind `{other}`") }),
    }
}

fn handle_host_screenshot(
    session: &EmulateSession,
    addon_roots: &BTreeMap<String, PathBuf>,
    payload: &Value,
) -> Value {
    let Some(out_str) = payload.get("out").and_then(Value::as_str) else {
        return json!({ "error": "missing screenshot out path" });
    };
    let Some(manifest_str) = payload.get("manifest_out").and_then(Value::as_str) else {
        return json!({ "error": "missing manifest_out path" });
    };
    let adapter: AdapterChoice = payload
        .get("adapter")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or(AdapterChoice::Warp);
    let font = payload
        .get("font")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let status = session.status();
    match render_scene_and_write_atomic(
        session,
        &status,
        addon_roots,
        adapter,
        font.as_deref(),
        Path::new(out_str),
        Path::new(manifest_str),
    ) {
        Ok(manifest) => json!({ "data": manifest }),
        Err(e) => json!({ "error": e.message }),
    }
}

#[cfg(feature = "emulate-gui")]
impl ScenarioChoice {
    fn members(self) -> impl Iterator<Item = lychee_emulate::world::GroupMemberSpec> {
        use lychee_emulate::world::GroupMemberSpec;
        let raid = self == Self::RaidDemo;
        let roster = [
            ("Brann", "WARRIOR", "TANK"),
            ("Liora", "PRIEST", "HEALER"),
            ("Arin", "MAGE", "DAMAGER"),
            ("Fen", "HUNTER", "DAMAGER"),
            ("Ash", "ROGUE", "DAMAGER"),
            ("Mira", "PALADIN", "TANK"),
            ("Rin", "MONK", "HEALER"),
            ("Tala", "SHAMAN", "HEALER"),
            ("Leaf", "DRUID", "HEALER"),
            ("Vex", "WARLOCK", "DAMAGER"),
            ("Kara", "DEATHKNIGHT", "DAMAGER"),
            ("Ori", "EVOKER", "DAMAGER"),
            ("Nyx", "DEMONHUNTER", "DAMAGER"),
            ("Tarn", "WARRIOR", "DAMAGER"),
            ("Sol", "PRIEST", "DAMAGER"),
            ("Iris", "MAGE", "DAMAGER"),
            ("Fennel", "DRUID", "DAMAGER"),
            ("Grey", "HUNTER", "DAMAGER"),
            ("Alba", "PALADIN", "DAMAGER"),
            ("Rem", "SHAMAN", "DAMAGER"),
        ];
        roster
            .into_iter()
            .take(if raid { 20 } else { 5 })
            .enumerate()
            .map(move |(i, (name, class_file, role))| GroupMemberSpec {
                unit: if raid {
                    format!("raid{}", i + 1)
                } else if i == 0 {
                    "player".into()
                } else {
                    format!("party{i}")
                },
                name: name.into(),
                class_file: class_file.into(),
                role: Some(role.into()),
                level: 80,
                online: true,
                health: Some(100),
                max_health: Some(100),
            })
    }

    fn boot(self) -> Vec<AdminAction> {
        use AdminAction::*;
        let raid = match self {
            Self::RaidDemo => true,
            Self::PartyDemo => false,
            _ => return Vec::new(),
        };
        let (name, kind, difficulty_id, map_id, max_players) = if raid {
            ("Citadel of Embers", "raid", 16, 2657, 20)
        } else {
            ("Ember Vault", "party", 8, 2521, 5)
        };
        let mut actions = vec![
            SetInstance {
                name: name.into(),
                instance_type: kind.into(),
                difficulty_id,
                map_id,
                max_players,
            },
            SetGroup {
                is_raid: raid,
                leader: Some(if raid { "raid1" } else { "player" }.into()),
                members: self.members().collect(),
            },
            SetCombat { in_combat: true },
        ];
        if raid {
            actions.push(SetUnitIdentity {
                unit: "boss1".into(),
                name: "Ember Warden".into(),
                class_file: "WARRIOR".into(),
                level: 83,
                guid: Some("Creature-0000-Ember1".into()),
                race_index: None,
                sex: None,
                effective_level: None,
            });
            actions.push(SetEncounter {
                active: true,
                encounter_id: 1,
                encounter_name: "Ember Warden".into(),
                difficulty_id,
                group_size: max_players,
                success: false,
            });
        } else {
            actions.push(SetChallengeMode {
                active: true,
                map_id: 399,
                level: 12,
            });
        }
        for (index, name) in ["Ember Warden", "Ashcaller", "Cinder Guard"]
            .into_iter()
            .take(if raid { 3 } else { 2 })
            .enumerate()
        {
            let n = index + 1;
            actions.push(SpawnNameplate {
                unit: format!("nameplate{n}"),
                name: name.into(),
                guid: Some(format!("Creature-0000-Ember{n}")),
                class_file: None,
                level: 82,
                health: 100,
                max_health: 100,
            });
        }
        actions
    }

    fn tick(self, step: u32) -> Vec<AdminAction> {
        use AdminAction::*;
        match self {
            Self::None => return Vec::new(),
            Self::CombatDemo => return vec![SimulateCombatTick { step }],
            Self::RaidDemo | Self::PartyDemo => {}
        }
        let raid = self == Self::RaidDemo;
        let (spell_id, name) = if step.is_multiple_of(2) {
            (348, "Immolate")
        } else {
            (2120, "Flamestrike")
        };
        let enemy = if raid {
            "boss1"
        } else if step.is_multiple_of(2) {
            "nameplate1"
        } else {
            "nameplate2"
        };
        let mut actions = Vec::new();
        if step != 0 {
            let previous = if raid {
                "boss1"
            } else if enemy == "nameplate1" {
                "nameplate2"
            } else {
                "nameplate1"
            };
            actions.push(StopCast {
                unit: previous.into(),
                interrupted: false,
                is_channel: false,
            });
        }
        actions.push(StartCast {
            unit: enemy.into(),
            spell_id,
            name: name.into(),
            duration_sec: 0.9,
            icon: String::new(),
            is_channel: false,
            empower_stages: 0,
        });
        actions.push(CombatLogEvent {
            subevent: "SPELL_DAMAGE".into(),
            source_guid: format!(
                "Creature-0000-Ember{}",
                if enemy == "nameplate2" { 2 } else { 1 }
            ),
            source_name: if enemy == "nameplate2" {
                "Ashcaller"
            } else {
                "Ember Warden"
            }
            .into(),
            dest_guid: if raid {
                "Player-0000-raid1"
            } else {
                "Player-0000-00000001"
            }
            .into(),
            dest_name: "Brann".into(),
            spell_id,
            spell_name: name.into(),
            amount: i64::from(10 + step % 21),
            critical: step.is_multiple_of(5),
        });
        for (i, member) in self.members().enumerate() {
            let phase = i64::from((step % 12 + i as u32) % 12);
            actions.push(SetUnitHealth {
                unit: member.unit.clone(),
                current: 100 - 7 * (6 - (phase - 6).abs()),
                max: 100,
            });
            if !raid {
                actions.push(SetUnitPower {
                    unit: member.unit.clone(),
                    power_type: match member.class_file.as_str() {
                        "WARRIOR" => 1,
                        "HUNTER" => 2,
                        "ROGUE" => 3,
                        _ => 0,
                    },
                    current: 40 + 5 * phase,
                    max: 100,
                });
            }
            if step.is_multiple_of(4) {
                actions.push(ApplyAura {
                    unit: member.unit,
                    spell_id: 1943,
                    name: "Burning Embers".into(),
                    applications: 1,
                    duration_sec: 2.,
                    is_helpful: false,
                    secret_fields: Vec::new(),
                });
            } else if step % 4 == 2 {
                actions.push(RemoveAura {
                    unit: member.unit,
                    aura_instance_id: None,
                    spell_id: Some(1943),
                });
            }
        }
        if !raid {
            match step % 6 {
                0 => actions.push(SetLossOfControl {
                    unit: "player".into(),
                    loc_type: "STUN".into(),
                    spell_id: 853,
                    display_text: "Stunned".into(),
                    duration_sec: 2.,
                    icon_texture: 135963,
                    priority: 1,
                }),
                2 => actions.push(ClearLossOfControl {
                    unit: "player".into(),
                }),
                _ => {}
            }
        }
        actions
    }
}

pub(super) fn query(session: &str, id: &str, payload: Value) -> Result<Value> {
    let desc = load_descriptor(session)?;
    let resp = send_pipe_request(
        &desc,
        &lychee_emulate_win::ipc::Request {
            request_id: id.to_owned(),
            if_revision: None,
            payload,
        },
    )?;
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        return Err(CliError::new(
            ExitCode::ExternalOrBusinessFailure,
            err.to_owned(),
        ));
    }
    Ok(resp)
}
