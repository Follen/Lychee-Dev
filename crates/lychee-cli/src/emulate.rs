use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Args, ValueEnum};
#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
use lychee_core::{replace_output, safe_output_path};
use lychee_core::{
    EvidenceKind, ExitCode, default_emulate_cache_dir, default_emulate_state_dir,
    detected_game_roots, display_path, resolve_channel,
};
#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
use lychee_emulate::{EventRecord, FrameSummary, WorldState};
use lychee_emulate::{
    AdminAction, AlignmentLevel, ApplyReceipt, CoverageSummary, DataProvenance, EmulateSession,
    RuntimeProfile, SessionConfig, SessionStatus,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{CliError, Result, path_io_error};

commands! {
    "emulate", "run --addon addon", EmulateCommand, EmulateAction;

    /// Prepare local emulate cache and verify Windows runtime prerequisites.
    "prepare" Prepare(PrepareInput) -> PrepareOutput, true, prepare,
        "--channel retail --viewport 2560x1440", "--channel retail --locale zhCN";

    /// Run a deterministic, stdout-only headless WoW UI emulation pass.
    "run" Run(RunInput) -> RunOutput, false, run,
        "--addon addon --slash /dev", "--addon addon --channel retail --frames 4";

    /// Start a detached local emulate session listening on a hardened Named Pipe.
    "start" Start(StartInput) -> StartOutput, true, start,
        "--addon addon --channel retail", "--addon addon --headed --viewport 2560x1440";

    /// Apply an idempotent transaction batch, slash command, Lua eval, or atomic reload to a session.
    "apply" Apply(ApplyInput) -> ApplyOutput, true, apply,
        "--session demo --request-id req-1 --slash /dev", "--session demo --request-id req-2 --reload";

    /// Inspect local prerequisites or a running emulate session (frames, point, state, trace, coverage).
    "inspect" Inspect(InspectInput) -> InspectOutput, false, inspect,
        "--kind doctor", "--session demo --kind status";

    /// Render a deterministic D3D11/WARP PNG screenshot and atomic companion manifest.
    "screenshot" Screenshot(ScreenshotInput) -> ScreenshotOutput, true, screenshot,
        "--addon addon --slash /dev --out .tmp/dev.png", "--session demo --out .tmp/session.png";

    /// Compare two rendered captures and manifests using per-ROI visual tolerances.
    "visual-diff" VisualDiff(VisualDiffInput) -> VisualDiffOutput, true, visual_diff,
        "--reference ref.png --candidate cand.png", "--reference ref.png --candidate cand.png --heatmap diff.png";

    /// Emit a safe live-probe Lua snippet or import a `live exec` JSON envelope offline.
    "import" Import(ImportInput) -> ImportOutput, false, import_live,
        "--emit-probe player", "--from-json probe-envelope.json";

    /// Stop a running emulate session and clean up its state descriptor.
    "stop" Stop(StopInput) -> StopOutput, true, stop,
        "--session demo", "--session demo --force";
}

#[derive(Debug, Clone, Copy, Default, ValueEnum, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum AdapterChoice {
    #[default]
    Warp,
    Hardware,
    Auto,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum InspectKind {
    #[default]
    Doctor,
    Status,
    Frames,
    Frame,
    Point,
    State,
    Admin,
    Trace,
    Coverage,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PrepareInput {
    /// WoW release or test channel alias (e.g. `retail`, `titan`, `classic-era`).
    #[arg(long, default_value = "retail")]
    #[serde(default = "default_channel")]
    channel: String,
    /// Optional local WoW install root override.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Physical viewport size in `WIDTHxHEIGHT` pixels.
    #[arg(long, default_value = "2560x1440")]
    #[serde(default = "default_viewport")]
    viewport: String,
    /// WoW UI scale factor.
    #[arg(long, default_value_t = 1.0)]
    #[serde(default = "default_ui_scale")]
    ui_scale: f32,
    /// Client text locale.
    #[arg(long, default_value = "zhCN")]
    #[serde(default = "default_locale")]
    locale: String,
}

#[derive(Serialize, JsonSchema)]
struct PrepareOutput {
    evidence_kind: EvidenceKind,
    profile: RuntimeProfile,
    viewport: (u32, u32),
    ui_scale: f32,
    cache_dir: String,
    state_dir: String,
    detected_game_roots: Vec<String>,
    runtime_checks: BTreeMap<String, bool>,
    render_enabled: bool,
    gui_enabled: bool,
    ready: bool,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunInput {
    /// Addon directory or `.toc` file to load (repeatable).
    #[arg(long = "addon", required = true)]
    addons: Vec<PathBuf>,
    /// Optional explicit `.toc` manifest for the first addon.
    #[arg(long)]
    toc: Option<PathBuf>,
    /// WoW channel alias.
    #[arg(long, default_value = "retail")]
    #[serde(default = "default_channel")]
    channel: String,
    /// Physical viewport size in `WIDTHxHEIGHT` pixels.
    #[arg(long, default_value = "2560x1440")]
    #[serde(default = "default_viewport")]
    viewport: String,
    /// WoW UI scale factor.
    #[arg(long, default_value_t = 1.0)]
    #[serde(default = "default_ui_scale")]
    ui_scale: f32,
    /// Client text locale.
    #[arg(long, default_value = "zhCN")]
    #[serde(default = "default_locale")]
    locale: String,
    /// Optional slash command to execute after startup (e.g. `/dev`).
    #[arg(long)]
    slash: Option<String>,
    /// Optional arguments passed to `--slash`.
    #[arg(long, default_value = "")]
    #[serde(default)]
    slash_args: String,
    /// Optional addon-context Lua expression to evaluate (`A_Admin` is unavailable).
    #[arg(long)]
    eval: Option<String>,
    /// Optional JSON array of `AdminAction` items to apply.
    #[arg(long)]
    actions_json: Option<String>,
    /// Optional path to a JSON file containing an array of `AdminAction` items.
    #[arg(long)]
    actions_file: Option<PathBuf>,
    /// Number of virtual frames to step after startup/actions.
    #[arg(long, default_value_t = 2)]
    #[serde(default = "default_frames")]
    frames: u32,
    /// Deterministic RNG seed.
    #[arg(long, default_value_t = 0x5150_2026)]
    #[serde(default = "default_seed")]
    seed: u32,
}

#[derive(Serialize, JsonSchema)]
struct RunOutput {
    evidence_kind: EvidenceKind,
    status: SessionStatus,
    eval_result: Option<String>,
    receipt: Option<ApplyReceipt>,
    prints: Vec<String>,
    lua_errors: Vec<String>,
    coverage: CoverageSummary,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StartInput {
    /// Optional explicit session identifier (alphanumeric, `-`, `_`).
    #[arg(long)]
    session: Option<String>,
    /// Addon directory or `.toc` file to load (repeatable).
    #[arg(long = "addon", required = true)]
    addons: Vec<PathBuf>,
    /// Optional explicit `.toc` manifest for the first addon.
    #[arg(long)]
    toc: Option<PathBuf>,
    /// WoW channel alias.
    #[arg(long, default_value = "retail")]
    #[serde(default = "default_channel")]
    channel: String,
    /// Physical viewport size in `WIDTHxHEIGHT` pixels.
    #[arg(long, default_value = "2560x1440")]
    #[serde(default = "default_viewport")]
    viewport: String,
    /// WoW UI scale factor.
    #[arg(long, default_value_t = 1.0)]
    #[serde(default = "default_ui_scale")]
    ui_scale: f32,
    /// Client text locale.
    #[arg(long, default_value = "zhCN")]
    #[serde(default = "default_locale")]
    locale: String,
    /// Render adapter for screenshots and headed window.
    #[arg(long, value_enum, default_value_t = AdapterChoice::Warp)]
    #[serde(default)]
    adapter: AdapterChoice,
    /// Open a native Win32/D3D11 headed workbench window (requires `emulate-gui`).
    #[arg(long)]
    #[serde(default)]
    headed: bool,
    /// Watch addon directories for automatic atomic hot reload.
    #[arg(long)]
    #[serde(default)]
    watch: bool,
    /// Deterministic RNG seed.
    #[arg(long, default_value_t = 0x5150_2026)]
    #[serde(default = "default_seed")]
    seed: u32,
}

#[derive(Serialize, JsonSchema)]
struct StartOutput {
    evidence_kind: EvidenceKind,
    session_id: String,
    pid: u32,
    creation_time: u64,
    pipe_name: String,
    headed: bool,
    status: SessionStatus,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ApplyInput {
    /// Running session identifier returned by `emulate start`.
    #[arg(long)]
    session: String,
    /// Caller-supplied idempotency key (`AtMostOnceCommit`).
    #[arg(long)]
    request_id: String,
    /// Optional optimistic concurrency precondition matching the current session revision.
    #[arg(long)]
    if_revision: Option<u64>,
    /// Optional JSON array of `AdminAction` items.
    #[arg(long)]
    actions_json: Option<String>,
    /// Optional path to a JSON file containing an array of `AdminAction` items.
    #[arg(long)]
    actions_file: Option<PathBuf>,
    /// Optional slash command to run inside the session.
    #[arg(long)]
    slash: Option<String>,
    /// Optional arguments passed to `--slash`.
    #[arg(long, default_value = "")]
    #[serde(default)]
    slash_args: String,
    /// Optional addon-context Lua expression to evaluate.
    #[arg(long)]
    eval: Option<String>,
    /// Perform an atomic hot reload of loaded addons (`HotReloadAtomicSwap`).
    #[arg(long)]
    #[serde(default)]
    reload: bool,
}

#[derive(Serialize, JsonSchema)]
struct ApplyOutput {
    evidence_kind: EvidenceKind,
    session_id: String,
    request_id: String,
    journal_revision: u64,
    receipt: ApplyReceipt,
    eval_result: Option<String>,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct InspectInput {
    /// Inspection view to query.
    #[arg(long, value_enum, default_value_t = InspectKind::Doctor)]
    #[serde(default)]
    kind: InspectKind,
    /// Running session identifier (required for all kinds except `doctor`).
    #[arg(long)]
    session: Option<String>,
    /// Frame id or global name when `--kind frame`.
    #[arg(long)]
    target: Option<String>,
    /// Physical X coordinate when `--kind point`.
    #[arg(long)]
    x: Option<f32>,
    /// Physical Y coordinate when `--kind point`.
    #[arg(long)]
    y: Option<f32>,
    /// Optional read-only Lua diagnostic probe expression when `--kind admin`.
    #[arg(long)]
    probe: Option<String>,
}

#[derive(Serialize, JsonSchema)]
struct InspectOutput {
    evidence_kind: EvidenceKind,
    kind: InspectKind,
    payload: Value,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScreenshotInput {
    /// Running session identifier (mutually exclusive with `--addon`).
    #[arg(long)]
    session: Option<String>,
    /// Addon directory or `.toc` file for one-shot headless capture.
    #[arg(long = "addon")]
    #[serde(default)]
    addons: Vec<PathBuf>,
    /// Optional explicit `.toc` manifest for the first addon.
    #[arg(long)]
    toc: Option<PathBuf>,
    /// WoW channel alias for one-shot capture.
    #[arg(long, default_value = "retail")]
    #[serde(default = "default_channel")]
    channel: String,
    /// Physical viewport size in `WIDTHxHEIGHT` pixels for one-shot capture.
    #[arg(long, default_value = "2560x1440")]
    #[serde(default = "default_viewport")]
    viewport: String,
    /// WoW UI scale factor for one-shot capture.
    #[arg(long, default_value_t = 1.0)]
    #[serde(default = "default_ui_scale")]
    ui_scale: f32,
    /// Client text locale for one-shot capture.
    #[arg(long, default_value = "zhCN")]
    #[serde(default = "default_locale")]
    locale: String,
    /// Optional slash command for one-shot capture.
    #[arg(long)]
    slash: Option<String>,
    /// Optional addon Lua snippet for one-shot capture.
    #[arg(long)]
    eval: Option<String>,
    /// Optional JSON array of `AdminAction` items for one-shot capture.
    #[arg(long)]
    actions_json: Option<String>,
    /// Render adapter (`warp`, `hardware`, `auto`).
    #[arg(long, value_enum, default_value_t = AdapterChoice::Warp)]
    #[serde(default)]
    adapter: AdapterChoice,
    /// Optional explicit TTF font path overriding the default Windows/WoW font lookup.
    #[arg(long)]
    font: Option<PathBuf>,
    /// Destination PNG path (validated against WoW game roots).
    #[arg(long)]
    out: PathBuf,
    /// Optional companion manifest JSON path (defaults to `<out>.manifest.json`).
    #[arg(long)]
    manifest_out: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
struct CaptureManifest {
    evidence_kind: EvidenceKind,
    build: String,
    viewport: [u32; 2],
    ui_scale: f32,
    font_hash: String,
    generation: u64,
    revision: u64,
    scene_hash: String,
    world_hash: String,
    pixel_sha256: String,
}

#[derive(Serialize, JsonSchema)]
struct ScreenshotOutput {
    evidence_kind: EvidenceKind,
    png_path: String,
    manifest_path: String,
    manifest: CaptureManifest,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct VisualDiffInput {
    /// Reference PNG capture.
    #[arg(long)]
    reference: PathBuf,
    /// Candidate PNG capture.
    #[arg(long)]
    candidate: PathBuf,
    /// Reference manifest JSON (defaults to `<reference>.manifest.json`).
    #[arg(long)]
    reference_manifest: Option<PathBuf>,
    /// Candidate manifest JSON (defaults to `<candidate>.manifest.json`).
    #[arg(long)]
    candidate_manifest: Option<PathBuf>,
    /// Optional JSON file describing ROI regions (`[{rect:[l,t,r,b], kind:"flat"|"geometry_edge"|"text_edge"|"outside_scissor"}]`).
    #[arg(long)]
    regions_file: Option<PathBuf>,
    /// Optional JSON file describing dynamic mask rectangles (`[[l,t,r,b], ...]`).
    #[arg(long)]
    dynamic_file: Option<PathBuf>,
    /// Optional destination path for the diff heatmap PNG.
    #[arg(long)]
    heatmap: Option<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
struct VisualDiffRegionReport {
    kind: String,
    compared: u64,
    different: u64,
    mismatch_rate: f64,
    tolerance: f64,
    passed: bool,
}

#[derive(Serialize, JsonSchema)]
struct VisualDiffOutput {
    evidence_kind: EvidenceKind,
    comparable: bool,
    passed: bool,
    regions: Vec<VisualDiffRegionReport>,
    heatmap_path: Option<String>,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ImportInput {
    /// Emit a safe, read-only Lua probe expression for `lycheedev live exec` targeting this unit.
    #[arg(long)]
    emit_probe: Option<String>,
    /// Parse a saved `lycheedev live exec` JSON envelope offline into `AdminAction`s.
    #[arg(long)]
    from_json: Option<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
struct ImportOutput {
    evidence_kind: EvidenceKind,
    provenance: DataProvenance,
    probe_lua: Option<String>,
    actions: Vec<AdminAction>,
    warnings: Vec<String>,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StopInput {
    /// Running session identifier to stop.
    #[arg(long)]
    session: String,
    /// Remove the state file even if the pipe is already gone.
    #[arg(long)]
    #[serde(default)]
    force: bool,
}

#[derive(Serialize, JsonSchema)]
struct StopOutput {
    evidence_kind: EvidenceKind,
    session_id: String,
    stopped: bool,
    pid: u32,
}

fn default_channel() -> String {
    "retail".to_owned()
}
fn default_viewport() -> String {
    "2560x1440".to_owned()
}
fn default_ui_scale() -> f32 {
    1.0
}
fn default_locale() -> String {
    "zhCN".to_owned()
}
fn default_frames() -> u32 {
    2
}
fn default_seed() -> u32 {
    0x5150_2026
}

fn parse_viewport(raw: &str) -> Result<(u32, u32)> {
    let norm = raw.trim().to_ascii_lowercase();
    let Some((w_str, h_str)) = norm.split_once('x') else {
        return Err(CliError::args(format!(
            "invalid --viewport `{raw}`: expected WIDTHxHEIGHT (for example 2560x1440)"
        )));
    };
    let w: u32 = w_str
        .parse()
        .map_err(|_| CliError::args(format!("invalid viewport width in `{raw}`")))?;
    let h: u32 = h_str
        .parse()
        .map_err(|_| CliError::args(format!("invalid viewport height in `{raw}`")))?;
    if !(64..=16384).contains(&w) || !(64..=16384).contains(&h) {
        return Err(CliError::args(format!(
            "viewport {w}x{h} outside supported range 64..=16384"
        )));
    }
    Ok((w, h))
}

fn resolve_runtime_profile(channel: &str, locale: &str) -> Result<RuntimeProfile> {
    let spec = resolve_channel(channel).map_err(|e| CliError::args(e.to_string()))?;
    let (build_version, build_number, iface) = match spec.id {
        lychee_core::ChannelId::Retail
        | lychee_core::ChannelId::Ptr
        | lychee_core::ChannelId::Ptr2
        | lychee_core::ChannelId::Beta => ("12.1.7", 71319, 120_107),
        lychee_core::ChannelId::Classic
        | lychee_core::ChannelId::ClassicPtr
        | lychee_core::ChannelId::ClassicBeta => ("5.5.4", 71317, 50_504),
        lychee_core::ChannelId::Titan => ("3.80.2", 71312, 38_002),
        lychee_core::ChannelId::Forever => ("1.60.1", 71346, 16_001),
        lychee_core::ChannelId::ClassicEra | lychee_core::ChannelId::ClassicEraPtr => {
            ("1.15.9", 71313, 11_509)
        }
        lychee_core::ChannelId::Anniversary => ("2.5.6", 71321, 20_506),
    };
    Ok(RuntimeProfile::from_channel_spec(
        &spec,
        build_version,
        build_number,
        iface,
        locale,
        AlignmentLevel::InterfaceOnly,
    ))
}

fn parse_actions(
    actions_json: Option<&str>,
    actions_file: Option<&Path>,
) -> Result<Vec<AdminAction>> {
    if let (Some(_), Some(_)) = (actions_json, actions_file) {
        return Err(CliError::args(
            "provide at most one of --actions-json or --actions-file",
        ));
    }
    if let Some(raw) = actions_json {
        return serde_json::from_str(raw)
            .map_err(|e| CliError::args(format!("invalid --actions-json: {e}")));
    }
    if let Some(path) = actions_file {
        let content = fs::read_to_string(path)
            .map_err(|e| path_io_error("--actions-file", path, e, "Check the JSON file path."))?;
        return serde_json::from_str(&content)
            .map_err(|e| CliError::args(format!("invalid --actions-file JSON: {e}")));
    }
    Ok(Vec::new())
}

fn check_windows_runtime() -> BTreeMap<String, bool> {
    let mut map = BTreeMap::new();
    let sys32 = Path::new(r"C:\Windows\System32");
    map.insert("d3dcompiler_47.dll".to_owned(), sys32.join("d3dcompiler_47.dll").is_file());
    map.insert("icu.dll".to_owned(), sys32.join("icu.dll").is_file());
    map.insert("d3d10warp.dll".to_owned(), sys32.join("d3d10warp.dll").is_file());
    map.insert("simhei.ttf".to_owned(), Path::new(r"C:\Windows\Fonts\simhei.ttf").is_file());
    map.insert("segoeui.ttf".to_owned(), Path::new(r"C:\Windows\Fonts\segoeui.ttf").is_file());
    map
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_output(path, |writer| -> std::io::Result<()> { writer.write_all(bytes) })?;
    Ok(())
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn validated_output(path: &Path) -> Result<PathBuf> {
    let roots = detected_game_roots(path)?;
    Ok(safe_output_path(path, &roots)?)
}

fn prepare(input: PrepareInput) -> Result<PrepareOutput> {
    let viewport = parse_viewport(&input.viewport)?;
    if !(0.25..=4.0).contains(&input.ui_scale) {
        return Err(CliError::args("--ui-scale must be between 0.25 and 4.0"));
    }
    let profile = resolve_runtime_profile(&input.channel, &input.locale)?;
    let cache_dir = default_emulate_cache_dir()?;
    let state_dir = default_emulate_state_dir()?;
    fs::create_dir_all(&cache_dir)?;
    fs::create_dir_all(&state_dir)?;

    let mut roots: Vec<String> = detected_game_roots(&cache_dir)
        .unwrap_or_default()
        .into_iter()
        .map(|p| display_path(&p))
        .collect();
    if let Some(ref custom) = input.client {
        roots.insert(0, display_path(custom));
    }
    let checks = check_windows_runtime();
    let ready = checks.get("d3dcompiler_47.dll").copied().unwrap_or(false)
        && checks.get("icu.dll").copied().unwrap_or(false)
        && checks.get("d3d10warp.dll").copied().unwrap_or(false);

    Ok(PrepareOutput {
        evidence_kind: EvidenceKind::Emulated,
        profile,
        viewport,
        ui_scale: input.ui_scale,
        cache_dir: display_path(&cache_dir),
        state_dir: display_path(&state_dir),
        detected_game_roots: roots,
        runtime_checks: checks,
        render_enabled: cfg!(feature = "emulate-render"),
        gui_enabled: cfg!(feature = "emulate-gui"),
        ready,
    })
}

fn build_session_from_args(
    addons: &[PathBuf],
    toc: Option<&Path>,
    channel: &str,
    viewport_str: &str,
    ui_scale: f32,
    locale: &str,
    seed: u32,
) -> Result<EmulateSession> {
    let (viewport_width, viewport_height) = parse_viewport(viewport_str)?;
    if !(0.25..=4.0).contains(&ui_scale) {
        return Err(CliError::args("--ui-scale must be between 0.25 and 4.0"));
    }
    let profile = resolve_runtime_profile(channel, locale)?;
    let config = SessionConfig {
        profile,
        viewport_width,
        viewport_height,
        ui_scale,
        instruction_budget: Some(200_000_000),
        deterministic_seed: seed,
    };
    let mut session = EmulateSession::new(config, None, None)
        .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?;
    for (idx, addon) in addons.iter().enumerate() {
        let explicit_toc = if idx == 0 { toc } else { None };
        session
            .load_addon_dir(addon, explicit_toc)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    session
        .fire_startup_events()
        .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    Ok(session)
}

fn run(input: RunInput) -> Result<RunOutput> {
    // Strictly stdout-only, mutating = false: NEVER writes any file to disk.
    let mut session = build_session_from_args(
        &input.addons,
        input.toc.as_deref(),
        &input.channel,
        &input.viewport,
        input.ui_scale,
        &input.locale,
        input.seed,
    )?;
    if let Some(ref slash) = input.slash {
        let handled = session
            .run_slash_command(slash, &input.slash_args)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
        if !handled {
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                format!("slash command `{slash}` is not registered by any loaded addon"),
            ));
        }
    }
    let eval_result = if let Some(ref code) = input.eval {
        Some(
            session
                .eval_addon_lua(code)
                .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?,
        )
    } else {
        None
    };
    let actions = parse_actions(input.actions_json.as_deref(), input.actions_file.as_deref())?;
    let receipt = if actions.is_empty() {
        None
    } else {
        Some(
            session
                .apply_actions(&actions)
                .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?,
        )
    };
    if input.frames > 0 {
        session
            .step_frames(input.frames)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }

    Ok(RunOutput {
        evidence_kind: EvidenceKind::Emulated,
        status: session.status(),
        eval_result,
        receipt,
        prints: session.prints(),
        lua_errors: session.lua_errors(),
        coverage: session.coverage(),
    })
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionDescriptor {
    session_id: String,
    pid: u32,
    creation_time: u64,
    pipe_name: String,
    headed: bool,
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct HostLaunchSpec {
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
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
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

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn session_state_path(sid: &str) -> Result<PathBuf> {
    validate_session_id(sid)?;
    Ok(default_emulate_state_dir()?.join(format!("{sid}.json")))
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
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

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn start(input: StartInput) -> Result<StartOutput> {
    use lychee_emulate_win::ipc::{self, SpawnMode, spawn_host};

    if input.headed && !cfg!(feature = "emulate-gui") {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "headed window requires the `emulate-gui` feature",
        ));
    }
    let _ = parse_viewport(&input.viewport)?;
    let _ = resolve_runtime_profile(&input.channel, &input.locale)?;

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

    let state_dir = default_emulate_state_dir()?;
    fs::create_dir_all(&state_dir)?;
    let launch_path = state_dir.join(format!("{session_id}.launch.json"));
    let launch = HostLaunchSpec {
        session_id: session_id.clone(),
        addons: input.addons,
        toc: input.toc,
        channel: input.channel,
        viewport: input.viewport,
        ui_scale: input.ui_scale,
        locale: input.locale,
        adapter: input.adapter,
        headed: input.headed,
        watch: input.watch,
        seed: input.seed,
    };
    write_atomic(
        &launch_path,
        &serde_json::to_vec(&launch).map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?,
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

    // Wait up to 8 seconds for the detached host's hardened Named Pipe to come ready.
    let deadline = Instant::now() + Duration::from_secs(8);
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
        if Instant::now() >= deadline {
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

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
fn start(_input: StartInput) -> Result<StartOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "detached session hosting requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn send_pipe_request(desc: &SessionDescriptor, req: &lychee_emulate_win::ipc::Request) -> Result<Value> {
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

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn apply(input: ApplyInput) -> Result<ApplyOutput> {
    use lychee_emulate_win::ipc::{Reply, Request};

    if input.request_id.trim().is_empty() {
        return Err(CliError::args("--request-id must not be empty"));
    }
    let desc = load_descriptor(&input.session)?;
    let actions = parse_actions(input.actions_json.as_deref(), input.actions_file.as_deref())?;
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

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
fn apply(_input: ApplyInput) -> Result<ApplyOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate apply` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

fn inspect(input: InspectInput) -> Result<InspectOutput> {
    if matches!(input.kind, InspectKind::Doctor) {
        let checks = check_windows_runtime();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let payload = json!({
            "platform": "windows-x64-msvc",
            "render_enabled": cfg!(feature = "emulate-render"),
            "gui_enabled": cfg!(feature = "emulate-gui"),
            "runtime_checks": checks,
            "detected_game_roots": detected_game_roots(&cwd).unwrap_or_default().into_iter().map(|p| display_path(&p)).collect::<Vec<_>>(),
            "cache_dir": default_emulate_cache_dir().ok().map(|p| display_path(&p)),
            "state_dir": default_emulate_state_dir().ok().map(|p| display_path(&p)),
        });
        return Ok(InspectOutput {
            evidence_kind: EvidenceKind::Emulated,
            kind: InspectKind::Doctor,
            payload,
        });
    }

    #[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
    {
        use lychee_emulate_win::ipc::Request;

        let Some(ref sid) = input.session else {
            return Err(CliError::args(
                "--session is required for `emulate inspect` unless --kind doctor",
            ));
        };
        let desc = load_descriptor(sid)?;
        let kind_str = serde_json::to_value(input.kind)
            .ok()
            .and_then(|v| v.as_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "status".to_owned());
        let req = Request {
            request_id: "__inspect".to_owned(),
            if_revision: None,
            payload: json!({
                "cmd": "inspect",
                "kind": kind_str,
                "target": input.target,
                "x": input.x,
                "y": input.y,
                "probe": input.probe,
            }),
        };
        let resp = send_pipe_request(&desc, &req)?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                err.to_owned(),
            ));
        }
        Ok(InspectOutput {
            evidence_kind: EvidenceKind::Emulated,
            kind: input.kind,
            payload: resp.get("data").cloned().unwrap_or(Value::Null),
        })
    }

    #[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
    {
        Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "session inspection requires the `emulate-render` feature on Windows x64 MSVC",
        ))
    }
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn resolve_font_bytes(explicit: Option<&Path>) -> Result<(Vec<u8>, String)> {
    let candidates: Vec<PathBuf> = if let Some(p) = explicit {
        vec![p.to_path_buf()]
    } else {
        vec![
            PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
            PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\segoeui.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\arial.ttf"),
        ]
    };
    for path in candidates {
        if path.is_file() {
            let bytes = fs::read(&path)?;
            let hash = blake3::hash(&bytes).to_hex().to_string();
            return Ok((bytes, hash));
        }
    }
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "no usable TrueType font found; pass --font <path.ttf>",
    ))
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn resolve_addon_texture_path(
    wow_path: &str,
    addon_roots: &BTreeMap<String, PathBuf>,
) -> Option<PathBuf> {
    let norm = wow_path.replace('/', "\\");
    let lower = norm.to_ascii_lowercase();
    let prefix = "interface\\addons\\";
    let rest = if lower.starts_with(prefix) {
        &norm[prefix.len()..]
    } else {
        return None;
    };
    let (addon_name, rel) = rest.split_once('\\')?;
    let root = addon_roots
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(addon_name))
        .map(|(_, v)| v)?;
    let rel_path = rel.replace('\\', "/");
    let direct = root.join(&rel_path);
    if direct.is_file() {
        return Some(direct);
    }
    for ext in ["png", "tga"] {
        let with_ext = root.join(format!("{rel_path}.{ext}"));
        if with_ext.is_file() {
            return Some(with_ext);
        }
    }
    None
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn render_scene_and_write_atomic(
    scene: &lychee_emulate::FrameScene,
    status: &SessionStatus,
    addon_roots: &BTreeMap<String, PathBuf>,
    adapter: AdapterChoice,
    font_override: Option<&Path>,
    out_png: &Path,
    out_manifest: &Path,
) -> Result<CaptureManifest> {
    use lychee_emulate_win::adapter::{align_text_runs_with_renderer, to_render_scene};
    use lychee_emulate_win::render::{D3D11UiRenderer, RendererAdapter};
    use lychee_emulate_win::scene::{GpuTextureUpload, TextureMips};

    let safe_png = validated_output(out_png)?;
    let safe_manifest = validated_output(out_manifest)?;

    let gpu_adapter = match adapter {
        AdapterChoice::Warp => RendererAdapter::Warp,
        AdapterChoice::Hardware => RendererAdapter::Hardware,
        AdapterChoice::Auto => RendererAdapter::Auto,
    };
    let size = [scene.physical_viewport.0, scene.physical_viewport.1];
    let mut renderer = D3D11UiRenderer::new(size, gpu_adapter).map_err(|e| {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("failed to create D3D11 renderer: {e}"),
        )
    })?;

    // Upload real addon textures (PNG/TGA) referenced by `scene.texture_table`; fallback to 1x1 white if unresolved.
    for (idx, wow_path) in scene.texture_table.iter().enumerate() {
        let srv_id = (idx + 1) as u32;
        let upload = if let Some(disk_path) = resolve_addon_texture_path(wow_path, addon_roots)
            && let Ok(img) = image::open(&disk_path)
        {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            GpuTextureUpload::Rgba8(TextureMips {
                size: [w, h],
                levels: vec![rgba.into_raw()],
            })
        } else {
            GpuTextureUpload::Rgba8(TextureMips {
                size: [1, 1],
                levels: vec![vec![255, 255, 255, 255]],
            })
        };
        renderer.upload(srv_id, &upload).map_err(|e| {
            CliError::new(
                ExitCode::Internal,
                format!("texture upload failed for `{wow_path}`: {e}"),
            )
        })?;
    }

    let (font_bytes, font_hash) = resolve_font_bytes(font_override)?;
    let mut win_scene = to_render_scene(scene);
    // Register every referenced font_key in the in-memory DirectWrite collection.
    let mut loaded_keys = std::collections::BTreeSet::new();
    for tr in &win_scene.text {
        if loaded_keys.insert(tr.font_key.clone()) {
            renderer.load_font(&tr.font_key, &font_bytes).map_err(|e| {
                CliError::new(
                    ExitCode::CapabilityOrEnv,
                    format!("DirectWrite load_font failed for `{}`: {e}", tr.font_key),
                )
            })?;
        }
    }
    align_text_runs_with_renderer(scene, &mut win_scene, &renderer);

    renderer.render(&win_scene).map_err(|e| {
        CliError::new(ExitCode::Internal, format!("D3D11 render failed: {e}"))
    })?;
    let rgba = renderer.readback_rgba8().map_err(|e| {
        CliError::new(ExitCode::Internal, format!("D3D11 readback failed: {e}"))
    })?;

    let mut png_bytes = Vec::new();
    {
        let mut cursor = std::io::Cursor::new(&mut png_bytes);
        image::write_buffer_with_format(
            &mut cursor,
            &rgba,
            size[0],
            size[1],
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| CliError::new(ExitCode::Internal, format!("PNG encode failed: {e}")))?;
    }
    let pixel_sha256 = blake3::hash(&rgba).to_hex().to_string();

    // TLA+ `ScreenshotManifestNeverTorn`: write PNG atomically FIRST, then manifest atomically SECOND.
    write_atomic(&safe_png, &png_bytes)?;

    let manifest = CaptureManifest {
        evidence_kind: EvidenceKind::Emulated,
        build: format!(
            "{}.{}",
            status.profile.build_version, status.profile.build_number
        ),
        viewport: size,
        ui_scale: status.ui_scale,
        font_hash,
        generation: scene.generation,
        revision: scene.revision,
        scene_hash: scene.deterministic_hash(),
        world_hash: status.world_hash.clone(),
        pixel_sha256,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?;
    write_atomic(&safe_manifest, &manifest_bytes)?;
    Ok(manifest)
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn default_manifest_path(png_path: &Path) -> PathBuf {
    let mut os = png_path.as_os_str().to_os_string();
    os.push(".manifest.json");
    PathBuf::from(os)
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn screenshot(input: ScreenshotInput) -> Result<ScreenshotOutput> {
    use lychee_emulate_win::ipc::Request;

    let manifest_path = input
        .manifest_out
        .clone()
        .unwrap_or_else(|| default_manifest_path(&input.out));

    if let Some(ref sid) = input.session {
        if !input.addons.is_empty() {
            return Err(CliError::args(
                "cannot combine --session with --addon on `emulate screenshot`",
            ));
        }
        let safe_png = validated_output(&input.out)?;
        let safe_manifest = validated_output(&manifest_path)?;
        let desc = load_descriptor(sid)?;
        let req = Request {
            request_id: "__screenshot".to_owned(),
            if_revision: None,
            payload: json!({
                "cmd": "screenshot",
                "out": safe_png,
                "manifest_out": safe_manifest,
                "adapter": input.adapter,
                "font": input.font,
            }),
        };
        let resp = send_pipe_request(&desc, &req)?;
        if let Some(err) = resp.get("error").and_then(Value::as_str) {
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                err.to_owned(),
            ));
        }
        let manifest: CaptureManifest = serde_json::from_value(
            resp.get("data")
                .cloned()
                .ok_or_else(|| CliError::protocol("missing manifest in screenshot response"))?,
        )
        .map_err(|e| CliError::protocol(format!("invalid capture manifest: {e}")))?;
        return Ok(ScreenshotOutput {
            evidence_kind: EvidenceKind::Emulated,
            png_path: display_path(&safe_png),
            manifest_path: display_path(&safe_manifest),
            manifest,
        });
    }

    if input.addons.is_empty() {
        return Err(CliError::args(
            "provide either --session <id> or --addon <path> for `emulate screenshot`",
        ));
    }
    let mut session = build_session_from_args(
        &input.addons,
        input.toc.as_deref(),
        &input.channel,
        &input.viewport,
        input.ui_scale,
        &input.locale,
        default_seed(),
    )?;
    if let Some(ref slash) = input.slash {
        let _ = session
            .run_slash_command(slash, "")
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    let actions = parse_actions(input.actions_json.as_deref(), None)?;
    if !actions.is_empty() {
        let _ = session
            .apply_actions(&actions)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    if let Some(ref code) = input.eval {
        let _ = session
            .eval_addon_lua(code)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    session
        .step_frames(12)
        .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;

    let status = session.status();
    let scene = session.snapshot_scene();
    let addon_roots = session.addon_roots();
    let manifest = render_scene_and_write_atomic(
        &scene,
        &status,
        &addon_roots,
        input.adapter,
        input.font.as_deref(),
        &input.out,
        &manifest_path,
    )?;

    Ok(ScreenshotOutput {
        evidence_kind: EvidenceKind::Emulated,
        png_path: display_path(&input.out),
        manifest_path: display_path(&manifest_path),
        manifest,
    })
}

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
fn screenshot(_input: ScreenshotInput) -> Result<ScreenshotOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate screenshot` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn visual_diff(input: VisualDiffInput) -> Result<VisualDiffOutput> {
    use lychee_emulate_win::scene::RenderFingerprint;
    use lychee_emulate_win::visual_diff::{Comparison, Region, RegionKind, compare};

    let ref_m_path = input
        .reference_manifest
        .unwrap_or_else(|| default_manifest_path(&input.reference));
    let cand_m_path = input
        .candidate_manifest
        .unwrap_or_else(|| default_manifest_path(&input.candidate));

    let ref_manifest: CaptureManifest = serde_json::from_slice(
        &fs::read(&ref_m_path)
            .map_err(|e| path_io_error("--reference-manifest", &ref_m_path, e, "Missing manifest."))?,
    )
    .map_err(|e| CliError::protocol(format!("invalid reference manifest: {e}")))?;
    let cand_manifest: CaptureManifest = serde_json::from_slice(
        &fs::read(&cand_m_path)
            .map_err(|e| path_io_error("--candidate-manifest", &cand_m_path, e, "Missing manifest."))?,
    )
    .map_err(|e| CliError::protocol(format!("invalid candidate manifest: {e}")))?;

    let ref_img = image::open(&input.reference)
        .map_err(|e| CliError::args(format!("cannot open --reference PNG: {e}")))?
        .to_rgba8();
    let cand_img = image::open(&input.candidate)
        .map_err(|e| CliError::args(format!("cannot open --candidate PNG: {e}")))?
        .to_rgba8();

    let ref_fp = RenderFingerprint {
        build: ref_manifest.build,
        viewport: ref_manifest.viewport,
        ui_scale: ref_manifest.ui_scale,
        font_hash: ref_manifest.font_hash,
    };
    let cand_fp = RenderFingerprint {
        build: cand_manifest.build,
        viewport: cand_manifest.viewport,
        ui_scale: cand_manifest.ui_scale,
        font_hash: cand_manifest.font_hash,
    };

    #[derive(Deserialize)]
    struct RegionInput {
        rect: [u32; 4],
        kind: String,
    }
    let regions: Vec<Region> = if let Some(ref rf) = input.regions_file {
        let items: Vec<RegionInput> = serde_json::from_slice(
            &fs::read(rf).map_err(|e| path_io_error("--regions-file", rf, e, "Check path."))?,
        )
        .map_err(|e| CliError::args(format!("invalid --regions-file: {e}")))?;
        items
            .into_iter()
            .map(|r| {
                let kind = match r.kind.as_str() {
                    "flat" => RegionKind::Flat,
                    "geometry_edge" => RegionKind::GeometryEdge,
                    "text_edge" => RegionKind::TextEdge,
                    "outside_scissor" => RegionKind::OutsideScissor,
                    _ => RegionKind::Flat,
                };
                Region { rect: r.rect, kind }
            })
            .collect()
    } else {
        vec![Region {
            rect: [0, 0, ref_img.width(), ref_img.height()],
            kind: RegionKind::Flat,
        }]
    };

    let dynamic: Vec<[u32; 4]> = if let Some(ref df) = input.dynamic_file {
        serde_json::from_slice(
            &fs::read(df).map_err(|e| path_io_error("--dynamic-file", df, e, "Check path."))?,
        )
        .map_err(|e| CliError::args(format!("invalid --dynamic-file: {e}")))?
    } else {
        Vec::new()
    };

    let comparison = compare((&ref_fp, &ref_img), (&cand_fp, &cand_img), &regions, &dynamic)
        .map_err(|e| CliError::args(e.to_string()))?;

    match comparison {
        Comparison::Incomparable => Ok(VisualDiffOutput {
            evidence_kind: EvidenceKind::Emulated,
            comparable: false,
            passed: false,
            regions: Vec::new(),
            heatmap_path: None,
        }),
        Comparison::Comparable {
            regions: diffs,
            heatmap,
        } => {
            let mut all_passed = true;
            let mut reports = Vec::with_capacity(diffs.len());
            for d in diffs {
                let (kind_name, tol) = match d.kind {
                    RegionKind::Flat => ("flat", 0.001),
                    RegionKind::GeometryEdge => ("geometry_edge", 0.005),
                    RegionKind::TextEdge => ("text_edge", 0.015),
                    RegionKind::OutsideScissor => ("outside_scissor", 0.0),
                };
                let rate = d.mismatch_rate();
                let passed = if matches!(d.kind, RegionKind::OutsideScissor) {
                    d.different == 0
                } else {
                    rate <= tol
                };
                if !passed {
                    all_passed = false;
                }
                reports.push(VisualDiffRegionReport {
                    kind: kind_name.to_owned(),
                    compared: d.compared,
                    different: d.different,
                    mismatch_rate: rate,
                    tolerance: tol,
                    passed,
                });
            }

            let heatmap_path = if let Some(ref out) = input.heatmap {
                let safe = validated_output(out)?;
                let mut buf = Vec::new();
                {
                    let mut cursor = std::io::Cursor::new(&mut buf);
                    image::write_buffer_with_format(
                        &mut cursor,
                        heatmap.as_raw(),
                        heatmap.width(),
                        heatmap.height(),
                        image::ColorType::Rgba8,
                        image::ImageFormat::Png,
                    )
                    .map_err(|e| CliError::new(ExitCode::Internal, format!("heatmap PNG failed: {e}")))?;
                }
                write_atomic(&safe, &buf)?;
                Some(display_path(&safe))
            } else {
                None
            };

            Ok(VisualDiffOutput {
                evidence_kind: EvidenceKind::Emulated,
                comparable: true,
                passed: all_passed,
                regions: reports,
                heatmap_path,
            })
        }
    }
}

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
fn visual_diff(_input: VisualDiffInput) -> Result<VisualDiffOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate visual-diff` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

fn import_live(input: ImportInput) -> Result<ImportOutput> {
    if input.emit_probe.is_none() && input.from_json.is_none() {
        return Err(CliError::args(
            "provide either --emit-probe <unit> or --from-json <envelope.json>",
        ));
    }
    if let Some(unit) = input.emit_probe {
        if unit.is_empty()
            || !unit
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(CliError::args(format!("invalid unit token `{unit}`")));
        }
        let probe = format!(
            "return {{ unit = '{unit}', health = UnitHealth('{unit}'), maxHealth = UnitHealthMax('{unit}'), power = UnitPower('{unit}'), maxPower = UnitPowerMax('{unit}'), inCombat = InCombatLockdown(), uiScale = GetCVar('uiScale') }}"
        );
        return Ok(ImportOutput {
            evidence_kind: EvidenceKind::Emulated,
            provenance: DataProvenance::LiveProbeFact,
            probe_lua: Some(probe),
            actions: Vec::new(),
            warnings: vec![
                "Execute this read-only Lua probe via `lycheedev live exec` and pass the saved JSON output back to `lycheedev emulate import --from-json`.".to_owned(),
            ],
        });
    }

    let path = input.from_json.expect("checked above");
    let raw = fs::read_to_string(&path)
        .map_err(|e| path_io_error("--from-json", &path, e, "Check the saved JSON envelope path."))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| CliError::protocol(format!("invalid JSON envelope: {e}")))?;

    // Accept either a full `lycheedev.result.v2` envelope or a raw probe data object.
    let probe = val
        .get("data")
        .and_then(|d| d.get("result").or(Some(d)))
        .unwrap_or(&val);

    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let unit = probe
        .get("unit")
        .and_then(Value::as_str)
        .unwrap_or("player")
        .to_owned();

    if let (Some(hp), Some(max_hp)) = (
        probe.get("health").and_then(Value::as_i64),
        probe.get("maxHealth").and_then(Value::as_i64),
    ) {
        actions.push(AdminAction::SetUnitHealth {
            unit: unit.clone(),
            current: hp,
            max: max_hp,
        });
    }
    if let (Some(pw), Some(max_pw)) = (
        probe.get("power").and_then(Value::as_i64),
        probe.get("maxPower").and_then(Value::as_i64),
    ) {
        actions.push(AdminAction::SetUnitPower {
            unit: unit.clone(),
            power_type: 0,
            current: pw,
            max: max_pw,
        });
    }
    if let Some(combat) = probe.get("inCombat").and_then(Value::as_bool) {
        actions.push(AdminAction::SetCombat { in_combat: combat });
    }
    if let Some(scale) = probe.get("uiScale").and_then(Value::as_str) {
        actions.push(AdminAction::SetCVar {
            name: "uiScale".to_owned(),
            value: scale.to_owned(),
        });
    }
    if actions.is_empty() {
        warnings.push("No recognized unit/combat/uiScale fields found in input JSON.".to_owned());
    }

    Ok(ImportOutput {
        evidence_kind: EvidenceKind::Emulated,
        provenance: DataProvenance::LiveProbeFact,
        probe_lua: None,
        actions,
        warnings,
    })
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn stop(input: StopInput) -> Result<StopOutput> {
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
        Ok(_) => true,
        Err(_) if input.force => true,
        Err(e) => return Err(e),
    };
    let _ = fs::remove_file(&desc_path);
    let _ = fs::remove_file(
        default_emulate_state_dir()?.join(format!("{}.launch.json", input.session)),
    );
    Ok(StopOutput {
        evidence_kind: EvidenceKind::Emulated,
        session_id: input.session,
        stopped,
        pid: desc.pid,
    })
}

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
fn stop(_input: StopInput) -> Result<StopOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate stop` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

// ---------------------------------------------------------------------------
// Detached host server entrypoint (`__emulate-host-serve <launch.json>`)
// ---------------------------------------------------------------------------

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
pub(crate) fn serve_host_args(args: &[OsString]) -> ExitCode {
    use lychee_emulate_win::ipc::{PipeServer, Request, SessionJournal, read_frame, write_frame};

    let Some(launch_path) = args.first().map(PathBuf::from) else {
        return ExitCode::InvalidArgs;
    };
    let Ok(bytes) = fs::read(&launch_path) else {
        return ExitCode::CapabilityOrEnv;
    };
    let Ok(spec) = serde_json::from_slice::<HostLaunchSpec>(&bytes) else {
        return ExitCode::InvalidInputOrProtocol;
    };
    let Ok(mut session) = build_session_from_args(
        &spec.addons,
        spec.toc.as_deref(),
        &spec.channel,
        &spec.viewport,
        spec.ui_scale,
        &spec.locale,
        spec.seed,
    ) else {
        return ExitCode::ExternalOrBusinessFailure;
    };
    let Ok(mut server) = PipeServer::bind(&spec.session_id) else {
        return ExitCode::CapabilityOrEnv;
    };
    let mut journal = SessionJournal::default();

    loop {
        let Ok(mut conn) = server.accept() else {
            continue;
        };
        let req = match read_frame::<_, Request>(conn.stream()) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let cmd = req
            .payload
            .get("cmd")
            .and_then(Value::as_str)
            .unwrap_or("");
        match cmd {
            "shutdown" => {
                let _ = write_frame(conn.stream(), &json!({ "ok": true }));
                let _ = conn.finish();
                break;
            }
            "inspect" => {
                let resp = handle_host_inspect(&mut session, &req.payload);
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
            }
            "screenshot" => {
                let resp = handle_host_screenshot(&session, &req.payload);
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
            }
            "apply" => {
                let resp = match journal.apply(req, |payload| {
                    execute_host_apply(&mut session, payload).map_err(std::io::Error::other)
                }) {
                    Ok(reply) => json!({ "reply": reply }),
                    Err(e) => json!({ "error": e.to_string() }),
                };
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
            }
            _ => {
                let _ = write_frame(conn.stream(), &json!({ "error": "unknown host command" }));
                let _ = conn.finish();
            }
        }
    }
    ExitCode::Complete
}

#[cfg(not(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc")))]
pub(crate) fn serve_host_args(_args: &[OsString]) -> ExitCode {
    ExitCode::CapabilityOrEnv
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn execute_host_apply(session: &mut EmulateSession, payload: &Value) -> std::result::Result<Value, String> {
    if payload.get("reload").and_then(Value::as_bool).unwrap_or(false) {
        let _ = session.reload_atomic().map_err(|e| e.to_string())?;
    }
    if let Some(slash) = payload.get("slash").and_then(Value::as_str) {
        let args = payload
            .get("slash_args")
            .and_then(Value::as_str)
            .unwrap_or("");
        let ok = session
            .run_slash_command(slash, args)
            .map_err(|e| e.to_string())?;
        if !ok {
            return Err(format!("slash command `{slash}` not registered"));
        }
    }
    let eval_result = if let Some(code) = payload.get("eval").and_then(Value::as_str) {
        Some(session.eval_addon_lua(code).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let actions: Vec<AdminAction> = payload
        .get("actions")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let receipt = session
        .apply_actions(&actions)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "receipt": receipt,
        "eval_result": eval_result,
    }))
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn handle_host_inspect(session: &mut EmulateSession, payload: &Value) -> Value {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("status");
    match kind {
        "status" => json!({ "data": session.status() }),
        "frames" => {
            let frames: Vec<FrameSummary> = session.frames_summary();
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
        "state" => {
            let state: WorldState = session.world_state();
            json!({ "data": state })
        }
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
            let trace: Vec<EventRecord> = session.event_trace();
            json!({ "data": { "hash": session.event_trace_hash(), "events": trace } })
        }
        "coverage" => json!({ "data": session.coverage() }),
        other => json!({ "error": format!("unsupported inspect kind `{other}`") }),
    }
}

#[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
fn handle_host_screenshot(session: &EmulateSession, payload: &Value) -> Value {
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
    let font = payload.get("font").and_then(Value::as_str).map(PathBuf::from);
    let status = session.status();
    let scene = session.snapshot_scene();
    let addon_roots = session.addon_roots();
    match render_scene_and_write_atomic(
        &scene,
        &status,
        &addon_roots,
        adapter,
        font.as_deref(),
        Path::new(out_str),
        Path::new(manifest_str),
    ) {
        Ok(manifest) => json!({ "data": manifest }),
        Err(e) => json!({ "error": e.message }),
    }
}
