mod cache;
use cache::{ClientDataProvider, UI_DBDS, WORLD_DBDS};

macro_rules! windows_render_items {
    ($($item:item)*) => { $(
        #[cfg(all(feature = "emulate-render", windows, target_arch = "x86_64", target_env = "msvc"))]
        $item
    )* };
}

windows_render_items! {
    mod assets;
    mod host;
    use cache::open_asset_casc;
    pub(crate) use host::serve_host_args;
    use host::{apply, start, stop};
    use render::*;
    #[cfg(feature = "emulate-gui")]
    mod overlay;
    #[cfg(feature = "emulate-gui")]
    mod sound;
    #[cfg(test)]
    mod minimap_warp_tests;
    #[cfg(test)]
    mod phase3_boot_tests;
}
mod source;
mod wtf;
use lychee_emulate::{
    AdminAction, ApplyReceipt, CoverageSummary, DataProvenance, EmulateSession, RuntimeProfile,
    SessionConfig, SessionStatus,
};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use clap::{Args, ValueEnum};
use lychee_core::{
    EvidenceKind, ExitCode, default_emulate_cache_dir, default_emulate_state_dir,
    detected_game_roots, display_path, resolve_channel,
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
        "--addon addon --slash /dev", "--addon addon --import-wtf copied/WTF --wtf-account Demo --wtf-character Realm/Hero --saved-vars sandbox";

    /// Start a detached local emulate session listening on a hardened Named Pipe.
    "start" Start(StartInput) -> StartOutput, true, start,
        "--addon addon --channel retail", "--addon addon --headed --watch --fstack --audio --import-wtf copied/WTF --saved-vars sandbox --scenario raid-demo";

    /// Apply an idempotent transaction batch, slash command, Lua eval, or atomic reload to a session.
    "apply" Apply(ApplyInput) -> ApplyOutput, true, apply,
        "--session demo --request-id req-1 --slash /dev", "--session demo --request-id req-2 --reload";

    /// Inspect prerequisites or the action catalog offline, or query a running session.
    "inspect" Inspect(InspectInput) -> InspectOutput, false, inspect,
        "--kind actions", "--session demo --kind status";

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

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
enum ScenarioChoice {
    #[default]
    None,
    CombatDemo,
    PartyDemo,
    RaidDemo,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum InspectKind {
    #[default]
    Doctor,
    Actions,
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
struct DisplayInput {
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
    #[command(flatten)]
    #[serde(flatten)]
    display: DisplayInput,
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

#[derive(Clone, Copy, Debug, Default, ValueEnum, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum BlizzardUi {
    #[default]
    Full,
    Core,
    Minimal,
}

impl From<BlizzardUi> for lychee_emulate::BlizzardBootMode {
    fn from(value: BlizzardUi) -> Self {
        match value {
            BlizzardUi::Full => Self::FullGame,
            BlizzardUi::Core => Self::CoreClosure,
            BlizzardUi::Minimal => Self::OfflineMinimal,
        }
    }
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RunInput {
    #[command(flatten)]
    #[serde(flatten)]
    wtf: wtf::WtfImport,
    /// Read sandbox SavedVariables after --import-wtf. This headless run never flushes them.
    #[arg(long, value_name = "DIR")]
    saved_vars: Option<PathBuf>,
    /// Blizzard UI startup set. An unbound channel uses the offline minimal UI.
    #[arg(long,value_enum,default_value_t=BlizzardUi::Full)]
    #[serde(default)]
    blizzard_ui: BlizzardUi,
    /// Addon directory or `.toc` file to load (repeatable). Omit to run the Base UI alone.
    #[arg(long = "addon")]
    #[serde(default)]
    addons: Vec<PathBuf>,
    /// Optional explicit `.toc` manifest for the first addon.
    #[arg(long)]
    toc: Option<PathBuf>,
    /// WoW channel alias.
    #[arg(long, default_value = "retail")]
    #[serde(default = "default_channel")]
    channel: String,
    #[command(flatten)]
    #[serde(flatten)]
    display: DisplayInput,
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
    /// JSON array of runtime actions, or `{ "initial": [...], "actions": [...] }` scenario plan.
    /// Discover all operations with `lycheedev emulate inspect --kind actions`.
    #[arg(long)]
    actions_json: Option<String>,
    /// Optional path to a JSON file containing an `AdminAction` array or `{ "initial", "actions" }` plan.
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
    snapshot_commit: Option<String>,
    evidence_kind: EvidenceKind,
    status: SessionStatus,
    eval_result: Option<String>,
    receipt: Option<ApplyReceipt>,
    prints: Vec<String>,
    lua_errors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sounds: Vec<lychee_emulate::RecordedSound>,
    coverage: CoverageSummary,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StartInput {
    #[command(flatten)]
    #[serde(flatten)]
    wtf: wtf::WtfImport,
    /// Read sandbox SavedVariables after --import-wtf and flush here on ReloadUI or graceful shutdown.
    #[arg(long, value_name = "DIR")]
    saved_vars: Option<PathBuf>,
    /// Show the frame stack under the cursor in the headed window (Ctrl+Shift+F or /fstack to toggle).
    #[arg(long)]
    #[serde(default)]
    fstack: bool,
    /// Play game and addon audio in the headed window using locally available assets.
    #[arg(long)]
    #[serde(default)]
    audio: bool,
    /// Run a combat loop, five-player Mythic+12 dungeon, or twenty-player Mythic raid in the headed window.
    #[arg(long, value_enum, default_value_t = ScenarioChoice::None)]
    #[serde(default)]
    scenario: ScenarioChoice,
    /// Blizzard UI startup set. An unbound channel uses the offline minimal UI.
    #[arg(long,value_enum,default_value_t=BlizzardUi::Full)]
    #[serde(default)]
    blizzard_ui: BlizzardUi,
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
    #[command(flatten)]
    #[serde(flatten)]
    display: DisplayInput,
    /// Render adapter for screenshots and headed window (defaults to `auto` when `--headed`, else `warp`).
    #[arg(long, value_enum)]
    #[serde(default)]
    adapter: Option<AdapterChoice>,
    /// Open a native Win32/D3D11 headed workbench window (requires `emulate-gui`).
    #[arg(long)]
    #[serde(default)]
    headed: bool,
    /// Watch addon directories for automatic atomic reload. Ctrl+Shift+R reloads the headed UI manually.
    #[arg(long)]
    #[serde(default)]
    watch: bool,
    /// Optional JSON scenario (`{ "initial": [...], "actions": [...] }` or action array) applied at start.
    #[arg(long)]
    actions_json: Option<String>,
    /// Optional path to a JSON file containing an action array or `{ "initial", "actions" }` plan.
    #[arg(long)]
    actions_file: Option<PathBuf>,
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
    /// JSON array of runtime actions, or `{ "initial": [...], "actions": [...] }` scenario plan.
    /// Discover all operations with `lycheedev emulate inspect --kind actions`.
    #[arg(long)]
    actions_json: Option<String>,
    /// Optional path to a JSON file containing an `AdminAction` array or `{ "initial", "actions" }` plan.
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
    /// Inspection view. Use actions for the complete AdminAction schema and examples.
    #[arg(long, value_enum, default_value_t = InspectKind::Doctor)]
    #[serde(default)]
    kind: InspectKind,
    /// Running session identifier (required for all kinds except `doctor` and `actions`).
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
    /// JSON array of admin actions for one-shot capture. See `lycheedev emulate inspect --kind actions`.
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
    #[serde(default)]
    missing_assets: Vec<MissingAsset>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
struct MissingAsset {
    texture: String,
    kind: AssetFailureKind,
    reason: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AssetFailureKind {
    Missing,
    Failed,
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

fn profile_for_source(
    source: &source::SnapshotSourceLayer,
    spec: &lychee_core::ChannelSpec,
    locale: &str,
    client: Option<&Path>,
) -> RuntimeProfile {
    let installed = client
        .map(Path::to_owned)
        .or_else(crate::cache::discover_wow_root)
        .and_then(|root| {
            lychee_data::casc::Local::read_build_info(&root, spec.cdn)
                .ok()
                .map(|(_, info)| info.version)
        });
    source.profile(spec, locale, installed.as_deref())
}

fn parse_action_plan(
    actions_json: Option<&str>,
    actions_file: Option<&Path>,
) -> Result<lychee_emulate::ActionPlan> {
    if let (Some(_), Some(_)) = (actions_json, actions_file) {
        return Err(CliError::args(
            "provide at most one of --actions-json or --actions-file",
        ));
    }
    let plan = if let Some(raw) = actions_json {
        lychee_emulate::ActionPlan::parse_json(raw)
            .map_err(|e| CliError::args(format!("invalid --actions-json: {e}")))?
    } else if let Some(path) = actions_file {
        let content = fs::read_to_string(path)
            .map_err(|e| path_io_error("--actions-file", path, e, "Check the JSON file path."))?;
        lychee_emulate::ActionPlan::parse_json(&content)
            .map_err(|e| CliError::args(format!("invalid --actions-file JSON: {e}")))?
    } else {
        lychee_emulate::ActionPlan::default()
    };
    plan.validate().map_err(CliError::args)?;
    Ok(plan)
}

impl From<lychee_emulate::session::SessionError> for CliError {
    fn from(error: lychee_emulate::session::SessionError) -> Self {
        Self::new(ExitCode::ExternalOrBusinessFailure, error.to_string())
    }
}

fn check_windows_runtime() -> BTreeMap<String, bool> {
    let windows = Path::new(r"C:\Windows");
    [
        "d3dcompiler_47.dll",
        "icu.dll",
        "d3d10warp.dll",
        "simhei.ttf",
        "segoeui.ttf",
    ]
    .into_iter()
    .map(|name| {
        let dir = if name.ends_with(".dll") {
            "System32"
        } else {
            "Fonts"
        };
        (name.to_owned(), windows.join(dir).join(name).is_file())
    })
    .collect()
}

fn prepare(input: PrepareInput) -> Result<PrepareOutput> {
    let viewport = parse_viewport(&input.display.viewport)?;
    if !(0.25..=4.0).contains(&input.display.ui_scale) {
        return Err(CliError::args("--ui-scale must be between 0.25 and 4.0"));
    }
    let spec = resolve_channel(&input.channel).map_err(|e| CliError::args(e.to_string()))?;
    let source = source::SnapshotSourceLayer::open(&crate::cache::cache_root()?, &spec)?;
    let profile = profile_for_source(
        &source,
        &spec,
        &input.display.locale,
        input.client.as_deref(),
    );
    let cache_dir = default_emulate_cache_dir()?;
    let state_dir = default_emulate_state_dir()?;
    for dir in [&cache_dir, &state_dir] {
        let safe = lychee_core::safe_output_path(dir, &detected_game_roots(dir)?)?;
        fs::create_dir_all(safe)?;
    }

    let mut roots: Vec<String> = detected_game_roots(&cache_dir)
        .unwrap_or_default()
        .into_iter()
        .map(|p| display_path(&p))
        .collect();
    if let Some(ref custom) = input.client {
        roots.insert(0, display_path(custom));
    }
    let mut checks = check_windows_runtime();
    checks.insert(
        "snapshot_api_catalog".into(),
        source.prepared_catalog(&cache_dir, &profile, true)?,
    );
    checks.insert(
        format!("snapshot:{}", spec.id.as_str()),
        source.snapshot_commit().is_some(),
    );

    // Best-effort warm up core emulate DB2 schemas + listfile in the managed cache when online.
    if let Ok(shared_cache) = crate::cache::cache_root() {
        let tables: std::collections::BTreeSet<_> =
            UI_DBDS.iter().chain(WORLD_DBDS).copied().collect();
        if !lychee_core::is_offline() {
            let _ = crate::run(async {
                let _ = lychee_data::remote::db2_file_id_map(&shared_cache).await;
                for table in &tables {
                    let _ = lychee_data::remote::ensure_dbd(
                        &shared_cache,
                        table,
                        lychee_data::remote::DbdRefresh::Cached,
                    )
                    .await;
                }
                Ok(())
            });
        }
        let dbd_dir = shared_cache.join("dbd");
        checks.insert(
            "listfile:db2-ids.json".to_owned(),
            shared_cache.join("listfile").join("db2-ids.json").is_file(),
        );
        for table in tables {
            checks.insert(
                format!("dbd:{table}"),
                dbd_dir.join(format!("{table}.dbd")).is_file(),
            );
        }
    }

    let provider = Arc::new(ClientDataProvider::at(
        &input.channel,
        &input.display.locale,
        input
            .client
            .clone()
            .or_else(crate::cache::discover_wow_root),
    ));
    if provider.has_root() {
        let ui = provider.ui().is_ok();
        let world = provider.world().is_ok();
        checks.insert("client_projections".into(), ui && world);
    }
    if source.snapshot_commit().is_some() {
        let mut session = boot_session(
            SessionBootArgs {
                wtf: None,
                saved_vars_dir: None,
                blizzard_ui: BlizzardUi::Full,
                addons: &[],
                toc: None,
                channel: &input.channel,
                viewport_str: &input.display.viewport,
                ui_scale: input.display.ui_scale,
                locale: &input.display.locale,
                seed: default_seed(),
                font: None,
                initial_actions: &[],
            },
            Arc::new(source),
            provider,
            profile.clone(),
            viewport,
        )?;
        session.persist_compiled_packs(cache::write_cache)?;
    }
    let ready = checks.get("d3dcompiler_47.dll").copied().unwrap_or(false)
        && checks.get("icu.dll").copied().unwrap_or(false)
        && checks.get("d3d10warp.dll").copied().unwrap_or(false);

    Ok(PrepareOutput {
        evidence_kind: EvidenceKind::Emulated,
        profile,
        viewport,
        ui_scale: input.display.ui_scale,
        cache_dir: display_path(&cache_dir),
        state_dir: display_path(&state_dir),
        detected_game_roots: roots,
        runtime_checks: checks,
        render_enabled: cfg!(feature = "emulate-render"),
        gui_enabled: cfg!(feature = "emulate-gui"),
        ready,
    })
}

struct SessionBootArgs<'a> {
    wtf: Option<&'a wtf::WtfImport>,
    saved_vars_dir: Option<&'a Path>,
    blizzard_ui: BlizzardUi,
    addons: &'a [PathBuf],
    toc: Option<&'a Path>,
    channel: &'a str,
    viewport_str: &'a str,
    ui_scale: f32,
    locale: &'a str,
    seed: u32,
    font: Option<&'a Path>,
    initial_actions: &'a [AdminAction],
}

fn build_session_from_args(
    args: SessionBootArgs<'_>,
) -> Result<(EmulateSession, Arc<source::SnapshotSourceLayer>)> {
    if args.toc.is_some() && args.addons.is_empty() {
        return Err(CliError::args("--toc requires --addon"));
    }
    let (viewport_width, viewport_height) = parse_viewport(args.viewport_str)?;
    if !(0.25..=4.0).contains(&args.ui_scale) {
        return Err(CliError::args("--ui-scale must be between 0.25 and 4.0"));
    }
    let spec = resolve_channel(args.channel).map_err(|e| CliError::args(e.to_string()))?;
    let mut source = source::SnapshotSourceLayer::open(&crate::cache::cache_root()?, &spec)?;
    let profile = profile_for_source(&source, &spec, args.locale, None);
    source.prepared_catalog(&default_emulate_cache_dir()?, &profile, false)?;
    for (idx, path) in args.addons.iter().enumerate() {
        source.mount(
            path,
            if idx == 0 { args.toc } else { None },
            &spec,
            profile.interface_version,
        )?;
    }
    let source = Arc::new(source);
    let provider = ClientDataProvider::shared(args.channel, args.locale);
    let session = boot_session(
        args,
        source.clone(),
        provider,
        profile,
        (viewport_width, viewport_height),
    )?;
    Ok((session, source))
}

fn boot_session(
    args: SessionBootArgs<'_>,
    source: Arc<source::SnapshotSourceLayer>,
    provider: Arc<dyn lychee_emulate::DataProvider>,
    profile: RuntimeProfile,
    (viewport_width, viewport_height): (u32, u32),
) -> Result<EmulateSession> {
    use lychee_emulate::loader::bytecode::{BYTECODE_ABI, BytecodePack, XmlPack};
    let channel = profile.channel;
    let commit = source.snapshot_commit().unwrap_or("unbound");
    let scope = if matches!(args.blizzard_ui, BlizzardUi::Minimal) {
        "minimal"
    } else {
        "blizzard"
    };
    // Include compiler ABI, XML ABI, channel, build/interface, boot scope, and snapshot commit
    // so upgrades or cross-channel PTR/live sessions never collide or serve stale bytecode.
    let key_input = format!(
        "{}/{}/{}/{}/{}/{scope}/{commit}",
        BYTECODE_ABI,
        XmlPack::ABI,
        channel.as_str(),
        profile.build_number,
        profile.interface_version,
    );
    let path = default_emulate_cache_dir()?.join("bytecode").join(format!(
        "{BYTECODE_ABI}-{}-{}-{scope}-{}.lbc",
        XmlPack::ABI,
        channel.as_str(),
        blake3::hash(key_input.as_bytes()).to_hex()
    ));
    let policy = if lychee_core::is_read_only_mode() {
        lychee_emulate::BytecodeCachePolicy::ReadOnly(path.clone())
    } else {
        lychee_emulate::BytecodeCachePolicy::ReadWrite(path.clone())
    };
    let config = SessionConfig {
        profile,
        viewport_width,
        viewport_height,
        ui_scale: args.ui_scale,
        instruction_budget: Some(200_000_000),
        deterministic_seed: args.seed,
    };
    let measurer = session_text_measurer(channel, args.font, source.addon_roots())?;
    #[cfg(all(
        feature = "emulate-render",
        windows,
        target_arch = "x86_64",
        target_env = "msvc"
    ))]
    let intl = Arc::new(lychee_emulate_win::WinIcuIntlProvider);
    #[cfg(not(all(
        feature = "emulate-render",
        windows,
        target_arch = "x86_64",
        target_env = "msvc"
    )))]
    let intl = Arc::new(lychee_emulate::FallbackIntlProvider);
    let mut session = EmulateSession::with_ports(
        config,
        source.clone(),
        provider,
        measurer,
        intl,
        args.blizzard_ui.into(),
        policy,
    )?;
    if let Some(pack) = lychee_core::read_bounded(&path, 256 << 20)
        .ok()
        .and_then(|b| BytecodePack::from_bytes(&b))
    {
        session.seed_bytecode(&pack);
    }
    if let Some(pack) = lychee_core::read_bounded(&path.with_extension("lxml"), 256 << 20)
        .ok()
        .and_then(|b| XmlPack::from_bytes(&b))
    {
        session.seed_xml(pack);
    }
    if let Some(wtf) = args.wtf
        && let Some((account, character)) = wtf.resolve(args.saved_vars_dir)?
    {
        session.load_saved_variables_wtf_readonly(&account, character.as_deref())?;
    }
    if let Some(dir) = args.saved_vars_dir {
        session.load_saved_variables_dir(dir).map_err(|e| {
            path_io_error(
                "--saved-vars",
                dir,
                e,
                "Choose a directory outside a game installation.",
            )
        })?;
    }
    if !args.initial_actions.is_empty() {
        session.apply_initial_actions(args.initial_actions)?;
    }
    session.fire_startup_events().map_err(|e| {
        let reason = if source.snapshot_commit().is_none() {
            format!(
                "offline_minimal (no local snapshot bound for {}): {e}",
                args.channel
            )
        } else {
            e.to_string()
        };
        CliError::new(ExitCode::ExternalOrBusinessFailure, reason)
    })?;
    let _ = session.persist_compiled_packs(cache::write_cache);
    Ok(session)
}

fn run(input: RunInput) -> Result<RunOutput> {
    // Font and DB2 lookups can open CASC lazily at any point during the session.
    struct RestoreReadOnly(bool);
    impl Drop for RestoreReadOnly {
        fn drop(&mut self) {
            lychee_core::set_read_only_mode(self.0);
        }
    }
    let _restore = RestoreReadOnly(lychee_core::is_read_only_mode());
    lychee_core::set_read_only_mode(true);
    let plan = parse_action_plan(input.actions_json.as_deref(), input.actions_file.as_deref())?;
    let (mut session, source) = build_session_from_args(SessionBootArgs {
        wtf: Some(&input.wtf),
        saved_vars_dir: input.saved_vars.as_deref(),
        blizzard_ui: input.blizzard_ui,
        addons: &input.addons,
        toc: input.toc.as_deref(),
        channel: &input.channel,
        viewport_str: &input.display.viewport,
        ui_scale: input.display.ui_scale,
        locale: &input.display.locale,
        seed: input.seed,
        font: None,
        initial_actions: &plan.initial,
    })?;
    let receipt = if plan.actions.is_empty() {
        None
    } else {
        Some(session.apply_actions(&plan.actions)?)
    };
    if let Some(ref slash) = input.slash {
        let handled = session.run_slash_command(slash, &input.slash_args)?;
        if !handled {
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                format!("slash command `{slash}` is not registered by any loaded addon"),
            ));
        }
    }
    let eval_result = if let Some(ref code) = input.eval {
        Some(session.eval_addon_lua(code)?)
    } else {
        None
    };
    if input.frames > 0 {
        session.step_frames(input.frames)?;
    }
    let _ = session.service_ui_reload()?;

    Ok(RunOutput {
        snapshot_commit: source.snapshot_commit().map(str::to_owned),
        evidence_kind: EvidenceKind::Emulated,
        status: session.status(),
        eval_result,
        receipt,
        prints: session.prints(),
        lua_errors: session.lua_errors(),
        sounds: session.sound_log(),
        coverage: session.coverage(),
    })
}

fn action_catalog() -> Value {
    let examples = json!({
            "units": [
                {"op":"set_unit_identity","unit":"player","name":"Ada","class_file":"MAGE","level":80},
                {"op":"remove_unit","unit":"target"},
                {"op":"set_unit_status","unit":"player","afk":true},
                {"op":"set_unit_threat","unit":"player","target":"target","status":3},
                {"op":"set_unit_health","unit":"player","current":80,"max":100},
                {"op":"set_unit_power","unit":"player","power_type":0,"current":50,"max":100},
                {"op":"set_target","unit_guid":null},
                {"op":"set_specialization","spec_index":1},
                {"op":"set_movement_state","moving":true,"speed":14.0,"mounted":true,"flying":true},
                {"op":"set_shapeshift_form","active_index":1,"forms":[{"name":"Bear Form","spell_id":5487,"texture":"132276"}]},
                {"op":"set_focus","unit_guid":"Player-1-0002"},
                {"op":"set_mouseover","unit_guid":"Creature-0-0-0-0-1-0001"},
                {"op":"set_combat_stats","unit":"player","armor":1200,"dodge":12.5,"parry":8.0,"hit":6.0}
            ],
            "combat": [
                {"op":"set_combat","in_combat":true},
                {"op":"set_known_spell","spell_id":116,"known":true},
                {"op":"set_spell_cooldown","spell_id":116,"duration":15.0},
                {"op":"set_spell_charges","spell_id":108853,"current_charges":2,"max_charges":3,"cooldown_duration":12.0},
                {"op":"combat_log_event","subevent":"SPELL_DAMAGE","source_guid":"Player-1","source_name":"Ada","dest_guid":"Creature-1","dest_name":"Warden","spell_id":116,"spell_name":"Frostbolt","amount":42},
                {"op":"simulate_combat_tick","step":1},
                {"op":"apply_aura","unit":"player","spell_id":1459,"name":"Arcane Intellect","applications":1,"duration_sec":60,"is_helpful":true},
                {"op":"remove_aura","unit":"player","spell_id":1459},
                {"op":"clear_auras","unit":"player"},
                {"op":"start_cast","spell_id":116,"name":"Frostbolt","duration_sec":2},
                {"op":"stop_cast","interrupted":true},
                {"op":"set_spell_overlay","spell_id":116,"active":true},
                {"op":"set_combo_points","points":3},
                {"op":"set_stagger","amount":25},
                {"op":"set_totem","slot":1,"name":"Healing Stream","spell_id":5394,"duration_sec":15},
                {"op":"set_loss_of_control","loc_type":"STUN","spell_id":853,"display_text":"Stunned","duration_sec":2},
                {"op":"clear_loss_of_control","unit":"player"}
            ],
            "world": [
                {"op":"set_group","is_raid":false,"members":[{"unit":"player","name":"Ada","class_file":"MAGE"}]},
                {"op":"set_raid_target","unit":"target","marker":8},
                {"op":"set_encounter","active":true,"encounter_id":1,"encounter_name":"Warden"},
                {"op":"set_challenge_mode","active":true,"map_id":399,"level":12},
                {"op":"set_instance","name":"Dungeon","instance_type":"party","difficulty_id":8,"map_id":2521,"max_players":5},
                {"op":"set_zone","zone_name":"Dornogal"},
                {"op":"spawn_nameplate","unit":"nameplate1","name":"Warden"},
                {"op":"remove_nameplate","unit":"nameplate1"}
            ],
            "inventory": [
                {"op":"set_money","copper":1000},
                {"op":"set_bag_slot","bag":0,"slot":1,"item_id":6948,"count":1},
                {"op":"set_equipment_slot","slot":16,"item_id":19019},
                {"op":"set_currency","currency_id":2003,"quantity":10},
                {"op":"set_merchant","open":true},
                {"op":"add_owned_auction","auction_id":1,"item_id":2770,"quantity":1,"buyout_amount":500},
                {"op":"add_auction_browse_result","item_id":2770,"min_price":450,"total_quantity":5},
                {"op":"set_guild_bank_tab","tab":1,"name":"Consumables"},
                {"op":"set_guild_bank_item","tab":1,"slot":1,"item_id":6948,"count":2}
            ],
            "progression": [
                {"op":"set_quest_log_entry","quest_id":80001,"title":"Defend Dornogal","level":80},
                {"op":"set_reputation_faction","faction_id":2590,"name":"Council of Dornogal","reaction":6,"standing":4500,"is_watched":true},
                {"op":"set_major_faction_renown","faction_id":2590,"name":"Council of Dornogal","renown_level":12},
                {"op":"set_weekly_vault_activity","id":1,"activity_type":1,"index":1,"threshold":1,"progress":1,"level":10,"has_rewards":true,"can_claim":true},
                {"op":"set_achievement_earned","achievement_id":19574,"earned":true}
            ],
            "social": [
                {"op":"add_mail_message","sender":"Ada","subject":"Ready check"},
                {"op":"set_guild_info","name":"Lychee Raiders","motd":"Raid at 8pm"},
                {"op":"set_player_interaction","interaction_type":17,"open":true},
                {"op":"receive_chat_message","event":"CHAT_MSG_PARTY","message":"Ready","sender":"Ada"},
                {"op":"receive_addon_message","prefix":"DEMO","message":"hello"}
            ],
            "ui": [
                {"op":"set_action_slot","slot":1,"action_type":"spell","id":116},
                {"op":"set_pet_action_slot","slot":1,"name":"Growl","spell_id":2649,"auto_cast_allowed":true,"auto_cast_enabled":true},
                {"op":"set_macro","name":"Kick","icon":"134400","body":"/cast Counterspell"},
                {"op":"set_key_binding","key":"SHIFT-1","command":"ACTIONBUTTON1"},
                {"op":"set_cooldown_viewer","cooldown_id":1,"spell_id":116},
                {"op":"set_c_var","name":"uiScale","value":"1"},
                {"op":"dispatch_input","input":{"kind":"mouse_move","x":100,"y":80}},
                {"op":"slash","command":"/fstack"}
            ],
            "runtime": [
                {"op":"step_clock","delta_us":16667},
                {"op":"step_frames","frames":1},
                {"op":"fire_event","name":"PLAYER_TARGET_CHANGED"},
                {"op":"eval_addon_lua","code":"return UnitName(\"player\")"},
                {"op":"stub_api","api":"UnitLevel","returns":[80]},
                {"op":"clear_api_stub","api":"UnitLevel"},
                {"op":"set_secrecy","stats":true},
                {"op":"set_game_rule","name":"Demo","integer":1},
                {"op":"set_maw_buffs","spell_ids":[300101]},
                {"op":"set_dueler","guid":"Player-1-0099","real_level":60},
                {"op":"set_incoming_resurrection","unit":"player","active":true},
                {"op":"set_predicted_cast_cost","cost":250.0},
                {"op":"set_masked_names","enabled":true},
                {"op":"set_unit_self_found","unit":"player","self_found":true},
                {"op":"set_forever_experience_preset","preset":1},
                {"op":"set_mount","mount_id":460,"name":"Grand Expedition Yak","spell_id":122708,"icon":656169,"is_collected":true},
                {"op":"set_toy_collected","item_id":19019,"collected":true,"needs_fanfare":false},
                {"op":"set_transmog_favorite","appearance_id":900,"favorite":true},
                {"op":"set_trait_node_rank","config_id":1,"node_id":500,"rank":1,"max_rank":2},
                {"op":"set_trait_currency","currency_id":1,"quantity":10,"spent":2},
                {"op":"set_quest_objective","quest_id":80001,"text":"Slay 5 Nerubians","num_fulfilled":3,"num_required":5},
                {"op":"set_quest_completed","quest_id":80001,"completed":true,"account_wide":true},
                {"op":"add_auction_bid","auction_id":7,"item_id":2770,"bid_amount":300,"buyout_amount":500},
                {"op":"add_auction_replicate_item","name":"Copper Ore","count":20,"quality_id":1},
                {"op":"set_encounter_loot","slots":[[19019,1]]},
                {"op":"set_loot_roll","roll_id":9,"duration_sec":60.0},
                {"op":"set_lfg_search_results","result_ids":[101,102]},
                {"op":"set_guild_member","name":"Ada","rank_index":1,"online":true},
                {"op":"set_gossip_options","open":true,"options":[{"gossipOptionID":1,"name":"Train"}]},
                {"op":"set_profession_state","skill_line_id":171,"bank_money":[0,50000]},
                {"op":"set_offline_domain_value","namespace":"C_Commentator","key":"camera_collision","value":true}
            ]
    });
    json!({
        "schema": schemars::schema_for!(AdminAction),
        "plan_schema": schemars::schema_for!(lychee_emulate::ActionPlan),
        "plan_example": {
            "initial": [
                {"op":"set_unit_identity","unit":"player","name":"River","class_file":"DRUID","level":80},
                {"op":"set_specialization","spec_index":2}
            ],
            "actions": [
                {"op":"step_clock","delta_us":100000}
            ]
        },
        "categories": examples
    })
}

fn inspect(input: InspectInput) -> Result<InspectOutput> {
    if matches!(input.kind, InspectKind::Actions) {
        return Ok(InspectOutput {
            evidence_kind: EvidenceKind::Emulated,
            kind: InspectKind::Actions,
            payload: action_catalog(),
        });
    }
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

    #[cfg(all(
        feature = "emulate-render",
        windows,
        target_arch = "x86_64",
        target_env = "msvc"
    ))]
    {
        let Some(ref sid) = input.session else {
            return Err(CliError::args(
                "--session is required for `emulate inspect` unless --kind is doctor or actions",
            ));
        };
        let resp = host::query(
            sid,
            "__inspect",
            json!({
                "cmd": "inspect",
                "kind": input.kind,
                "target": input.target,
                "x": input.x,
                "y": input.y,
                "probe": input.probe,
            }),
        )?;
        Ok(InspectOutput {
            evidence_kind: EvidenceKind::Emulated,
            kind: input.kind,
            payload: resp.get("data").cloned().unwrap_or(Value::Null),
        })
    }

    #[cfg(not(all(
        feature = "emulate-render",
        windows,
        target_arch = "x86_64",
        target_env = "msvc"
    )))]
    {
        Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "session inspection requires the `emulate-render` feature on Windows x64 MSVC",
        ))
    }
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
            "local skip = {{}}; local function safe(k, v) if issecretvalue and issecretvalue(v) then skip[#skip+1] = k; return nil end return v end; local pt = select(1, UnitPowerType('{unit}')); return {{ unit = '{unit}', health = safe('health', UnitHealth('{unit}')), maxHealth = safe('maxHealth', UnitHealthMax('{unit}')), powerType = safe('powerType', pt), power = safe('power', UnitPower('{unit}')), maxPower = safe('maxPower', UnitPowerMax('{unit}')), inCombat = InCombatLockdown(), uiScale = GetCVar('uiScale'), skippedSecretFields = skip }}"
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
    let raw = fs::read_to_string(&path).map_err(|e| {
        path_io_error(
            "--from-json",
            &path,
            e,
            "Check the saved JSON envelope path.",
        )
    })?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| CliError::protocol(format!("invalid JSON envelope: {e}")))?;

    let (actions, warnings) = parse_live_probe_actions(&val)?;

    Ok(ImportOutput {
        evidence_kind: EvidenceKind::Emulated,
        provenance: DataProvenance::LiveProbeFact,
        probe_lua: None,
        actions,
        warnings,
    })
}

fn unwrap_live_probe_object(val: &Value) -> Result<Value> {
    fn decode_result(v: &Value) -> Result<Value> {
        match v {
            Value::Object(_) => Ok(v.clone()),
            Value::String(text) => serde_json::from_str::<Value>(text)
                .map_err(|e| {
                    CliError::protocol(format!("live probe result is not valid JSON: {e}"))
                })
                .and_then(|parsed| {
                    if parsed.is_object() {
                        Ok(parsed)
                    } else {
                        Err(CliError::protocol(
                            "live probe result must be a JSON object",
                        ))
                    }
                }),
            _ => Err(CliError::protocol(
                "live probe result must be a JSON object or JSON-encoded object string",
            )),
        }
    }

    if let Some(data) = val.get("data") {
        // 1. Live exec receipt envelopes: data.receipt.report.result or data.recovered.receipt.report.result.
        let report = data
            .get("receipt")
            .and_then(|r| r.get("report"))
            .or_else(|| {
                data.get("recovered")
                    .and_then(|rec| rec.get("receipt"))
                    .and_then(|r| r.get("report"))
            });
        if let Some(report) = report {
            if report.get("ok").and_then(Value::as_bool) == Some(false) {
                let err = report
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("live exec report returned ok=false");
                return Err(CliError::new(
                    ExitCode::ExternalOrBusinessFailure,
                    format!("live exec failed: {err}"),
                ));
            }
            if let Some(res) = report.get("result") {
                return decode_result(res);
            }
            return Err(CliError::protocol(
                "live exec receipt report is missing `result`",
            ));
        }
        // 2. Direct data.result envelope.
        if let Some(res) = data.get("result") {
            return decode_result(res);
        }
        // 3. Direct data object.
        if data.is_object() {
            return Ok(data.clone());
        }
    }

    if val.is_object() {
        return Ok(val.clone());
    }
    Err(CliError::protocol(
        "expected a JSON object or `lycheedev live exec` receipt envelope",
    ))
}

fn parse_live_probe_actions(val: &Value) -> Result<(Vec<AdminAction>, Vec<String>)> {
    let probe = unwrap_live_probe_object(val)?;
    let mut actions = Vec::new();
    let mut warnings = Vec::new();
    let unit = probe
        .get("unit")
        .and_then(Value::as_str)
        .unwrap_or("player")
        .to_owned();

    if let Some(skipped) = probe.get("skippedSecretFields").and_then(Value::as_array) {
        let names: Vec<&str> = skipped.iter().filter_map(Value::as_str).collect();
        if !names.is_empty() {
            warnings.push(format!(
                "Skipped secret fields from live probe (not exported in plaintext): {}",
                names.join(", ")
            ));
        }
    }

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
        let power_type = probe
            .get("powerType")
            .and_then(Value::as_i64)
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(0);
        actions.push(AdminAction::SetUnitPower {
            unit: unit.clone(),
            power_type,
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
        return Err(CliError::protocol(
            "no recognized unit/combat/uiScale fields found in live probe JSON; expected fields from `lycheedev emulate import --emit-probe`",
        ));
    }
    Ok((actions, warnings))
}

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
pub(crate) fn serve_host_args(_args: &[OsString]) -> ExitCode {
    ExitCode::CapabilityOrEnv
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod render {
    use super::*;
    use lychee_core::{replace_output, safe_output_path};
    use std::io::Write;
    struct SessionFonts {
        channel: lychee_core::ChannelId,
        explicit: Option<PathBuf>,
        addon_roots: BTreeMap<String, PathBuf>,
        engine: std::cell::RefCell<lychee_emulate_win::DirectWriteTextMeasurer>,
    }

    impl SessionFonts {
        fn font_engine(
            &self,
            key: &str,
        ) -> std::cell::RefMut<'_, lychee_emulate_win::DirectWriteTextMeasurer> {
            let mut engine = self.engine.borrow_mut();
            if !engine.has_font(key)
                && let Ok((bytes, _)) = resolve_font_bytes_for_key(
                    key,
                    self.channel,
                    self.explicit.as_deref(),
                    &self.addon_roots,
                )
            {
                let _ = engine.load_font_bytes(key, &bytes);
            }
            engine
        }
    }

    impl lychee_emulate::TextMeasurer for SessionFonts {
        fn measure(
            &self,
            req: &lychee_emulate::TextMeasureRequest<'_>,
        ) -> lychee_emulate::TextMetrics {
            self.font_engine(req.font_key).measure(req)
        }
        fn caret(
            &self,
            req: &lychee_emulate::TextMeasureRequest<'_>,
            byte: usize,
        ) -> lychee_emulate::UiRect {
            self.font_engine(req.font_key).caret(req, byte)
        }
    }

    pub(super) fn session_text_measurer(
        channel: lychee_core::ChannelId,
        explicit: Option<&Path>,
        addon_roots: BTreeMap<String, PathBuf>,
    ) -> Result<Rc<dyn lychee_emulate::TextMeasurer>> {
        let mut engine = lychee_emulate_win::DirectWriteTextMeasurer::new().map_err(|e| {
            CliError::new(
                ExitCode::CapabilityOrEnv,
                format!("DirectWrite initialization failed: {e}"),
            )
        })?;
        if let Some(bytes) = fallback_font_bytes(channel) {
            engine
                .set_fallback_font(&bytes)
                .map_err(fallback_font_error)?;
        }
        // The session port shares this handle across reloads on its owner thread.
        let fonts = Rc::new(SessionFonts {
            channel,
            explicit: explicit.map(Path::to_owned),
            addon_roots,
            engine: engine.into(),
        });
        Ok(fonts)
    }

    pub(super) fn wow_flavor_folder(channel: lychee_core::ChannelId) -> &'static str {
        match channel {
            lychee_core::ChannelId::Retail => "_retail_",
            lychee_core::ChannelId::Ptr => "_ptr_",
            lychee_core::ChannelId::Ptr2 => "_xptr_",
            lychee_core::ChannelId::Beta => "_beta_",
            lychee_core::ChannelId::Classic => "_classic_",
            lychee_core::ChannelId::ClassicPtr => "_classic_ptr_",
            lychee_core::ChannelId::Titan => "_classic_titan_",
            lychee_core::ChannelId::Forever => "_forever_",
            lychee_core::ChannelId::ForeverPtr => "_classic_beta_",
            lychee_core::ChannelId::ClassicEra => "_classic_era_",
            lychee_core::ChannelId::ClassicEraPtr => "_classic_era_ptr_",
            lychee_core::ChannelId::Anniversary => "_anniversary_",
        }
    }

    fn find_file_case_insensitive(dir: &Path, filename: &str) -> Option<PathBuf> {
        let direct = dir.join(filename);
        if direct.is_file() {
            return Some(direct);
        }
        let entries = fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(filename))
            {
                return Some(p);
            }
        }
        None
    }

    fn known_casc_font_fdid(lower_filename: &str) -> Option<u32> {
        match lower_filename {
            "arialn.ttf" => Some(615_958),
            "frizqt__.ttf" => Some(615_960),
            "skurri.ttf" => Some(615_961),
            "morpheus.ttf" => Some(615_962),
            "blei00d.ttf" => Some(615_963),
            "arhei.ttf" => Some(615_964),
            "bkai00m.ttf" => Some(615_965),
            "2002.ttf" => Some(615_966),
            "2002b.ttf" => Some(615_968),
            "bhei00m.ttf" => Some(615_969),
            "arkai_c.ttf" => Some(615_970),
            "arkai_t.ttf" => Some(615_974),
            "bhei01b.ttf" => Some(615_977),
            "arheiuhk_bd.ttf" => Some(2_888_293),
            _ => None,
        }
    }

    fn client_font_bytes(channel: lychee_core::ChannelId, basenames: &[&str]) -> Option<Vec<u8>> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut game_roots = Vec::new();
        if let Some(discovered) = crate::cache::discover_wow_root() {
            game_roots.push(discovered);
        }
        for root in detected_game_roots(&cwd).unwrap_or_default() {
            if !game_roots.contains(&root) {
                game_roots.push(root);
            }
        }
        let flavor_dir_name = wow_flavor_folder(channel);
        for root in &game_roots {
            for dir in [root.join(flavor_dir_name).join("Fonts"), root.join("Fonts")] {
                for name in basenames {
                    if let Some(path) = find_file_case_insensitive(&dir, name)
                        && let Ok(bytes) = fs::read(path)
                    {
                        return Some(bytes);
                    }
                }
            }
        }
        let channel_spec = resolve_channel(channel.as_str()).ok()?;
        for name in basenames {
            let Some(fdid) = known_casc_font_fdid(&name.to_ascii_lowercase()) else {
                continue;
            };
            for root in &game_roots {
                if let Some(bytes) = cache::font_bytes(root, &channel_spec, fdid) {
                    return Some(bytes);
                }
            }
        }
        None
    }

    pub(super) fn fallback_font_bytes(channel: lychee_core::ChannelId) -> Option<Vec<u8>> {
        client_font_bytes(channel, &["ARHei.ttf", "ARKai_T.ttf"]).or_else(|| {
            let windows = std::env::var_os("WINDIR")?;
            fs::read(PathBuf::from(windows).join("Fonts/msyh.ttc")).ok()
        })
    }

    pub(super) fn fallback_font_error(error: impl std::fmt::Display) -> CliError {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("DirectWrite fallback font: {error}"),
        )
    }

    pub(super) fn resolve_font_bytes_for_key(
        font_key: &str,
        channel: lychee_core::ChannelId,
        explicit: Option<&Path>,
        addon_roots: &BTreeMap<String, PathBuf>,
    ) -> Result<(Vec<u8>, String)> {
        // 1. Explicit --font override always wins.
        if let Some(p) = explicit {
            let bytes = fs::read(p)
                .map_err(|e| path_io_error("--font", p, e, "Check the font file path."))?;
            let hash = blake3::hash(&bytes).to_hex().to_string();
            return Ok((bytes, hash));
        }

        // 1b. Addon-bundled TrueType/OpenType fonts (`Interface\AddOns\<AddonName>\...`).
        let normalized = font_key.replace('\\', "/");
        if let Some(rest) = normalized
            .strip_prefix("Interface/AddOns/")
            .or_else(|| normalized.strip_prefix("interface/addons/"))
            .or_else(|| {
                let lower = normalized.to_ascii_lowercase();
                lower
                    .strip_prefix("interface/addons/")
                    .map(|_| &normalized["interface/addons/".len()..])
            })
            && let Some((addon_dir, rel)) = rest.split_once('/')
        {
            for (name, root) in addon_roots {
                let root_matches = name.eq_ignore_ascii_case(addon_dir)
                    || root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(addon_dir));
                if root_matches
                    && let Ok(path) = source::disk_file(root, rel)
                    && let Ok(bytes) = fs::read(&path)
                {
                    let hash = blake3::hash(&bytes).to_hex().to_string();
                    return Ok((bytes, hash));
                }
            }
        }

        let basename = font_key
            .rsplit(['\\', '/'])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("FRIZQT__.TTF");

        if let Some(bytes) = client_font_bytes(channel, &[basename]) {
            let hash = blake3::hash(&bytes).to_hex().to_string();
            return Ok((bytes, hash));
        }

        // 4. Fallback to Windows system fonts when no local WoW client is configured/present.
        for path in [
            PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"),
            PathBuf::from(r"C:\Windows\Fonts\simhei.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\segoeui.ttf"),
            PathBuf::from(r"C:\Windows\Fonts\arial.ttf"),
        ] {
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

    pub(super) fn render_scene_and_write_atomic(
        session: &EmulateSession,
        status: &SessionStatus,
        addon_roots: &BTreeMap<String, PathBuf>,
        adapter: AdapterChoice,
        font_override: Option<&Path>,
        out_png: &Path,
        out_manifest: &Path,
    ) -> Result<CaptureManifest> {
        use lychee_emulate_win::adapter::{align_text_runs_with_renderer, to_render_scene};
        use lychee_emulate_win::render::{D3D11UiRenderer, RendererAdapter};

        let safe_png = validated_output(out_png)?;
        let safe_manifest = validated_output(out_manifest)?;
        if safe_png == safe_manifest {
            return Err(CliError::args(
                "--out and --manifest-out must point to distinct file paths",
            ));
        }

        let gpu_adapter = match adapter {
            AdapterChoice::Warp => RendererAdapter::Warp,
            AdapterChoice::Hardware => RendererAdapter::Hardware,
            AdapterChoice::Auto => RendererAdapter::Auto,
        };
        let size = [status.viewport.0, status.viewport.1];
        let mut renderer = match adapter {
            AdapterChoice::Warp => D3D11UiRenderer::new_warp(size),
            _ => D3D11UiRenderer::new(size, gpu_adapter),
        }
        .map_err(|e| {
            CliError::new(
                ExitCode::CapabilityOrEnv,
                format!("failed to create D3D11 renderer: {e}"),
            )
        })?;

        let mut resolver =
            assets::AssetTextureResolver::new(status.profile.channel, &status.profile.locale);
        let scene = &resolver.snapshot(session, addon_roots);
        let mut win_scene = to_render_scene(scene);
        resolver.upload_scene(scene, &mut win_scene, addon_roots, &mut renderer)?;
        // Register every referenced font_key in the in-memory DirectWrite collection
        // using real WoW client `<flavor>/Fonts/` or CASC TTF first, then system fallback.
        let mut loaded_keys = std::collections::BTreeSet::new();
        let mut font_hasher = blake3::Hasher::new();
        if let Some(bytes) = fallback_font_bytes(status.profile.channel) {
            renderer
                .set_fallback_font(&bytes)
                .map_err(fallback_font_error)?;
            font_hasher.update(blake3::hash(&bytes).as_bytes());
        }
        for tr in &win_scene.text {
            if loaded_keys.insert(tr.font_key.clone()) {
                let (font_bytes, single_hash) = resolve_font_bytes_for_key(
                    &tr.font_key,
                    status.profile.channel,
                    font_override,
                    addon_roots,
                )?;
                font_hasher.update(tr.font_key.as_bytes());
                font_hasher.update(single_hash.as_bytes());
                renderer.load_font(&tr.font_key, &font_bytes).map_err(|e| {
                    CliError::new(
                        ExitCode::CapabilityOrEnv,
                        format!("DirectWrite load_font failed for `{}`: {e}", tr.font_key),
                    )
                })?;
            }
        }
        let font_hash = font_hasher.finalize().to_hex().to_string();
        align_text_runs_with_renderer(scene, &mut win_scene, &renderer);

        renderer
            .render(&win_scene)
            .map_err(|e| CliError::new(ExitCode::Internal, format!("D3D11 render failed: {e}")))?;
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

        // TLA+ `ScreenshotManifestNeverTorn`: invalidate any stale manifest at a reused path BEFORE
        // atomically writing PNG bytes, then publish the matching manifest atomically SECOND.
        if safe_manifest.exists() {
            fs::remove_file(&safe_manifest).map_err(|e| {
                CliError::new(
                    ExitCode::ExternalOrBusinessFailure,
                    format!(
                        "failed to clear stale manifest before replacing PNG ({}): {e}",
                        display_path(&safe_manifest)
                    ),
                )
            })?;
        }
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
            missing_assets: resolver.missing,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?;
        write_atomic(&safe_manifest, &manifest_bytes)?;
        Ok(manifest)
    }

    pub(super) fn default_manifest_path(png_path: &Path) -> PathBuf {
        let mut os = png_path.as_os_str().to_os_string();
        os.push(".manifest.json");
        PathBuf::from(os)
    }

    pub(super) fn screenshot(input: ScreenshotInput) -> Result<ScreenshotOutput> {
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
            let resp = host::query(
                sid,
                "__screenshot",
                json!({
                    "cmd": "screenshot",
                    "out": safe_png,
                    "manifest_out": safe_manifest,
                    "adapter": input.adapter,
                    "font": input.font,
                }),
            )?;
            let manifest: CaptureManifest =
                serde_json::from_value(resp.get("data").cloned().ok_or_else(|| {
                    CliError::protocol("missing manifest in screenshot response")
                })?)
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
        let plan = parse_action_plan(input.actions_json.as_deref(), None)?;
        let (mut session, source) = build_session_from_args(SessionBootArgs {
            blizzard_ui: BlizzardUi::Full,
            wtf: None,
            saved_vars_dir: None,
            addons: &input.addons,
            toc: input.toc.as_deref(),
            channel: &input.channel,
            viewport_str: &input.viewport,
            ui_scale: input.ui_scale,
            locale: &input.locale,
            seed: default_seed(),
            font: input.font.as_deref(),
            initial_actions: &plan.initial,
        })?;
        if let Some(ref slash) = input.slash {
            let _ = session.run_slash_command(slash, "")?;
        }
        if let Some(ref code) = input.eval {
            let _ = session.eval_addon_lua(code)?;
        }
        if !plan.actions.is_empty() {
            let _ = session.apply_actions(&plan.actions)?;
        } else {
            session.step_frames(12)?;
        }

        let _ = session.persist_compiled_packs(cache::write_cache);
        let status = session.status();
        let addon_roots = source.addon_roots();
        let manifest = render_scene_and_write_atomic(
            &session,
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

    pub(super) fn visual_diff(input: VisualDiffInput) -> Result<VisualDiffOutput> {
        use lychee_emulate_win::scene::RenderFingerprint;
        use lychee_emulate_win::visual_diff::{Comparison, Region, RegionKind, compare};

        let ref_m_path = input
            .reference_manifest
            .unwrap_or_else(|| default_manifest_path(&input.reference));
        let cand_m_path = input
            .candidate_manifest
            .unwrap_or_else(|| default_manifest_path(&input.candidate));

        let ref_manifest: CaptureManifest =
            serde_json::from_slice(&fs::read(&ref_m_path).map_err(|e| {
                path_io_error("--reference-manifest", &ref_m_path, e, "Missing manifest.")
            })?)
            .map_err(|e| CliError::protocol(format!("invalid reference manifest: {e}")))?;
        let cand_manifest: CaptureManifest =
            serde_json::from_slice(&fs::read(&cand_m_path).map_err(|e| {
                path_io_error("--candidate-manifest", &cand_m_path, e, "Missing manifest.")
            })?)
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

        let comparison = compare(
            (&ref_fp, &ref_img),
            (&cand_fp, &cand_img),
            &regions,
            &dynamic,
        )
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
                        .map_err(|e| {
                            CliError::new(ExitCode::Internal, format!("heatmap PNG failed: {e}"))
                        })?;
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

    pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
        replace_output(path, |writer| -> std::io::Result<()> {
            writer.write_all(bytes)
        })?;
        Ok(())
    }

    pub(super) fn validated_output(path: &Path) -> Result<PathBuf> {
        let roots = detected_game_roots(path)?;
        Ok(safe_output_path(path, &roots)?)
    }
}

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
mod unsupported {
    use super::*;
    macro_rules! commands_unavailable {
        ($($name:ident($input:ty) -> $output:ty, $why:literal;)+) => {$(
            pub(super) fn $name(_: $input) -> Result<$output> {
                Err(CliError::new(ExitCode::CapabilityOrEnv, $why))
            }
        )+};
    }

    commands_unavailable! {
        start(StartInput) -> StartOutput,
            "detached session hosting requires the `emulate-render` feature on Windows x64 MSVC";
        apply(ApplyInput) -> ApplyOutput,
            "`emulate apply` requires the `emulate-render` feature on Windows x64 MSVC";
        stop(StopInput) -> StopOutput,
            "`emulate stop` requires the `emulate-render` feature on Windows x64 MSVC";
        screenshot(ScreenshotInput) -> ScreenshotOutput,
            "`emulate screenshot` requires the `emulate-render` feature on Windows x64 MSVC";
        visual_diff(VisualDiffInput) -> VisualDiffOutput,
            "`emulate visual-diff` requires the `emulate-render` feature on Windows x64 MSVC";
    }
    pub(super) fn session_text_measurer(
        _: lychee_core::ChannelId,
        _: Option<&Path>,
        _: BTreeMap<String, PathBuf>,
    ) -> Result<Rc<dyn lychee_emulate::TextMeasurer>> {
        Ok(Rc::new(lychee_emulate::FallbackTextMeasurer))
    }
}
#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
use unsupported::*;

#[cfg(test)]
mod import_tests {
    use super::*;

    #[test]
    fn parses_live_exec_receipt_report_result_object_and_string() {
        let envelope = json!({
            "schema": "lycheedev.result.v2",
            "ok": true,
            "data": {
                "receipt": {
                    "report": {
                        "ok": true,
                        "result": {
                            "unit": "player",
                            "health": 85000,
                            "maxHealth": 100000,
                            "power": 50000,
                            "maxPower": 100000,
                            "inCombat": true,
                            "uiScale": "0.75"
                        }
                    }
                }
            }
        });
        let (actions, _) = parse_live_probe_actions(&envelope).expect("unwrap live exec receipt");
        assert_eq!(actions.len(), 4);

        let stringified = json!({
            "data": {
                "recovered": {
                    "receipt": {
                        "report": {
                            "ok": true,
                            "result": "{\"unit\":\"target\",\"health\":42,\"maxHealth\":100}"
                        }
                    }
                }
            }
        });
        let (actions2, _) =
            parse_live_probe_actions(&stringified).expect("unwrap stringified result");
        assert_eq!(actions2.len(), 1);
    }

    #[test]
    fn rejects_failed_live_report_and_unrecognized_empty_envelope() {
        let failed = json!({
            "data": {
                "receipt": {
                    "report": {
                        "ok": false,
                        "error": "addon lua error"
                    }
                }
            }
        });
        let err = parse_live_probe_actions(&failed).unwrap_err();
        assert!(format!("{err:?}").contains("addon lua error"));

        let empty = json!({ "data": { "unrelated": 123 } });
        assert!(parse_live_probe_actions(&empty).is_err());
    }
}
