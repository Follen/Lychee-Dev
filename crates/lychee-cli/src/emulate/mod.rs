#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod assets;
#[cfg(all(
    test,
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod minimap_warp_tests;
#[cfg(all(
    feature = "emulate-gui",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod overlay;
#[cfg(all(
    test,
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod phase3_boot_tests;
#[cfg(all(
    feature = "emulate-gui",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod sound;
mod source;
mod wtf;
use lychee_emulate::{
    AdminAction, ApplyReceipt, CoverageSummary, DataProvenance, EmulateSession, RuntimeProfile,
    SessionConfig, SessionStatus,
};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Args, ValueEnum};
use lychee_core::{
    EvidenceKind, ExitCode, default_emulate_cache_dir, default_emulate_state_dir,
    detected_game_roots, display_path, resolve_channel,
};
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
use lychee_core::{replace_output, safe_output_path};
use lychee_emulate::ports::{AtlasEntry, CVarMetaRecord, DataLookup, DataProvider};
#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
use lychee_emulate::{EventRecord, FrameSummary, WorldState};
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

#[cfg(all(
    feature = "emulate-gui",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
    /// JSON array of admin actions. Discover all operations with `lycheedev emulate inspect --kind actions`.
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
    snapshot_commit: Option<String>,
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
    /// JSON array of admin actions. Discover all operations with `lycheedev emulate inspect --kind actions`.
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
    map.insert(
        "d3dcompiler_47.dll".to_owned(),
        sys32.join("d3dcompiler_47.dll").is_file(),
    );
    map.insert("icu.dll".to_owned(), sys32.join("icu.dll").is_file());
    map.insert(
        "d3d10warp.dll".to_owned(),
        sys32.join("d3d10warp.dll").is_file(),
    );
    map.insert(
        "simhei.ttf".to_owned(),
        Path::new(r"C:\Windows\Fonts\simhei.ttf").is_file(),
    );
    map.insert(
        "segoeui.ttf".to_owned(),
        Path::new(r"C:\Windows\Fonts\segoeui.ttf").is_file(),
    );
    map
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_output(path, |writer| -> std::io::Result<()> {
        writer.write_all(bytes)
    })?;
    Ok(())
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn validated_output(path: &Path) -> Result<PathBuf> {
    let roots = detected_game_roots(path)?;
    Ok(safe_output_path(path, &roots)?)
}

fn bundled_layout(name: &str) -> Option<&'static str> {
    Some(match name {
        "GlobalColor" => include_str!("layouts/GlobalColor.dbd"),
        "GlobalStrings" => include_str!("layouts/GlobalStrings.dbd"),
        "UIScriptedAnimationEffect" => include_str!("layouts/UIScriptedAnimationEffect.dbd"),
        "UiMapXMapArt" => include_str!("layouts/UiMapXMapArt.dbd"),
        "UiMapArtStyleLayer" => include_str!("layouts/UiMapArtStyleLayer.dbd"),
        "CurrencyTypes" => include_str!("layouts/CurrencyTypes.dbd"),
        "UiMapArt" => include_str!("layouts/UiMapArt.dbd"),
        _ => return None,
    })
}
const EMULATE_CORE_DBDS: &[&str] = &[
    "TraitTree",
    "UiMapFogOfWar",
    "UiMapFogOfWarVisualization",
    "ChrClasses",
    "ChrSpecialization",
    "Map",
    "JournalTier",
    "JournalInstance",
    "JournalEncounter",
    "JournalEncounterCreature",
    "JournalEncounterSection",
    "JournalEncounterItem",
    "JournalTierXInstance",
    "MapDifficulty",
    "BattlePetAbility",
    "BattlePetSpeciesXAbility",
    "UiModelScene",
    "UiModelSceneActor",
    "UiModelSceneCamera",
    "ItemClass",
    "ItemSubClass",
    "UiMapXMapArt",
    "UiMapArt",
    "UiMapArtStyleLayer",
    "UiMap",
    "GlobalColor",
    "GlobalStrings",
    "QuestV2",
    "QuestPOIBlob",
    "UIScriptedAnimationEffect",
    "SpellName",
    "SpellMisc",
    "SpellEffect",
    "SpellPower",
    "UiTextureAtlas",
    "UiTextureAtlasMember",
    "UiTextureAtlasElement",
    "UiTextureAtlasElementSliceData",
];

fn prepare(input: PrepareInput) -> Result<PrepareOutput> {
    let viewport = parse_viewport(&input.viewport)?;
    if !(0.25..=4.0).contains(&input.ui_scale) {
        return Err(CliError::args("--ui-scale must be between 0.25 and 4.0"));
    }
    let spec = resolve_channel(&input.channel).map_err(|e| CliError::args(e.to_string()))?;
    let source = source::SnapshotSourceLayer::open(&crate::cache::cache_root()?, &spec)?;
    let profile = profile_for_source(&source, &spec, &input.locale, input.client.as_deref());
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
        if !lychee_core::is_offline() {
            let cache_clone = shared_cache.clone();
            let _ = crate::run(async move {
                let _ = lychee_data::remote::db2_file_id_map(&cache_clone).await;
                for &table in EMULATE_CORE_DBDS {
                    let _ = lychee_data::remote::ensure_dbd(
                        &cache_clone,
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
        for &table in EMULATE_CORE_DBDS {
            checks.insert(
                format!("dbd:{table}"),
                dbd_dir.join(format!("{table}.dbd")).is_file(),
            );
        }
    }

    if crate::cache::discover_wow_root().is_some() {
        let provider = ClientDataProvider::new(&input.channel, &input.locale);
        checks.insert("client_projections".into(), provider.tables().is_ok());
    }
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

struct ProjectedClientTables {
    maps: Option<BTreeMap<u32, Value>>,
    map_children: BTreeMap<u32, Vec<u32>>,
    item_class_names: Option<lychee_data::emulate_proj::ItemClassNames>,
    model_scenes: Option<BTreeMap<u32, lychee_core::emulate::ModelSceneRecord>>,
    trait_tree_systems: Option<BTreeMap<u32, u32>>,
    fog: Option<lychee_data::emulate_proj::FogOfWarProjection>,
    map_art_ids: Option<BTreeMap<u32, u32>>,
    map_art_layers: Option<BTreeMap<u32, Value>>,
    class_colors: Option<BTreeMap<String, [u8; 3]>>,
    encounter_journal: Option<Arc<lychee_core::emulate::journal::Catalog>>,
    map_difficulties: Option<BTreeMap<u32, Vec<i32>>>,
    pet_abilities: Option<Arc<lychee_core::emulate::PetAbilityCatalog>>,
    specializations: Option<Arc<[lychee_core::emulate::SpecializationRecord]>>,
    localized_classes: [Option<BTreeMap<String, String>>; 2],
    scripted_effects: Option<Value>,
    global_colors: Option<HashMap<String, u32>>,
    global_strings: Option<HashMap<String, Arc<str>>>,
    atlas: Option<lychee_data::emulate_proj::Atlas>,
    slices_available: bool,
    quest_maps: Option<BTreeMap<u32, u32>>,
    quest_ids: Option<std::collections::BTreeSet<u32>>,
    spell_icons: Option<BTreeMap<u32, u32>>,
    spell_names: Option<HashMap<u32, Arc<str>>>,
    spell_secrecy: Option<HashMap<u32, u32>>,
}

/// Lazy, offline-safe `DataProvider` backed by local WoW CASC + cached DBDs via `lychee_data::emulate_proj`.
/// Uses only local data and the command-scoped cache write policy.
struct ClientDataProvider {
    assets:
        OnceLock<std::result::Result<lychee_data::casc::Data<lychee_data::casc::Local>, String>>,
    channel: String,
    locale: String,
    loaded: OnceLock<std::result::Result<ProjectedClientTables, String>>,
    items: OnceLock<std::result::Result<lychee_data::emulate_proj::ProjectionDb, String>>,
    item_spells: OnceLock<std::result::Result<BTreeMap<u32, u32>, String>>,
}

fn open_asset_casc(
    root: Option<&Path>,
    channel: &str,
) -> std::result::Result<lychee_data::casc::Data<lychee_data::casc::Local>, String> {
    use lychee_data::casc::{Data, Local};
    let root = root.ok_or("local CASC installation unavailable")?;
    let spec = resolve_channel(channel).map_err(|e| e.to_string())?;
    let local = Local::open(root, spec.cdn).map_err(|e| e.to_string())?;
    let config = local.build_config().map_err(|e| e.to_string())?;
    let mut keys = lychee_data::tact::Keyset::default();
    if let Ok(cache) = crate::cache::cache_root() {
        if let Ok(txt) = fs::read_to_string(cache.join("tact/WoW.txt")) {
            lychee_data::remote::merge_wow_text_into(&mut keys, &txt);
        }
        if let Some(txt) =
            lychee_data::remote::read_cached_build_tact_keys(&cache, &local.info().build_key_hex())
        {
            lychee_data::remote::merge_wow_text_into(&mut keys, &txt);
        }
    }
    crate::run(async { Ok(Data::open(local, &config, keys, 512 << 20).await?) })
        .map_err(|e| e.message)
}

impl ClientDataProvider {
    fn shared(channel: &str, locale: &str) -> Arc<dyn DataProvider> {
        Arc::new(Self::new(channel, locale))
    }
    fn new(channel: &str, locale: &str) -> Self {
        Self {
            assets: OnceLock::new(),
            channel: channel.to_owned(),
            locale: locale.to_owned(),
            loaded: OnceLock::new(),
            items: OnceLock::new(),
            item_spells: OnceLock::new(),
        }
    }

    fn tables(&self) -> std::result::Result<&ProjectedClientTables, &str> {
        self.loaded
            .get_or_init(|| self.load_tables())
            .as_ref()
            .map_err(String::as_str)
    }

    fn load_db(
        &self,
        names: &[&'static str],
    ) -> std::result::Result<lychee_data::emulate_proj::ProjectionDb, String> {
        use lychee_data::{
            casc::{Data, FileSelection, Local, Locale},
            dbd,
            emulate_proj::ProjectionDb,
            remote,
            tact::Keyset,
        };

        let Some(wow_root) = crate::cache::discover_wow_root() else {
            return Err("no local WoW installation configured".to_owned());
        };
        let cache_dir = crate::cache::cache_root().map_err(|e| e.message)?;
        let db2_ids_path = cache_dir.join("listfile").join("db2-ids.json");
        let db2_ids_bytes = fs::read(&db2_ids_path)
            .map_err(|_| "local listfile DB2 index cache is not populated".to_owned())?;
        let db2_ids_json: Value = serde_json::from_slice(&db2_ids_bytes)
            .map_err(|_| "invalid local listfile DB2 index cache".to_owned())?;
        let entries = db2_ids_json
            .get("entries")
            .and_then(Value::as_object)
            .ok_or_else(|| "missing entries in local DB2 index cache".to_owned())?;

        let channel_spec =
            resolve_channel(&self.channel).map_err(|e| format!("unknown channel: {e}"))?;
        let local = Local::open(&wow_root, channel_spec.cdn)
            .map_err(|e| format!("failed to open local CASC: {e}"))?;
        let build_info = local.info().clone();
        let build_config = local
            .build_config()
            .map_err(|e| format!("failed to read local CASC build config: {e}"))?;

        let mut keyset = Keyset::default();
        if let Ok(text) = fs::read_to_string(cache_dir.join("tact").join("WoW.txt")) {
            remote::merge_wow_text_into(&mut keyset, &text);
        }
        if let Some(text) =
            remote::read_cached_build_tact_keys(&cache_dir, &build_info.build_key_hex())
        {
            remote::merge_wow_text_into(&mut keyset, &text);
        }

        let locale = Locale::parse(&self.locale).ok();
        let hotfix_path = locale.map(|locale| {
            wow_root
                .join(channel_spec.folder)
                .join("Cache/ADB")
                .join(locale.as_str())
                .join("DBCache.bin")
        });
        let hotfix = crate::data::read_hotfix(hotfix_path.as_deref().filter(|path| path.is_file()))
            .map_err(|error| error.message)?
            .filter(|cache| {
                crate::data::validate_hotfix_build(Some(cache), Some(&build_info.version)).is_ok()
            });
        let selection = locale.map(FileSelection::with_locale).unwrap_or_default();
        let dbd_dir = cache_dir.join("dbd");
        let build_ver = build_info.version.clone();

        let mut wanted: Vec<(&str, u32, PathBuf)> = Vec::new();
        for &name in names {
            let dbd_path = dbd_dir.join(format!("{name}.dbd"));
            if !dbd_path.is_file() && bundled_layout(name).is_none() {
                continue;
            }
            if let Some(fdid) = entries
                .get(&name.to_ascii_lowercase())
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
            {
                wanted.push((name, fdid, dbd_path));
            }
        }
        if wanted.is_empty() {
            return Err("no cached DBD definitions available for emulate projections".to_owned());
        }

        crate::run(async move {
            let data = Data::open(local, &build_config, keyset, 512 << 20).await?;
            let mut proj = ProjectionDb::default();
            for (name, fdid, dbd_path) in wanted {
                let Ok(db2) = data.db2(fdid, selection).await else {
                    continue;
                };
                // Pinned WoWDBDefs 9ef0a795 layout hashes allow offline bootstrap on a cold DBD cache.
                let dbd_text = match fs::read_to_string(&dbd_path) {
                    Ok(text) => text,
                    Err(_) => match bundled_layout(name) {
                        Some(layout) => layout.to_owned(),
                        None => continue,
                    },
                };
                let Ok(doc) = dbd::parse(&dbd_text) else {
                    continue;
                };
                let layout = db2.metadata().layout_hash;
                let Ok(def) = doc.select(Some(layout), Some(&build_ver)) else {
                    continue;
                };
                let _ = proj.bind(name, db2, def.clone(), hotfix.as_ref());
            }
            Ok(proj)
        })
        .map_err(|e| e.message)
    }

    fn item_row(&self, table: &'static str, id: u32) -> DataLookup<lychee_data::hotfix::Fields> {
        use lychee_data::emulate_proj::DataLookup as Row;
        let db = match self
            .items
            .get_or_init(|| self.load_db(&["ItemSparse", "Item", "CurrencyTypes"]))
        {
            Ok(db) => db,
            Err(reason) => {
                return DataLookup::Unavailable {
                    reason: reason.clone(),
                };
            }
        };
        match db.lookup_row(table, id, true) {
            Row::Found { value, .. } => DataLookup::Found {
                value,
                provenance: DataProvenance::ClientDb2,
            },
            Row::NotFound => DataLookup::NotFound,
            Row::Unavailable { reason } => DataLookup::Unavailable { reason },
            Row::EncryptedRow { key_id, .. } => DataLookup::EncryptedRow {
                table,
                row_id: id,
                key_id: Some(key_id),
            },
        }
    }
    fn load_tables(&self) -> std::result::Result<ProjectedClientTables, String> {
        use lychee_data::emulate_proj::{
            project_atlas, project_global_colors, project_global_strings, project_spell_core,
        };
        let db = self.load_db(EMULATE_CORE_DBDS)?;
        let global_colors = project_global_colors(&db, true).ok().map(|rows| {
            rows.into_iter()
                .map(|r| (r.base_tag, r.packed_color))
                .collect::<HashMap<_, _>>()
        });
        let global_strings = project_global_strings(&db, true).ok().map(|map| {
            map.into_iter()
                .map(|(k, v)| (k, Arc::<str>::from(v)))
                .collect::<HashMap<_, _>>()
        });
        let atlas = project_atlas(&db, true).ok();
        let (spell_names, spell_secrecy) = match project_spell_core(&db, true) {
            Ok(core) => (
                Some(
                    core.names
                        .into_iter()
                        .map(|(id, name)| (id, Arc::<str>::from(name)))
                        .collect::<HashMap<_, _>>(),
                ),
                Some(
                    core.misc
                        .into_iter()
                        .map(|(id, m)| (id, m.spell_aura_secrecy))
                        .collect::<HashMap<_, _>>(),
                ),
            ),
            Err(_) => {
                // Fall back to standalone `SpellName` scan when auxiliary spell tables are uncached.
                let names = db.table("SpellName").ok().and_then(|table| {
                    use arrow::array::Array as _;
                    let (batch, _) = table.scan(&lychee_data::db2::Scan::default(), true).ok()?;
                    let schema = batch.schema();
                    let id_idx = schema.index_of("ID").ok()?;
                    let name_idx = schema.index_of("Name_lang").ok()?;
                    let id_col = batch.column(id_idx);
                    let name_col = batch
                        .column(name_idx)
                        .as_any()
                        .downcast_ref::<arrow::array::StringArray>()?;
                    let mut out = HashMap::with_capacity(batch.num_rows());
                    for row in 0..batch.num_rows() {
                        if name_col.is_null(row) {
                            continue;
                        }
                        let id = if let Some(a) =
                            id_col.as_any().downcast_ref::<arrow::array::Int64Array>()
                        {
                            u32::try_from(a.value(row)).ok()
                        } else if let Some(a) =
                            id_col.as_any().downcast_ref::<arrow::array::UInt64Array>()
                        {
                            u32::try_from(a.value(row)).ok()
                        } else {
                            None
                        };
                        if let Some(id) = id {
                            out.insert(id, Arc::<str>::from(name_col.value(row)));
                        }
                    }
                    Some(out)
                });
                (names, None)
            }
        };

        let maps = lychee_data::emulate_proj::project_ui_maps(&db, true).ok();
        let mut map_children = BTreeMap::<u32, Vec<u32>>::new();
        if let Some(rows) = &maps {
            for (&id, row) in rows {
                if let Some(parent) = row["parentMapID"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    && parent != id
                {
                    map_children.entry(parent).or_default().push(id);
                }
            }
        }
        Ok(ProjectedClientTables {
            item_class_names: lychee_data::emulate_proj::project_item_class_names(&db, true).ok(),
            model_scenes: lychee_data::emulate_proj::project_model_scenes(&db, true).ok(),
            fog: lychee_data::emulate_proj::project_fog_of_war(&db, true).ok(),
            trait_tree_systems: lychee_data::emulate_proj::project_trait_tree_systems(&db, true)
                .ok(),
            map_art_ids: lychee_data::emulate_proj::project_map_art_ids(&db, true).ok(),
            map_art_layers: lychee_data::emulate_proj::project_map_art_layers(&db, true).ok(),
            maps,
            map_children,
            class_colors: lychee_data::emulate_proj::project_class_colors(&db).ok(),
            encounter_journal: lychee_data::emulate_proj::project_encounter_journal(&db)
                .ok()
                .map(Arc::new),
            map_difficulties: lychee_data::emulate_proj::project_map_difficulties(&db).ok(),
            pet_abilities: lychee_data::emulate_proj::project_pet_abilities(&db)
                .ok()
                .map(Into::into),
            specializations: lychee_data::emulate_proj::project_specializations(&db)
                .ok()
                .map(Into::into),
            localized_classes: [false, true]
                .map(|female| lychee_data::emulate_proj::project_class_names(&db, female).ok()),
            scripted_effects: lychee_data::emulate_proj::project_scripted_effects(&db, true).ok(),
            slices_available: db.table("UiTextureAtlasElementSliceData").is_ok(),
            quest_ids: lychee_data::emulate_proj::project_quest_ids(&db, true).ok(),
            spell_icons: lychee_data::emulate_proj::project_spell_icons(&db, true).ok(),
            quest_maps: lychee_data::emulate_proj::project_quest_ui_map(&db, true).ok(),
            global_colors,
            global_strings,
            atlas,
            spell_names,
            spell_secrecy,
        })
    }
}

impl DataProvider for ClientDataProvider {
    fn asset_file_id(&self, path: &str) -> Option<u32> {
        let cache = crate::cache::cache_root().ok()?;
        let list = lychee_data::remote::cached_listfile(&cache).ok()??;
        lychee_data::remote::lookup_cached_casc_path(&cache, &list, path).ok()
    }

    fn has_asset_file_id(&self, id: u32) -> bool {
        self.assets
            .get_or_init(|| {
                open_asset_casc(crate::cache::discover_wow_root().as_deref(), &self.channel)
            })
            .as_ref()
            .is_ok_and(|data| data.variants(id).next().is_some())
    }

    fn model_scene(&self, id: u32) -> DataLookup<lychee_core::emulate::ModelSceneRecord> {
        match self.tables().ok().and_then(|t| t.model_scenes.as_ref()) {
            Some(table) => table
                .get(&id)
                .cloned()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "UiModelScene unavailable".into(),
            },
        }
    }
    fn trait_tree_system(&self, id: u32) -> DataLookup<u32> {
        match self
            .tables()
            .ok()
            .and_then(|t| t.trait_tree_systems.as_ref())
        {
            Some(table) => table
                .get(&id)
                .copied()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "TraitTree unavailable".into(),
            },
        }
    }
    fn map_fog_id(&self, id: u32) -> DataLookup<u32> {
        match self
            .tables()
            .ok()
            .and_then(|t| t.fog.as_ref().map(|p| &p.by_map))
        {
            Some(table) => table
                .get(&id)
                .copied()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "UiMapFogOfWar unavailable".into(),
            },
        }
    }
    fn fog_info(&self, id: u32) -> DataLookup<lychee_core::emulate::FogOfWarInfo> {
        match self
            .tables()
            .ok()
            .and_then(|t| t.fog.as_ref().map(|p| &p.info))
        {
            Some(table) => table
                .get(&id)
                .cloned()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "UiMapFogOfWarVisualization unavailable".into(),
            },
        }
    }
    fn map_art_id(&self, id: u32) -> DataLookup<u32> {
        match self.tables().ok().and_then(|t| t.map_art_ids.as_ref()) {
            Some(table) => table
                .get(&id)
                .copied()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "UiMapXMapArt unavailable".into(),
            },
        }
    }
    fn map_art_layers(&self, id: u32) -> DataLookup<Value> {
        match self.tables().ok().and_then(|t| t.map_art_layers.as_ref()) {
            Some(table) => table
                .get(&id)
                .cloned()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            None => DataLookup::Unavailable {
                reason: "UiMapArtStyleLayer unavailable".into(),
            },
        }
    }
    fn item_use_spell(&self, id: u32) -> DataLookup<u32> {
        let catalog = self.item_spells.get_or_init(|| {
            let db = self.load_db(&["ItemEffect", "ItemXItemEffect"])?;
            lychee_data::emulate_proj::project_item_use_spells(&db, true, self.channel == "retail")
                .map_err(|err| err.to_string())
        });
        match catalog {
            Ok(table) => table
                .get(&id)
                .copied()
                .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                    value,
                    provenance: DataProvenance::ClientDb2,
                }),
            Err(reason) => DataLookup::Unavailable {
                reason: reason.clone(),
            },
        }
    }
    fn map_children(&self, id: u32) -> Vec<u32> {
        self.tables()
            .ok()
            .and_then(|tables| tables.map_children.get(&id))
            .cloned()
            .unwrap_or_default()
    }
    fn map_info(&self, id: u32) -> DataLookup<Value> {
        match self.tables() {
            Ok(tables) => match &tables.maps {
                Some(maps) => {
                    maps.get(&id)
                        .map_or(DataLookup::NotFound, |value| DataLookup::Found {
                            value: value.clone(),
                            provenance: DataProvenance::ClientDb2,
                        })
                }
                None => DataLookup::Unavailable {
                    reason: "UiMap projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn class_color(&self, class: &str) -> DataLookup<[u8; 3]> {
        match self.tables() {
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
            Ok(tables) => match &tables.class_colors {
                Some(colors) => {
                    colors
                        .get(class)
                        .map_or(DataLookup::NotFound, |&value| DataLookup::Found {
                            value,
                            provenance: DataProvenance::ClientDb2,
                        })
                }
                None => DataLookup::Unavailable {
                    reason: "ChrClasses RGB fields unavailable".into(),
                },
            },
        }
    }
    fn map_difficulties(&self, map_id: u32) -> DataLookup<Vec<i32>> {
        match self.tables() {
            Ok(t) => match &t.map_difficulties {
                Some(maps) => DataLookup::Found {
                    value: maps.get(&map_id).cloned().unwrap_or_default(),
                    provenance: DataProvenance::ClientDb2,
                },
                None => DataLookup::Unavailable {
                    reason: "MapDifficulty projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn encounter_journal(&self) -> DataLookup<Arc<lychee_core::emulate::journal::Catalog>> {
        match self.tables() {
            Ok(t) => match &t.encounter_journal {
                Some(rows) => DataLookup::Found {
                    value: rows.clone(),
                    provenance: DataProvenance::ClientDb2,
                },
                None => DataLookup::Unavailable {
                    reason: "Journal projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn pet_abilities(&self) -> DataLookup<Arc<lychee_core::emulate::PetAbilityCatalog>> {
        match self.tables() {
            Ok(t) => match &t.pet_abilities {
                Some(rows) => DataLookup::Found {
                    value: rows.clone(),
                    provenance: DataProvenance::ClientDb2,
                },
                None => DataLookup::Unavailable {
                    reason: "BattlePetAbility projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn specializations(&self) -> DataLookup<Arc<[lychee_core::emulate::SpecializationRecord]>> {
        match self.tables() {
            Ok(t) => match &t.specializations {
                Some(rows) => DataLookup::Found {
                    value: rows.clone(),
                    provenance: DataProvenance::ClientDb2,
                },
                None => DataLookup::Unavailable {
                    reason: "ChrSpecialization projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn localized_classes(&self, female: bool) -> DataLookup<BTreeMap<String, String>> {
        match self.tables() {
            Ok(tables) => match &tables.localized_classes[usize::from(female)] {
                Some(names) => DataLookup::Found {
                    value: names.clone(),
                    provenance: DataProvenance::ClientDb2,
                },
                None => DataLookup::Unavailable {
                    reason: "ChrClasses projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }
    fn global_string(&self, key: &str) -> DataLookup<Arc<str>> {
        match self.tables() {
            Ok(tables) => match &tables.global_strings {
                Some(map) => match map.get(key) {
                    Some(v) => DataLookup::Found {
                        value: Arc::clone(v),
                        provenance: DataProvenance::ClientDb2,
                    },
                    None => DataLookup::NotFound,
                },
                None => DataLookup::Unavailable {
                    reason: "GlobalStrings table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn all_global_strings(&self) -> DataLookup<Vec<(String, Arc<str>)>> {
        match self.tables() {
            Ok(tables) => match &tables.global_strings {
                Some(rows) => {
                    let mut value: Vec<_> = rows
                        .iter()
                        .map(|(key, text)| (key.clone(), Arc::clone(text)))
                        .collect();
                    value.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                    DataLookup::Found {
                        value,
                        provenance: DataProvenance::ClientDb2,
                    }
                }
                None => DataLookup::Unavailable {
                    reason: "GlobalStrings table not bound".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }

    fn global_color(&self, tag: &str) -> DataLookup<u32> {
        match self.tables() {
            Ok(tables) => match &tables.global_colors {
                Some(map) => match map.get(tag) {
                    Some(&v) => DataLookup::Found {
                        value: v,
                        provenance: DataProvenance::ClientDb2,
                    },
                    None => DataLookup::NotFound,
                },
                None => DataLookup::Unavailable {
                    reason: "GlobalColor table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn all_global_colors(&self) -> DataLookup<Vec<(String, u32)>> {
        match self.tables() {
            Ok(tables) => match &tables.global_colors {
                Some(map) => {
                    let mut rows: Vec<(String, u32)> =
                        map.iter().map(|(k, &v)| (k.clone(), v)).collect();
                    rows.sort_by(|a, b| a.0.cmp(&b.0));
                    DataLookup::Found {
                        value: rows,
                        provenance: DataProvenance::ClientDb2,
                    }
                }
                None => DataLookup::Unavailable {
                    reason: "GlobalColor table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn atlas_by_name(&self, name: &str) -> DataLookup<AtlasEntry> {
        match self.tables() {
            Ok(tables) => match &tables.atlas {
                Some(atlas) => match atlas.lookup(name) {
                    Some(m) => DataLookup::Found {
                        value: AtlasEntry {
                            name: name.to_owned(),
                            file: format!("filedataid:{}", m.file_data_id),
                            file_data_id: m.file_data_id,
                            width: m.width,
                            height: m.height,
                            left_tex_coord: m.tex_coords[0],
                            right_tex_coord: m.tex_coords[1],
                            top_tex_coord: m.tex_coords[2],
                            bottom_tex_coord: m.tex_coords[3],
                            tiles_horizontally: m.tiles_horizontally,
                            tiles_vertically: m.tiles_vertically,
                        },
                        provenance: DataProvenance::ClientDb2,
                    },
                    None => DataLookup::NotFound,
                },
                None => DataLookup::Unavailable {
                    reason: "UiTextureAtlas table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn atlas_slice(&self, name: &str) -> DataLookup<lychee_emulate::AtlasSliceRecord> {
        let tables = match self.tables() {
            Ok(tables) => tables,
            Err(reason) => {
                return DataLookup::Unavailable {
                    reason: reason.into(),
                };
            }
        };
        let Some(atlas) = tables.atlas.as_ref().filter(|_| tables.slices_available) else {
            return DataLookup::Unavailable {
                reason: "UiTextureAtlasElementSliceData projection unavailable".into(),
            };
        };
        atlas
            .slice(name)
            .map_or(DataLookup::NotFound, |s| DataLookup::Found {
                value: lychee_emulate::AtlasSliceRecord {
                    left: s.left,
                    top: s.top,
                    right: s.right,
                    bottom: s.bottom,
                    tiled: s.mode == lychee_data::emulate_proj::SliceMode::Tile,
                },
                provenance: DataProvenance::ClientDb2,
            })
    }

    fn quest_exists(&self, id: u32) -> DataLookup<()> {
        match self.tables().ok().and_then(|t| t.quest_ids.as_ref()) {
            Some(quests) if quests.contains(&id) => DataLookup::Found {
                value: (),
                provenance: DataProvenance::ClientDb2,
            },
            Some(_) => DataLookup::NotFound,
            None => DataLookup::Unavailable {
                reason: "QuestV2 not bound".into(),
            },
        }
    }
    fn spell_icon(&self, id: u32) -> DataLookup<u32> {
        match self.tables().ok().and_then(|t| t.spell_icons.as_ref()) {
            Some(icons) => {
                icons
                    .get(&id)
                    .map_or(DataLookup::NotFound, |&value| DataLookup::Found {
                        value,
                        provenance: DataProvenance::ClientDb2,
                    })
            }
            None => DataLookup::Unavailable {
                reason: "SpellMisc not bound".into(),
            },
        }
    }
    fn instant_item(&self, id: u32) -> DataLookup<lychee_core::emulate::InstantItemRecord> {
        let tables = match self.tables() {
            Ok(v) => v,
            Err(e) => {
                return DataLookup::Unavailable {
                    reason: e.to_owned(),
                };
            }
        };
        self.item_row("Item", id).and_then(
            |r| {
                let class_id = u32::try_from(r.get("ClassID")?.as_u64()?).ok()?;
                let subclass_id = u32::try_from(
                    r.get("SubclassID")
                        .or_else(|| r.get("SubClassID"))?
                        .as_u64()?,
                )
                .ok()?;
                let names = tables.item_class_names.as_ref()?;
                Some(lychee_core::emulate::InstantItemRecord {
                    class_id,
                    subclass_id,
                    class_name: names.classes.get(&class_id)?.clone(),
                    subclass_name: names.subclasses.get(&(class_id, subclass_id))?.clone(),
                    inventory_type: u8::try_from(r.get("InventoryType")?.as_u64()?).ok()?,
                    icon_id: u32::try_from(r.get("IconFileDataID")?.as_u64()?).ok()?,
                })
            },
            "Item class, subclass, inventory or icon",
        )
    }
    fn item_vendor_value(&self, id: u32) -> DataLookup<(u32, u64)> {
        self.item_row("ItemSparse", id).and_then(
            |r| {
                Some((
                    u32::try_from(r.get("OverallQualityID")?.as_u64()?).ok()?,
                    r.get("SellPrice")?.as_u64()?,
                ))
            },
            "ItemSparse quality and sell price",
        )
    }
    fn currency_definition(&self, id: u32) -> DataLookup<Value> {
        self.item_row("CurrencyTypes",id).and_then(|r|Some(serde_json::json!({
            "name":r.get("Name_lang")?.as_str()?,"description":r.get("Description_lang").and_then(Value::as_str).unwrap_or_default(),
            "currencyID":id,"quantity":0,"quality":r.get("Quality").and_then(Value::as_i64).unwrap_or(1),
            "iconFileID":r.get("InventoryIconFileID").and_then(Value::as_i64).unwrap_or_default(),"maxQuantity":r.get("MaxQty").and_then(Value::as_i64).unwrap_or_default(),
            "discovered":false,"isShowInBackpack":false,"useTotalEarnedForMaxQty":false,"totalEarned":0,"canEarnPerWeek":false,"quantityEarnedThisWeek":0,
        })), "CurrencyTypes.Name_lang")
    }
    fn item_icon(&self, id: u32) -> DataLookup<u32> {
        self.item_row("Item", id).and_then(
            |fields| fields.get("IconFileDataID")?.as_u64()?.try_into().ok(),
            "Item.IconFileDataID",
        )
    }
    fn item_tooltip(
        &self,
        query: lychee_emulate::ItemTooltipQuery,
    ) -> DataLookup<lychee_emulate::ItemTooltipRecord> {
        let lychee_emulate::ItemTooltipQuery::Item(id) = query else {
            return DataLookup::Unavailable {
                reason: "item source projection unavailable".into(),
            };
        };
        self.item_row("ItemSparse", id).and_then(
            |fields| {
                let name = fields.get("Display_lang")?.as_str()?.to_owned();
                let mut lines = vec![(name.clone(), None)];
                if let Some(desc) = fields
                    .get("Description_lang")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    lines.push((desc.to_owned(), None));
                }
                Some(lychee_emulate::ItemTooltipRecord {
                    name,
                    link: None,
                    lines,
                })
            },
            "ItemSparse.Display_lang",
        )
    }
    fn scripted_animation_effects(&self) -> DataLookup<Value> {
        match self
            .tables()
            .ok()
            .and_then(|tables| tables.scripted_effects.as_ref())
        {
            Some(value) => DataLookup::Found {
                value: value.clone(),
                provenance: DataProvenance::ClientDb2,
            },
            None => DataLookup::Unavailable {
                reason: "UIScriptedAnimationEffect not bound".into(),
            },
        }
    }
    fn quest_ui_map(&self, quest_id: u32) -> DataLookup<u32> {
        match self.tables() {
            Ok(t) => match &t.quest_maps {
                Some(maps) => {
                    maps.get(&quest_id)
                        .map_or(DataLookup::NotFound, |&value| DataLookup::Found {
                            value,
                            provenance: DataProvenance::ClientDb2,
                        })
                }
                None => DataLookup::Unavailable {
                    reason: "QuestPOIBlob projection unavailable".into(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.into(),
            },
        }
    }

    fn spell_name(&self, spell_id: u32) -> DataLookup<Arc<str>> {
        match self.tables() {
            Ok(tables) => match &tables.spell_names {
                Some(map) => match map.get(&spell_id) {
                    Some(v) => DataLookup::Found {
                        value: Arc::clone(v),
                        provenance: DataProvenance::ClientDb2,
                    },
                    None => DataLookup::NotFound,
                },
                None => DataLookup::Unavailable {
                    reason: "SpellName table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn spell_aura_secrecy_mask(&self, spell_id: u32) -> DataLookup<u32> {
        match self.tables() {
            Ok(tables) => match &tables.spell_secrecy {
                Some(map) => match map.get(&spell_id) {
                    Some(&v) => DataLookup::Found {
                        value: v,
                        provenance: DataProvenance::ClientDb2,
                    },
                    None => DataLookup::NotFound,
                },
                None => DataLookup::Unavailable {
                    reason: "SpellMisc table not bound".to_owned(),
                },
            },
            Err(reason) => DataLookup::Unavailable {
                reason: reason.to_owned(),
            },
        }
    }

    fn cvar_meta(&self, _name: &str) -> DataLookup<CVarMetaRecord> {
        DataLookup::Unavailable {
            reason: "CVar metadata table not attached".to_owned(),
        }
    }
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
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
struct SessionFonts {
    channel: lychee_core::ChannelId,
    explicit: Option<PathBuf>,
    addon_roots: BTreeMap<String, PathBuf>,
    engine: std::cell::RefCell<lychee_emulate_win::DirectWriteTextMeasurer>,
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
impl lychee_emulate::TextMeasurer for SessionFonts {
    fn measure(&self, req: &lychee_emulate::TextMeasureRequest<'_>) -> lychee_emulate::TextMetrics {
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn session_text_measurer(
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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
fn session_text_measurer(
    _: lychee_core::ChannelId,
    _: Option<&Path>,
    _: BTreeMap<String, PathBuf>,
) -> Result<Rc<dyn lychee_emulate::TextMeasurer>> {
    Ok(Rc::new(lychee_emulate::FallbackTextMeasurer))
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
    let config = SessionConfig {
        profile,
        viewport_width,
        viewport_height,
        ui_scale: args.ui_scale,
        instruction_budget: Some(200_000_000),
        deterministic_seed: args.seed,
    };
    let provider = ClientDataProvider::shared(args.channel, args.locale);
    let measurer = session_text_measurer(spec.id, args.font, source.addon_roots())?;
    let source = Arc::new(source);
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
        lychee_emulate::BytecodeCachePolicy::Disabled,
    )
    .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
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
    Ok((session, source))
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
    let (mut session, source) = build_session_from_args(SessionBootArgs {
        wtf: Some(&input.wtf),
        saved_vars_dir: input.saved_vars.as_deref(),
        blizzard_ui: input.blizzard_ui,
        addons: &input.addons,
        toc: input.toc.as_deref(),
        channel: &input.channel,
        viewport_str: &input.viewport,
        ui_scale: input.ui_scale,
        locale: &input.locale,
        seed: input.seed,
        font: None,
    })?;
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
    if input.frames > 0 {
        session
            .step_frames(input.frames)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }

    Ok(RunOutput {
        snapshot_commit: source.snapshot_commit().map(str::to_owned),
        evidence_kind: EvidenceKind::Emulated,
        status: session.status(),
        eval_result,
        receipt,
        prints: session.prints(),
        lua_errors: session.lua_errors(),
        coverage: session.coverage(),
    })
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionDescriptor {
    session_id: String,
    pid: u32,
    creation_time: u64,
    pipe_name: String,
    headed: bool,
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn session_state_path(sid: &str) -> Result<PathBuf> {
    validate_session_id(sid)?;
    Ok(default_emulate_state_dir()?.join(format!("{sid}.json")))
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn start(input: StartInput) -> Result<StartOutput> {
    use lychee_emulate_win::ipc::{self, SpawnMode, spawn_host};

    if input.headed && !cfg!(feature = "emulate-gui") {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "headed window requires the `emulate-gui` feature",
        ));
    }
    let _ = parse_viewport(&input.viewport)?;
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
        viewport: input.viewport,
        ui_scale: input.ui_scale,
        locale: input.locale,
        adapter: input.adapter.unwrap_or(if input.headed {
            AdapterChoice::Auto
        } else {
            AdapterChoice::Warp
        }),
        headed: input.headed,
        watch: input.watch,
        seed: input.seed,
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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
fn start(_input: StartInput) -> Result<StartOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "detached session hosting requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
fn apply(_input: ApplyInput) -> Result<ApplyOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate apply` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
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
                {"op":"set_specialization","spec_index":1}
            ],
            "combat": [
                {"op":"set_combat","in_combat":true},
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
                {"op":"add_owned_auction","auction_id":1,"item_id":2770,"quantity":1,"buyout_amount":500}
            ],
            "social": [
                {"op":"add_mail_message","sender":"Ada","subject":"Ready check"},
                {"op":"receive_chat_message","event":"CHAT_MSG_PARTY","message":"Ready","sender":"Ada"},
                {"op":"receive_addon_message","prefix":"DEMO","message":"hello"}
            ],
            "ui": [
                {"op":"set_action_slot","slot":1,"action_type":"spell","id":116},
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
                {"op":"set_game_rule","name":"Demo","integer":1}
            ]
    });
    json!({ "schema": schemars::schema_for!(AdminAction), "categories": examples })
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
        use lychee_emulate_win::ipc::Request;

        let Some(ref sid) = input.session else {
            return Err(CliError::args(
                "--session is required for `emulate inspect` unless --kind is doctor or actions",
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn wow_flavor_folder(channel: lychee_core::ChannelId) -> &'static str {
    match channel {
        lychee_core::ChannelId::Retail => "_retail_",
        lychee_core::ChannelId::Ptr => "_ptr_",
        lychee_core::ChannelId::Ptr2 => "_xptr_",
        lychee_core::ChannelId::Beta => "_beta_",
        lychee_core::ChannelId::Classic => "_classic_",
        lychee_core::ChannelId::ClassicPtr => "_classic_ptr_",
        lychee_core::ChannelId::ClassicBeta => "_classic_beta_",
        lychee_core::ChannelId::Titan => "_classic_titan_",
        lychee_core::ChannelId::Forever => "_forever_",
        lychee_core::ChannelId::ClassicEra => "_classic_era_",
        lychee_core::ChannelId::ClassicEraPtr => "_classic_era_ptr_",
        lychee_core::ChannelId::Anniversary => "_anniversary_",
    }
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
            if let Ok(local) = lychee_data::casc::Local::open(root, channel_spec.cdn)
                && let Ok(build_cfg) = local.build_config()
                && let Ok(bytes) = crate::run(async move {
                    let data = lychee_data::casc::Data::open(
                        local,
                        &build_cfg,
                        lychee_data::tact::Keyset::default(),
                        512 << 20,
                    )
                    .await?;
                    Ok(data
                        .file(fdid, lychee_data::casc::FileSelection::default())
                        .await?)
                })
                && !bytes.is_empty()
            {
                return Some(bytes.to_vec());
            }
        }
    }
    None
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn fallback_font_bytes(channel: lychee_core::ChannelId) -> Option<Vec<u8>> {
    client_font_bytes(channel, &["ARHei.ttf", "ARKai_T.ttf"]).or_else(|| {
        let windows = std::env::var_os("WINDIR")?;
        fs::read(PathBuf::from(windows).join("Fonts/msyh.ttc")).ok()
    })
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn fallback_font_error(error: impl std::fmt::Display) -> CliError {
    CliError::new(
        ExitCode::CapabilityOrEnv,
        format!("DirectWrite fallback font: {error}"),
    )
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn resolve_font_bytes_for_key(
    font_key: &str,
    channel: lychee_core::ChannelId,
    explicit: Option<&Path>,
    addon_roots: &BTreeMap<String, PathBuf>,
) -> Result<(Vec<u8>, String)> {
    // 1. Explicit --font override always wins.
    if let Some(p) = explicit {
        let bytes =
            fs::read(p).map_err(|e| path_io_error("--font", p, e, "Check the font file path."))?;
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn render_scene_and_write_atomic(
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
    let rgba = renderer
        .readback_rgba8()
        .map_err(|e| CliError::new(ExitCode::Internal, format!("D3D11 readback failed: {e}")))?;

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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn default_manifest_path(png_path: &Path) -> PathBuf {
    let mut os = png_path.as_os_str().to_os_string();
    os.push(".manifest.json");
    PathBuf::from(os)
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
    })?;
    if let Some(ref slash) = input.slash {
        let _ = session
            .run_slash_command(slash, "")
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    if let Some(ref code) = input.eval {
        let _ = session
            .eval_addon_lua(code)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }
    let actions = parse_actions(input.actions_json.as_deref(), None)?;
    if !actions.is_empty() {
        let _ = session
            .apply_actions(&actions)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    } else {
        session
            .step_frames(12)
            .map_err(|e| CliError::new(ExitCode::ExternalOrBusinessFailure, e.to_string()))?;
    }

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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
fn screenshot(_input: ScreenshotInput) -> Result<ScreenshotOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate screenshot` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn visual_diff(input: VisualDiffInput) -> Result<VisualDiffOutput> {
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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(not(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
)))]
fn stop(_input: StopInput) -> Result<StopOutput> {
    Err(CliError::new(
        ExitCode::CapabilityOrEnv,
        "`emulate stop` requires the `emulate-render` feature on Windows x64 MSVC",
    ))
}

// ---------------------------------------------------------------------------
// Detached host server entrypoint (`__emulate-host-serve <launch.json>`)
// ---------------------------------------------------------------------------

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn journal_path_for(session_id: &str) -> Option<PathBuf> {
    default_emulate_state_dir()
        .ok()
        .map(|d| d.join(format!("{session_id}.journal.json")))
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
fn load_journal(path: Option<&Path>) -> lychee_emulate_win::ipc::SessionJournal {
    path.and_then(|p| fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
    }) else {
        return ExitCode::ExternalOrBusinessFailure;
    };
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
        {
            let _ = session.reload_atomic();
        }
        let req = match read_frame::<_, Request>(conn.stream()) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let cmd = req.payload.get("cmd").and_then(Value::as_str).unwrap_or("");
        match cmd {
            "shutdown" => {
                let resp = shutdown_response(&mut session, spec.saved_vars_dir.as_deref());
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
                if resp["ok"] == true {
                    break;
                }
            }
            "inspect" => {
                let resp = handle_host_inspect(&mut session, &req.payload);
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
            }
            "screenshot" => {
                let resp = handle_host_screenshot(&session, &addon_roots, &req.payload);
                let _ = write_frame(conn.stream(), &resp);
                let _ = conn.finish();
            }
            "apply" => {
                let resp = match journal.apply(req, |payload| {
                    execute_host_apply(&mut session, payload).map_err(std::io::Error::other)
                }) {
                    Ok(reply) => match persist_journal(jpath.as_deref(), &journal) {
                        Ok(()) => json!({ "reply": reply }),
                        Err(e) => json!({ "error": format!("failed to persist journal: {e}") }),
                    },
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
fn shutdown_response(session: &mut EmulateSession, dir: Option<&Path>) -> Value {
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

#[cfg(all(
    feature = "emulate-gui",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
            let cmd = req.payload.get("cmd").and_then(Value::as_str).unwrap_or("");
            let resp = match cmd {
                "shutdown" => {
                    let resp = shutdown_response(&mut session, spec.saved_vars_dir.as_deref());
                    shutdown = resp["ok"] == true;
                    resp
                }
                "inspect"
                    if req.payload.get("kind").and_then(Value::as_str) == Some("coverage") =>
                {
                    let mut result = handle_host_inspect(&mut session, &req.payload);
                    result["data"]["missing_assets"] = json!(resolver.missing);
                    result
                }
                "inspect" => handle_host_inspect(&mut session, &req.payload),
                "screenshot" => handle_host_screenshot(&session, &addon_roots, &req.payload),
                "apply" => match journal.apply(req, |payload| {
                    let result = if payload["reload"] == true {
                        host_mutated = true;
                        overlay::with_reload_banner(&mut wb, &title, &last_scene, || {
                            execute_host_apply(&mut session, payload)
                        })
                    } else {
                        execute_host_apply(&mut session, payload)
                    };
                    result.map_err(std::io::Error::other)
                }) {
                    Ok(reply) => match persist_journal(jpath.as_deref(), &journal) {
                        Ok(()) => {
                            host_mutated = true;
                            json!({ "reply": reply })
                        }
                        Err(e) => json!({ "error": format!("failed to persist journal: {e}") }),
                    },
                    Err(e) => json!({ "error": e.to_string() }),
                },
                _ => json!({ "error": "unknown host command" }),
            };
            let _ = reply_tx.send(resp);
            if shutdown {
                break;
            }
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

    // 2. When `--reload` is requested, execute the entire batch against a fresh candidate VM
    //    and swap atomically ONLY when every step succeeds (zero partial mutation on failure).
    if reload {
        let mut candidate = session
            .build_reload_candidate()
            .map_err(|e| e.to_string())?;
        let receipt = candidate
            .apply_actions(&actions)
            .map_err(|e| e.to_string())?;
        if let Some(cmd) = slash {
            let ok = candidate
                .run_slash_command(cmd, slash_args)
                .map_err(|e| e.to_string())?;
            if !ok {
                return Err(format!("slash command `{cmd}` not registered"));
            }
        }
        let eval_result = if let Some(code) = eval_code {
            Some(candidate.eval_addon_lua(code).map_err(|e| e.to_string())?)
        } else {
            None
        };
        *session = candidate;
        return Ok(json!({
            "receipt": receipt,
            "eval_result": eval_result,
        }));
    }

    // 3. Non-reload apply: apply actions first so stubs/events are active for `--slash` and `--eval`,
    //    tracking whether state has been mutated so a later runtime error still records an idempotent receipt.
    let mut mutated = false;
    let receipt = match session.apply_actions(&actions) {
        Ok(r) => {
            if !actions.is_empty() {
                mutated = true;
            }
            r
        }
        Err(e) => return Err(e.to_string()),
    };
    if let Some(cmd) = slash {
        let ok = session
            .run_slash_command(cmd, slash_args)
            .map_err(|e| e.to_string())?;
        if !ok {
            if mutated {
                let latest = session.apply_actions(&[]).map_err(|err| err.to_string())?;
                return Ok(json!({
                    "receipt": latest,
                    "eval_error": format!("slash command `{cmd}` not registered"),
                }));
            }
            return Err(format!("slash command `{cmd}` not registered"));
        }
        mutated = true;
    }
    let eval_result = if let Some(code) = eval_code {
        match session.eval_addon_lua(code) {
            Ok(v) => Some(v),
            Err(e) if mutated => {
                let latest = session.apply_actions(&[]).map_err(|err| err.to_string())?;
                return Ok(json!({
                    "receipt": latest,
                    "eval_error": e.to_string(),
                }));
            }
            Err(e) => return Err(e.to_string()),
        }
    } else {
        None
    };
    let final_receipt = if slash.is_some() || eval_code.is_some() {
        session.apply_actions(&[]).map_err(|e| e.to_string())?
    } else {
        receipt
    };
    Ok(json!({
        "receipt": final_receipt,
        "eval_result": eval_result,
    }))
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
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
